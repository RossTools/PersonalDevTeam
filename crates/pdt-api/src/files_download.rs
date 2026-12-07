//! Downloading from the Files view (PDT-621): a file as it is, or a folder as a `.zip` made while it streams. Paths
//! go through the Files view's checks ([`crate::files`]): nothing outside the checkout, symlinks included, and never
//! `.git`. Neither reads a whole file into memory.

use crate::error::{ApiError, codes};
use crate::extract::ApiQuery;
use crate::files::{Checkout, FilesQuery, at, checkout_dir, contained, io_err, is_git_name, leads_away, resolve};
use crate::routes::AppState;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use cap_std::fs::Dir;
use serde::Deserialize;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most a folder's files may add up to in one `.zip`.
pub const MAX_ZIP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// The most files one `.zip` may hold.
pub const MAX_ZIP_FILES: usize = 200_000;
/// How much is read or zipped before it is handed to the response.
const CHUNK: usize = 64 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DownloadQuery {
    #[serde(default, alias = "worktree")]
    worktree_id: Option<String>,
    #[serde(default)]
    instance_id: Option<String>,
    #[serde(default)]
    path: String,
    /// `1`: the path is a folder, sent as a `.zip`.
    #[serde(default)]
    zip: Option<String>,
    /// `1`: the `.zip` includes the files `.gitignore` leaves out.
    #[serde(default)]
    ignored: Option<String>,
    /// `1`: only check that it would download (204, or the error it would fail with), so the UI can show why before
    /// the browser saves an error as the file.
    #[serde(default)]
    check: Option<String>,
}

/// Whether a query flag is on (`1` or `true`).
pub(crate) fn flag(v: &Option<String>) -> bool {
    matches!(v.as_deref(), Some("1" | "true"))
}

/// `Content-Disposition` for `name`: `attachment` (save it) or `inline`, with a plain-ASCII `filename` and the exact
/// name as UTF-8 `filename*` (RFC 6266).
pub(crate) fn disposition(kind: &str, name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| if (c.is_ascii_graphic() && c != '"' && c != '\\') || c == ' ' { c } else { '_' })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }
        })
        .collect();
    format!("{kind}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

/// The headers every download carries. `identity` keeps the response compression away from it: the bytes go as they
/// are (a zip is compressed already), with their length when it is known.
fn download(name: &str, media_type: &str, len: Option<u64>, body: Body) -> Response {
    with_headers(media_type, &disposition("attachment", name), len, body)
}

/// [`download`]'s headers, with the type and `Content-Disposition` given: a remote instance's download passed on.
pub(crate) fn with_headers(media_type: &str, disposition: &str, len: Option<u64>, body: Body) -> Response {
    let mut b = Response::builder()
        .header(header::CONTENT_TYPE, media_type)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CONTENT_ENCODING, "identity")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")
        .header(header::CACHE_CONTROL, "no-store");
    if let Some(len) = len {
        b = b.header(header::CONTENT_LENGTH, len);
    }
    b.body(body).unwrap_or_default()
}

/// The file's type by its extension.
fn media_type(name: &str) -> String {
    mime_guess::from_path(name).first_or_octet_stream().essence_str().to_string()
}

/// The last segment of `rel`, or the checkout's own name for the whole checkout.
fn name_of(checkout: &std::path::Path, rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((_, n)) => n.to_string(),
        None if !rel.is_empty() => rel.to_string(),
        None => checkout.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "files".into()),
    }
}

/// `GET /projects/{id}/files/download?path=&worktreeId=`: the file; with `zip=1`, the folder as a `.zip` (`ignored=1`
/// to include what `.gitignore` leaves out).
pub(crate) async fn get(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(q): ApiQuery<DownloadQuery>,
) -> Result<Response, ApiError> {
    let how = Download { zip: flag(&q.zip), ignored: flag(&q.ignored), check: flag(&q.check) };
    let fq = FilesQuery { worktree_id: q.worktree_id, instance_id: q.instance_id, path: q.path };
    match resolve(&st, &id, &fq).await? {
        (Checkout::Here { path, plain }, rel) => respond(path, rel, plain, how).await,
        (Checkout::Remote { instance, branch }, rel) => crate::exec::download(&st, &instance, branch, rel, how).await,
    }
}

/// How to download: a folder as a `.zip` (`ignored`: with what `.gitignore` leaves out), or (`check`) only whether it
/// would.
#[derive(Debug, Clone, Copy, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Download {
    pub zip: bool,
    pub ignored: bool,
    pub check: bool,
}

/// The download of `rel` in `checkout`: the file, or the folder as a `.zip`.
pub(crate) async fn respond(
    checkout: std::path::PathBuf,
    rel: String,
    personal: bool,
    Download { zip, ignored, check }: Download,
) -> Result<Response, ApiError> {
    if zip {
        return folder(checkout, rel, personal, ignored, check).await;
    }
    if rel.is_empty() {
        return Err(ApiError::invalid("name a file"));
    }
    let name = name_of(&checkout, &rel);
    let (file, len) = tokio::task::spawn_blocking(move || -> Result<(std::fs::File, u64), ApiError> {
        contained(&checkout, &rel)?;
        let dir = checkout_dir(&checkout)?;
        // Asked before opening: Windows refuses to open a folder as a file, as access denied.
        if dir.metadata(&rel).map_err(not_found)?.is_dir() {
            return Err(ApiError::invalid("that is a folder: download it as a .zip"));
        }
        let file = dir.open(&rel).map_err(not_found)?;
        let len = file.metadata().map_err(io_err)?.len();
        Ok((file.into_std(), len))
    })
    .await
    .map_err(ApiError::internal)??;
    if check {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let stream = tokio_util::io::ReaderStream::with_capacity(tokio::fs::File::from_std(file), CHUNK);
    Ok(download(&name, &media_type(&name), Some(len), Body::from_stream(stream)))
}

fn not_found(e: std::io::Error) -> ApiError {
    match e.kind() {
        std::io::ErrorKind::NotFound => ApiError::not_found("file"),
        _ => io_err(e),
    }
}

/// How much one `.zip` may hold.
#[derive(Debug, Clone, Copy)]
struct Caps {
    bytes: u64,
    files: usize,
}

const CAPS: Caps = Caps { bytes: MAX_ZIP_BYTES, files: MAX_ZIP_FILES };

/// Why listing a folder's files stopped early.
#[derive(Debug, PartialEq)]
enum Stopped {
    /// Its files add up to more than [`Caps::bytes`].
    TooBig,
    /// It holds more than [`Caps::files`] files.
    TooMany,
    /// The client went away.
    Gone,
}

/// The files a folder's `.zip` holds, with their sizes: what git lists (`.gitignore` honoured), or with `all` (and in
/// a plain folder) everything in it but `.git` folders. Files a link leads out (or into a `.git` folder) to are left
/// out, as are linked folders. Stops as soon as the files pass a cap or `gone` is set, so a huge folder (`node_modules`, `target`) is
/// never listed to the end only to be refused. Blocking.
fn zip_files(
    checkout: &std::path::Path,
    dir: &Dir,
    rel: &str,
    all: bool,
    caps: Caps,
    gone: &AtomicBool,
) -> Result<Result<Vec<(String, u64)>, Stopped>, ApiError> {
    let root = std::fs::canonicalize(checkout).map_err(|e| ApiError::io_404("checkout", "opening the checkout", e))?;
    let mut files = Vec::new();
    let mut total = 0u64;
    let mut add = |p: String| -> Result<(), Stopped> {
        if gone.load(Ordering::Relaxed) {
            return Err(Stopped::Gone);
        }
        if p.split('/').any(is_git_name) {
            return Ok(());
        }
        // Git lists a deleted file until it is staged; a link out fails to open through the handle.
        let Some(m) = dir.metadata(&p).ok().filter(|m| m.is_file()) else { return Ok(()) };
        if leads_away(&root, &checkout.join(&p)) {
            return Ok(());
        }
        total += m.len();
        if total > caps.bytes {
            return Err(Stopped::TooBig);
        }
        if files.len() >= caps.files {
            return Err(Stopped::TooMany);
        }
        files.push((p, m.len()));
        Ok(())
    };
    let listed = if all {
        walk(dir, rel, gone, &mut add)
    } else {
        pdt_git::list_files(checkout, rel)?.into_iter().try_for_each(&mut add)
    };
    Ok(listed.map(|()| {
        files.sort();
        files
    }))
}

/// Hands `add` every file under `rel`, not following linked folders (a loop) and skipping `.git`; stops at the first
/// error `add` returns, or once `gone` is set. Blocking.
fn walk(
    dir: &Dir,
    rel: &str,
    gone: &AtomicBool,
    add: &mut impl FnMut(String) -> Result<(), Stopped>,
) -> Result<(), Stopped> {
    let mut todo = vec![rel.to_string()];
    while let Some(d) = todo.pop() {
        if gone.load(Ordering::Relaxed) {
            return Err(Stopped::Gone);
        }
        let Ok(read) = dir.read_dir(at(&d)) else { continue };
        for e in read.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if is_git_name(&name) {
                continue;
            }
            let path = if d.is_empty() { name } else { format!("{d}/{name}") };
            match e.file_type() {
                Ok(t) if t.is_dir() => todo.push(path),
                Ok(_) => add(path)?,
                Err(_) => {}
            }
        }
    }
    Ok(())
}

/// Sets its flag when dropped: the request's future is dropped when the client goes away, which stops the listing
/// on the blocking pool.
struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A folder's files for its `.zip`, with their sizes.
type ZipFiles = Vec<(String, u64)>;

/// Which folder a listing is of: the checkout, the folder in it, and whether it holds what `.gitignore` leaves out.
#[derive(Debug, Clone, PartialEq)]
struct Listed {
    checkout: std::path::PathBuf,
    rel: String,
    all: bool,
}

/// How long a check's listing waits for the download that follows it.
const KEEP_CHECKED: Duration = Duration::from_secs(60);
/// The most checked listings kept at once (each up to [`MAX_ZIP_FILES`] paths).
const MAX_CHECKED: usize = 4;

/// The listings checks made lately: the UI checks a folder before the browser downloads it, and the download takes the
/// check's listing rather than listing a big folder a second time. Each is taken once.
static CHECKED: Mutex<Vec<(Listed, Instant, ZipFiles)>> = Mutex::new(Vec::new());

/// Keeps a check's listing of `key` for the download that follows (the oldest goes when there are too many).
fn keep_checked(key: Listed, files: ZipFiles) {
    let mut kept = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(k, at, _)| *k != key && at.elapsed() < KEEP_CHECKED);
    if kept.len() >= MAX_CHECKED {
        kept.remove(0);
    }
    kept.push((key, Instant::now(), files));
}

/// The listing a check of `key` kept, if it is recent: once, so a later download lists the folder afresh.
fn take_checked(key: &Listed) -> Option<ZipFiles> {
    let mut kept = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(_, at, _)| at.elapsed() < KEEP_CHECKED);
    let i = kept.iter().position(|(k, _, _)| k == key)?;
    Some(kept.remove(i).2)
}

/// Drops the listings no download took in time, so they don't wait in memory for the next check.
fn sweep_checked() {
    CHECKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, at, _)| at.elapsed() < KEEP_CHECKED);
}

/// A folder as a `.zip`, zipped on the blocking pool while the response streams it. Refused up front when its files
/// add up to more than [`MAX_ZIP_BYTES`] or number more than [`MAX_ZIP_FILES`]. A check keeps its listing for the
/// download that follows it, which zips what the check listed (files changed since are read as they are now, and the
/// download fails if they have grown past the cap).
async fn folder(
    checkout: std::path::PathBuf,
    rel: String,
    personal: bool,
    ignored: bool,
    check: bool,
) -> Result<Response, ApiError> {
    let name = name_of(&checkout, &rel);
    let prefix = if rel.is_empty() { String::new() } else { format!("{rel}/") };
    let gone = Arc::new(AtomicBool::new(false));
    let stop = SetOnDrop(gone.clone());
    let key = Listed { checkout: checkout.clone(), rel: rel.clone(), all: ignored || personal };
    let listed = key.clone();
    let (dir, files) = tokio::task::spawn_blocking(move || -> Result<(Dir, Vec<(String, u64)>), ApiError> {
        contained(&checkout, &rel)?;
        let dir = checkout_dir(&checkout)?;
        if !dir.metadata(at(&rel)).map_err(not_found)?.is_dir() {
            return Err(ApiError::invalid("that is a file: download it as it is"));
        }
        if !check && let Some(files) = take_checked(&listed) {
            return Ok((dir, files));
        }
        let hint = if ignored { ", or leave out ignored files" } else { "" };
        let too_large = |what: String| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                codes::TOO_LARGE,
                format!("this folder holds more than {what}. Download a smaller folder{hint}"),
            )
        };
        match zip_files(&checkout, &dir, &rel, listed.all, CAPS, &gone)? {
            Ok(files) => Ok((dir, files)),
            Err(Stopped::TooBig) => Err(too_large("2 GB of files; a download is at most 2 GB".into())),
            Err(Stopped::TooMany) => {
                Err(too_large(format!("{MAX_ZIP_FILES} files; a download holds at most {MAX_ZIP_FILES}")))
            }
            // Nobody is left to read it.
            Err(Stopped::Gone) => Err(ApiError::invalid("the download was stopped")),
        }
    })
    .await
    .map_err(ApiError::internal)??;
    drop(stop);
    if check {
        keep_checked(key, files);
        tokio::spawn(async {
            tokio::time::sleep(KEEP_CHECKED).await;
            sweep_checked();
        });
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
    let root = name.clone();
    tokio::task::spawn_blocking(move || {
        let mut out = Sender { tx: tx.clone(), buf: Vec::with_capacity(CHUNK) };
        let zipped = write_zip(&mut out, &dir, &root, &prefix, &files, MAX_ZIP_BYTES).and_then(|()| out.flush());
        if let Err(e) = zipped {
            // A download the user stopped is not worth a line in the log.
            if e.kind() != std::io::ErrorKind::BrokenPipe {
                tracing::warn!(error = %e, "zipping a folder for download failed");
            }
            let _ = tx.blocking_send(Err(e));
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|c| (c, rx)) });
    Ok(download(&format!("{name}.zip"), "application/zip", None, Body::from_stream(stream)))
}

/// Writes the `.zip` of `files` (paths under `prefix`, named `root/<the rest>` in it) to `out`. A file that went away
/// since it was listed is left out. Fails once the files read add up to more than `cap` bytes: they may have grown
/// since they were listed (a log, build output). Blocking.
fn write_zip(
    out: &mut impl Write,
    dir: &Dir,
    root: &str,
    prefix: &str,
    files: &[(String, u64)],
    cap: u64,
) -> std::io::Result<()> {
    use zip::write::SimpleFileOptions;
    let mut zip = zip::ZipWriter::new_stream(out);
    let mut left = cap;
    for (path, _) in files {
        let Ok(mut file) = dir.open(path) else { continue };
        let entry = format!("{root}/{}", path.strip_prefix(prefix).unwrap_or(path));
        let mut options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        if let Ok(m) = file.metadata() {
            if let Some(t) = m.modified().ok().and_then(|t| zip_time(t.into_std())) {
                options = options.last_modified_time(t);
            }
            #[cfg(unix)]
            {
                use cap_std::fs::PermissionsExt;
                options = options.unix_permissions(m.permissions().mode() & 0o777);
            }
        }
        zip.start_file(entry, options).map_err(std::io::Error::other)?;
        // One byte past what is left tells a file that reaches the cap from one that passes it.
        let read = std::io::copy(&mut (&mut file).take(left + 1), &mut zip)?;
        left = left.checked_sub(read).ok_or_else(|| {
            std::io::Error::other("the folder grew past the most a download holds while it was zipped")
        })?;
    }
    zip.finish().map_err(std::io::Error::other)?;
    Ok(())
}

/// A file's modified time as a zip entry keeps it: local time, to the even second (`None` before 1980).
fn zip_time(t: std::time::SystemTime) -> Option<zip::DateTime> {
    let t = jiff::Timestamp::try_from(t).ok()?.to_zoned_datetime(jiff::tz::TimeZone::system());
    let as_u8 = |n: i8| n as u8;
    zip::DateTime::from_date_and_time(
        u16::try_from(t.year()).ok()?,
        as_u8(t.month()),
        as_u8(t.day()),
        as_u8(t.hour()),
        as_u8(t.minute()),
        as_u8(t.second()),
    )
    .ok()
}

/// Hands what it is written to the response in chunks, waiting while the client is behind (so a slow download
/// holds a few chunks, never the whole zip). Fails with `BrokenPipe` once the client has gone.
struct Sender {
    tx: tokio::sync::mpsc::Sender<std::io::Result<Bytes>>,
    buf: Vec<u8>,
}

impl Write for Sender {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= CHUNK {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = Bytes::from(std::mem::replace(&mut self.buf, Vec::with_capacity(CHUNK)));
        self.tx.blocking_send(Ok(chunk)).map_err(|_| std::io::ErrorKind::BrokenPipe.into())
    }
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    axum::Router::new().route("/projects/{id}/files/download", axum::routing::get(self::get))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Quotes and backslashes can't be in a file name on Windows, but an attachment's name may carry them.
    #[test]
    fn a_name_is_quoted_safely_and_kept_exactly_in_filename_star() {
        assert_eq!(
            disposition("attachment", "Résumé \"v2\"\\x.txt"),
            "attachment; filename=\"R_sum_ _v2__x.txt\"; filename*=UTF-8''R%C3%A9sum%C3%A9%20%22v2%22%5Cx.txt"
        );
        assert_eq!(disposition("inline", "a.png"), "inline; filename=\"a.png\"; filename*=UTF-8''a.png");
    }

    fn folder_of(n: usize) -> (std::path::PathBuf, Dir) {
        let root = std::env::temp_dir().join(format!("pdt-zip-files-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        for i in 0..n {
            std::fs::write(root.join("a").join("b").join(format!("{i}.txt")), "12345").unwrap();
        }
        let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        (root, dir)
    }

    #[test]
    fn listing_a_folder_stops_at_a_cap_or_once_the_client_has_gone() {
        let (root, dir) = folder_of(10);
        let list = |caps, gone: bool| zip_files(&root, &dir, "", true, caps, &AtomicBool::new(gone)).unwrap();
        let all = list(Caps { bytes: 50, files: 10 }, false).unwrap();
        assert_eq!(all.len(), 10);
        assert_eq!(all[0], ("a/b/0.txt".to_string(), 5), "sorted, with sizes");
        assert_eq!(list(Caps { bytes: 49, files: 10 }, false), Err(Stopped::TooBig));
        assert_eq!(list(Caps { bytes: 50, files: 9 }, false), Err(Stopped::TooMany));
        assert_eq!(list(CAPS, true), Err(Stopped::Gone));
        drop(dir);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_checked_listing_is_taken_once_by_the_same_folder() {
        let at = |rel: &str, all| Listed {
            checkout: std::env::temp_dir().join(format!("pdt-checked-{}", std::process::id())),
            rel: rel.into(),
            all,
        };
        keep_checked(at("src", false), vec![("src/a".into(), 1)]);
        assert_eq!(take_checked(&at("src", true)), None, "not the listing with ignored files");
        assert_eq!(take_checked(&at("lib", false)), None);
        assert_eq!(take_checked(&at("src", false)), Some(vec![("src/a".to_string(), 1)]));
        assert_eq!(take_checked(&at("src", false)), None, "taken once");
    }

    /// A file that grew since it was listed can't take the `.zip` past its cap (PDT-860).
    #[test]
    fn zipping_stops_once_the_files_pass_the_cap() {
        let (root, dir) = folder_of(3);
        let files = zip_files(&root, &dir, "", true, CAPS, &AtomicBool::new(false)).unwrap().unwrap();
        let mut out = vec![];
        write_zip(&mut out, &dir, "r", "", &files, 15).unwrap();
        let zipped = zip::ZipArchive::new(std::io::Cursor::new(out)).unwrap();
        assert_eq!(zipped.len(), 3, "at the cap");
        std::fs::write(root.join("a").join("b").join("2.txt"), "123456").unwrap();
        let e = write_zip(&mut vec![], &dir, "r", "", &files, 15).unwrap_err();
        assert!(e.to_string().contains("grew past"), "{e}");
        drop(dir);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
