//! The Files view (editing PDT-157): a checkout's files as git sees them (`.gitignore`
//! honoured), a file's text, and saving, creating, renaming and deleting files. Paths never leave the checkout,
//! symlinks included, and `.git` is off limits. Every read and write goes through a handle on the checkout
//! ([`checkout_dir`]), so a folder swapped for a symlink after the checks still can't lead out. A save names the hash of the text it started from, so a file that
//! changed on disk since is never overwritten silently.
//!
//! A checkout on a remote instance (a remote attempt's worktree, or the remote project's checkout there, PDT-635) is
//! read and written there: each request is one call over the project link (`exec::files`), and the remote instance
//! runs the same operations (the `*_in` functions here) with the same checks on its own folders.

use crate::error::{ApiError, OrNotFound, codes};
use crate::extract::{ApiJson, ApiQuery};
use crate::routes::AppState;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path as FsPath, PathBuf};
use ts_rs::TS;

/// Files larger than this are not sent, nor saved.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FilesQuery {
    #[serde(default)]
    pub(crate) worktree_id: Option<String>,
    /// The remote project's checkout on this joined instance (instead of the project's own checkout).
    #[serde(default)]
    pub(crate) instance_id: Option<String>,
    #[serde(default)]
    pub(crate) path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FileEntry {
    pub name: String,
    /// Relative to the checkout, `/`-separated.
    pub path: String,
    pub dir: bool,
    /// Git status (`M`, `A`, `D`, `??`, ...); for a folder, `M` when anything inside changed.
    pub status: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FileContent {
    pub path: String,
    #[ts(type = "number")]
    pub size: u64,
    pub status: Option<String>,
    /// Set when the file is shown: not binary and at most 1 MB.
    pub text: Option<String>,
    pub binary: bool,
    pub too_large: bool,
    /// The SHA-256 of the file's bytes (hex), when they were read: a save sends it back as `baseHash`.
    pub hash: Option<String>,
}

/// `PUT /projects/{id}/files/content`: writes `text` to `path`. `baseHash` is the hash of the file as it was opened;
/// leave it out to create a file that must not exist yet.
#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SaveFile {
    #[serde(default)]
    #[ts(optional)]
    pub worktree_id: Option<String>,
    /// The remote project's checkout on this joined instance.
    #[serde(default)]
    #[ts(optional)]
    pub instance_id: Option<String>,
    pub path: String,
    pub text: String,
    #[serde(default)]
    #[ts(optional)]
    pub base_hash: Option<String>,
}

/// `POST /projects/{id}/files/rename`: moves a file or folder to a path that is free.
#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RenameFile {
    #[serde(default)]
    #[ts(optional)]
    pub worktree_id: Option<String>,
    /// The remote project's checkout on this joined instance.
    #[serde(default)]
    #[ts(optional)]
    pub instance_id: Option<String>,
    pub from: String,
    pub to: String,
}

/// `POST /projects/{id}/files/tell`: tells an agent session working in the checkout that the user changed files.
#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TellFilesChanged {
    pub session_id: String,
    pub paths: Vec<String>,
}

pub(crate) fn outside() -> ApiError {
    ApiError::bad_request(codes::PATH_OUTSIDE, "that path is outside the checkout")
}

/// `raw` as clean `/`-separated segments, refusing anything that could leave the checkout or reach a `.git` folder
/// (the checkout's, a submodule's or a nested repo's).
pub(crate) fn clean_path(raw: &str) -> Result<String, ApiError> {
    let mut parts = Vec::new();
    for seg in raw.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => return Err(outside()),
            s if s.contains(':') || s.contains('\0') => return Err(outside()),
            s => parts.push(s),
        }
    }
    if parts.iter().any(|s| is_git_name(s)) {
        return Err(outside());
    }
    Ok(parts.join("/"))
}

/// Whether a path segment names a `.git` folder on some file system: any case, with trailing dots and spaces (Windows
/// drops them, so `.git.` is `.git` there), or as its Windows short name (`GIT~1`).
pub(crate) fn is_git_name(seg: &str) -> bool {
    let seg = seg.trim_end_matches(['.', ' ']);
    if seg.eq_ignore_ascii_case(".git") {
        return true;
    }
    let lower = seg.to_ascii_lowercase();
    lower.strip_prefix("git~").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A path to write, as `clean_path` takes it, naming something.
pub(crate) fn clean_write_path(raw: &str) -> Result<String, ApiError> {
    let rel = clean_path(raw)?;
    if rel.is_empty() {
        return Err(ApiError::invalid("name a file"));
    }
    Ok(rel)
}

fn hash_of(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// The entries directly in a plain folder (a Personal project's), as `entries` takes them: a folder as `<dir>/.`.
/// Blocking.
fn plain_files(dir: &Dir, rel: &str) -> Vec<String> {
    let prefix = if rel.is_empty() { String::new() } else { format!("{rel}/") };
    let Ok(read) = dir.read_dir(at(rel)) else { return vec![] };
    let mut out: Vec<String> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if is_git_name(&name) {
                return None;
            }
            let dir = e.file_type().ok()?.is_dir();
            Some(if dir { format!("{prefix}{name}/.") } else { format!("{prefix}{name}") })
        })
        .collect();
    out.sort();
    out
}

/// Where a request's checkout is.
pub(crate) enum Checkout {
    /// A folder here; `plain` for a Personal project's (no git).
    Here { path: PathBuf, plain: bool },
    /// On a remote instance: a worktree's `branch` there, or (None) the remote project's checkout.
    Remote { instance: Box<pdt_core::link::RemoteInstance>, branch: Option<String> },
}

/// The checkout (the project's, one of its worktrees, or the remote project's on a joined instance) and the cleaned
/// path inside it.
pub(crate) async fn resolve(st: &AppState, project_id: &str, q: &FilesQuery) -> Result<(Checkout, String), ApiError> {
    let project = st.project(project_id).await?;
    let rel = clean_path(&q.path)?;
    if let Some(wid) = q.worktree_id.as_deref().filter(|w| !w.is_empty()) {
        let wt = st.store.get_worktree(wid).await?.filter(|w| w.project_id == project.id).or_404("worktree")?;
        let at = match crate::exec::worktree_instance(st, &wt).await? {
            Some(i) => Checkout::Remote { instance: Box::new(i), branch: Some(wt.branch) },
            None => Checkout::Here { path: PathBuf::from(wt.path), plain: false },
        };
        return Ok((at, rel));
    }
    if let Some(iid) = q.instance_id.as_deref().filter(|i| !i.is_empty()) {
        let instance = Box::new(crate::exec::remote_instance(st, &project.id, iid).await?);
        return Ok((Checkout::Remote { instance, branch: None }, rel));
    }
    Ok((Checkout::Here { path: PathBuf::from(&project.repo_path), plain: !project.has_repo() }, rel))
}

/// Refuses a path that resolves (through symlinks) outside the checkout or into a `.git` folder in it (a link to
/// `.git/config`). Missing paths pass: git may list a deleted file. Blocking.
pub(crate) fn contained(checkout: &FsPath, rel: &str) -> Result<PathBuf, ApiError> {
    let root = std::fs::canonicalize(checkout).map_err(|e| ApiError::io_404("checkout", "opening the checkout", e))?;
    let full = checkout.join(rel);
    if leads_away(&root, &full) {
        return Err(outside());
    }
    Ok(full)
}

/// Whether `full` resolves (through symlinks) outside `root`, the canonical checkout, or into a `.git` folder under
/// it. A missing path doesn't. Blocking.
pub(crate) fn leads_away(root: &FsPath, full: &FsPath) -> bool {
    let Ok(real) = std::fs::canonicalize(full) else { return false };
    match real.strip_prefix(root) {
        Ok(inside) => inside.components().any(|c| is_git_name(&c.as_os_str().to_string_lossy())),
        Err(_) => true,
    }
}

/// Like [`contained`], for a path that may not exist yet: its nearest existing folder must resolve inside the
/// checkout too (so a symlinked folder can't lead out). Blocking.
fn writable(checkout: &FsPath, rel: &str) -> Result<PathBuf, ApiError> {
    let root = std::fs::canonicalize(checkout).map_err(|e| ApiError::io_404("checkout", "opening the checkout", e))?;
    let full = contained(checkout, rel)?;
    let mut dir = full.parent();
    while let Some(d) = dir {
        if let Ok(real) = std::fs::canonicalize(d) {
            if !real.starts_with(&root) {
                return Err(outside());
            }
            break;
        }
        dir = d.parent();
    }
    Ok(full)
}

/// The checkout as a directory handle. Files are read and written through it (cap-std resolves each step of a path
/// beneath the handle), so a path can't leave the checkout even when a folder is swapped for a symlink between
/// [`contained`] / [`writable`] and the operation. Blocking.
pub(crate) fn checkout_dir(checkout: &FsPath) -> Result<Dir, ApiError> {
    Dir::open_ambient_dir(checkout, cap_std::ambient_authority())
        .map_err(|e| ApiError::io_404("checkout", "opening the checkout", e))
}

/// An error from an operation through [`checkout_dir`]: cap-std refuses a path that leads out as `PermissionDenied`.
pub(crate) fn io_err(e: std::io::Error) -> ApiError {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => outside(),
        _ => ApiError::from(e),
    }
}

/// `rel` as a [`Dir`] takes it: the checkout itself is `.`.
pub(crate) fn at(rel: &str) -> &str {
    if rel.is_empty() { "." } else { rel }
}

fn file_changed() -> ApiError {
    ApiError::conflict(codes::FILE_CHANGED, "the file changed on disk since it was opened")
}

/// The file as the view shows it. Blocking.
fn read_file(checkout: &FsPath, dir: &Dir, rel: String, personal: bool) -> Result<FileContent, ApiError> {
    let meta = dir.metadata(&rel).ok().filter(|m| m.is_file()).or_404("file")?;
    let status = if personal {
        None
    } else {
        // Asked of the file's folder: git's status takes folders.
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        pdt_git::status(checkout, dir)?.into_iter().find(|(p, _)| *p == rel).map(|(_, c)| c)
    };
    let size = meta.len();
    if size > MAX_FILE_BYTES {
        return Ok(FileContent { path: rel, size, status, text: None, binary: false, too_large: true, hash: None });
    }
    let bytes = dir.read(&rel).map_err(io_err)?;
    let hash = Some(hash_of(&bytes));
    let binary = bytes.iter().take(8000).any(|b| *b == 0);
    let text = if binary { None } else { String::from_utf8(bytes).ok() };
    Ok(FileContent { path: rel, size, status, binary: text.is_none(), text, too_large: false, hash })
}

/// The entries directly inside `dir`, from git's file list and status (folders first, then by name).
pub(crate) fn entries(dir: &str, files: &[String], status: &[(String, String)]) -> Vec<FileEntry> {
    let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
    let mut out: BTreeMap<(bool, String), FileEntry> = BTreeMap::new();
    for f in files {
        let Some(rest) = f.strip_prefix(&prefix) else { continue };
        let (name, is_dir) = match rest.split_once('/') {
            Some((d, _)) => (d, true),
            None => (rest, false),
        };
        let path = format!("{prefix}{name}");
        out.entry((!is_dir, name.to_string())).or_insert_with(|| FileEntry {
            name: name.to_string(),
            path,
            dir: is_dir,
            status: None,
        });
    }
    for e in out.values_mut() {
        e.status = if e.dir {
            let inside = format!("{}/", e.path);
            status.iter().any(|(p, _)| p.starts_with(&inside)).then(|| "M".to_string())
        } else {
            status.iter().find(|(p, _)| *p == e.path).map(|(_, c)| c.clone())
        };
    }
    out.into_values().collect()
}

/// The entries of the folder `rel`. Blocking.
pub(crate) fn list_in(checkout: &FsPath, rel: &str, personal: bool) -> Result<Vec<FileEntry>, ApiError> {
    contained(checkout, rel)?;
    if personal {
        return Ok(entries(rel, &plain_files(&checkout_dir(checkout)?, rel), &[]));
    }
    let files = pdt_git::list_files(checkout, rel)?;
    let status = pdt_git::status(checkout, rel)?;
    Ok(entries(rel, &files, &status))
}

/// The file `rel` as the view shows it. Blocking.
pub(crate) fn content_in(checkout: &FsPath, rel: String, personal: bool) -> Result<FileContent, ApiError> {
    if rel.is_empty() {
        return Err(ApiError::invalid("name a file"));
    }
    contained(checkout, &rel)?;
    read_file(checkout, &checkout_dir(checkout)?, rel, personal)
}

/// Runs `f` on the blocking pool.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f).await.map_err(ApiError::internal)?
}

pub(crate) async fn list(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(q): ApiQuery<FilesQuery>,
) -> Result<Json<Vec<FileEntry>>, ApiError> {
    let list = match resolve(&st, &id, &q).await? {
        (Checkout::Here { path, plain }, rel) => blocking(move || list_in(&path, &rel, plain)).await?,
        (Checkout::Remote { instance, branch }, rel) => {
            crate::exec::files(&st, &instance, branch, crate::exec::FilesOp::List { path: rel }).await?
        }
    };
    Ok(Json(list))
}

pub(crate) async fn content(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(q): ApiQuery<FilesQuery>,
) -> Result<Json<FileContent>, ApiError> {
    let file = match resolve(&st, &id, &q).await? {
        (Checkout::Here { path, plain }, rel) => blocking(move || content_in(&path, rel, plain)).await?,
        (Checkout::Remote { instance, branch }, rel) => {
            crate::exec::files(&st, &instance, branch, crate::exec::FilesOp::Content { path: rel }).await?
        }
    };
    Ok(Json(file))
}

/// Saves a file (or creates one, without `baseHash`). Refused with 409 `file_changed` when the file on disk is not
/// the one the editor started from, and `file_exists` when a new file's name is taken; binary and too-large files
/// stay read-only.
pub(crate) async fn save(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<SaveFile>,
) -> Result<Json<FileContent>, ApiError> {
    let rel = clean_write_path(&b.path)?;
    let q = FilesQuery { worktree_id: b.worktree_id, instance_id: b.instance_id, path: rel.clone() };
    let at = resolve(&st, &id, &q).await?;
    if b.text.len() as u64 > MAX_FILE_BYTES {
        return Err(too_large_to_save());
    }
    let file = match at {
        (Checkout::Here { path, plain }, rel) => {
            blocking(move || save_in(&path, rel, &b.text, b.base_hash.as_deref(), plain)).await?
        }
        (Checkout::Remote { instance, branch }, rel) => {
            let op = crate::exec::FilesOp::Save { path: rel, text: b.text, base_hash: b.base_hash };
            crate::exec::files(&st, &instance, branch, op).await?
        }
    };
    Ok(Json(file))
}

fn too_large_to_save() -> ApiError {
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, codes::TOO_LARGE, "files over 1 MB can't be edited here")
}

/// Writes `text` to `rel` (see [`save`]). Blocking.
pub(crate) fn save_in(
    checkout: &FsPath,
    rel: String,
    text: &str,
    base_hash: Option<&str>,
    personal: bool,
) -> Result<FileContent, ApiError> {
    let rel = clean_write_path(&rel)?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(too_large_to_save());
    }
    writable(checkout, &rel)?;
    let dir = checkout_dir(checkout)?;
    match dir.symlink_metadata(&rel) {
        Ok(_) => {
            let meta = dir.metadata(&rel).map_err(io_err)?;
            if meta.is_dir() {
                return Err(ApiError::conflict(codes::FILE_EXISTS, "a folder has that name"));
            }
            let Some(base) = base_hash else {
                return Err(ApiError::conflict(codes::FILE_EXISTS, "a file with that name exists"));
            };
            if meta.len() > MAX_FILE_BYTES {
                return Err(not_editable());
            }
            let bytes = dir.read(&rel).map_err(io_err)?;
            if bytes.iter().take(8000).any(|b| *b == 0) || std::str::from_utf8(&bytes).is_err() {
                return Err(not_editable());
            }
            if hash_of(&bytes) != base {
                return Err(file_changed());
            }
        }
        Err(_) if base_hash.is_some() => return Err(file_changed()),
        Err(_) => {
            if let Some((parent, _)) = rel.rsplit_once('/') {
                dir.create_dir_all(parent).map_err(io_err)?;
            }
        }
    }
    dir.write(&rel, text.as_bytes()).map_err(io_err)?;
    read_file(checkout, &dir, rel, personal)
}

fn not_editable() -> ApiError {
    ApiError::bad_request(codes::NOT_EDITABLE, "binary files and files over 1 MB can't be edited here")
}

/// Renames (moves) a file or folder inside the checkout; the new path must be free.
pub(crate) async fn rename(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<RenameFile>,
) -> Result<StatusCode, ApiError> {
    let from = clean_write_path(&b.from)?;
    let to = clean_write_path(&b.to)?;
    let q = FilesQuery { worktree_id: b.worktree_id, instance_id: b.instance_id, path: from.clone() };
    match resolve(&st, &id, &q).await? {
        (Checkout::Here { path, .. }, from) => blocking(move || rename_in(&path, &from, &to)).await?,
        (Checkout::Remote { instance, branch }, from) => {
            let op = crate::exec::FilesOp::Rename { from, to };
            crate::exec::files::<serde_json::Value>(&st, &instance, branch, op).await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Moves `from` to `to` (see [`rename`]). Blocking.
pub(crate) fn rename_in(checkout: &FsPath, from: &str, to: &str) -> Result<(), ApiError> {
    let (from, to) = (clean_write_path(from)?, clean_write_path(to)?);
    writable(checkout, &from)?;
    writable(checkout, &to)?;
    let dir = checkout_dir(checkout)?;
    if dir.symlink_metadata(&from).is_err() {
        return Err(ApiError::not_found("file"));
    }
    if dir.symlink_metadata(&to).is_ok() {
        return Err(ApiError::conflict(codes::FILE_EXISTS, "something already has that name"));
    }
    if to.starts_with(&format!("{from}/")) {
        return Err(ApiError::invalid("a folder can't move into itself"));
    }
    if let Some((parent, _)) = to.rsplit_once('/') {
        dir.create_dir_all(parent).map_err(io_err)?;
    }
    dir.rename(&from, &dir, &to).map_err(io_err)
}

/// Deletes a file (not a folder).
pub(crate) async fn delete(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(q): ApiQuery<FilesQuery>,
) -> Result<StatusCode, ApiError> {
    clean_write_path(&q.path)?;
    match resolve(&st, &id, &q).await? {
        (Checkout::Here { path, .. }, rel) => blocking(move || delete_in(&path, &rel)).await?,
        (Checkout::Remote { instance, branch }, rel) => {
            let op = crate::exec::FilesOp::Delete { path: rel };
            crate::exec::files::<serde_json::Value>(&st, &instance, branch, op).await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes the file `rel` (see [`delete`]). Blocking.
pub(crate) fn delete_in(checkout: &FsPath, rel: &str) -> Result<(), ApiError> {
    let rel = clean_write_path(rel)?;
    writable(checkout, &rel)?;
    let dir = checkout_dir(checkout)?;
    let meta = dir.symlink_metadata(&rel).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ApiError::not_found("file"),
        _ => io_err(e),
    })?;
    if meta.is_dir() {
        return Err(ApiError::invalid("only files can be deleted here"));
    }
    dir.remove_file(&rel).map_err(io_err)
}

/// The message an agent gets when the user changed files under it.
fn tell_text(paths: &[String]) -> String {
    let list = paths.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ");
    let (these, them) = if paths.len() == 1 { ("this file", "it") } else { ("these files", "them") };
    format!(
        "[{}] The user edited {these} in the Files view: {list}. Read {them} again before you change {them}.",
        pdt_core::brand::SHORT_NAME
    )
}

/// Tells an agent session of the project which files the user changed, through the outbox (it waits for the agent
/// to be free, as `session.send` does).
pub(crate) async fn tell(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<TellFilesChanged>,
) -> Result<StatusCode, ApiError> {
    let s = st.store.get_session(&b.session_id).await?.filter(|s| s.project_id == id);
    let s = s.or_404("session")?;
    if !crate::pm::takes_messages(&s) {
        return Err(ApiError::conflict(codes::SESSION_ENDED, "that session has ended or is not an agent"));
    }
    let paths = b.paths.iter().map(|p| clean_write_path(p)).collect::<Result<Vec<_>, _>>()?;
    if paths.is_empty() {
        return Err(ApiError::invalid("name a file"));
    }
    let m = pdt_store::SessionMessage {
        id: uuid::Uuid::now_v7().to_string(),
        attempt_id: None,
        session_id: Some(s.id.clone()),
        ticket_id: s.ticket.as_ref().map(|t| t.id.clone()),
        dedupe: None,
        text: tell_text(&paths),
        timeline: serde_json::Value::Null,
        run_id: None,
        step_id: None,
        status: "waiting".into(),
        told_session: None,
        created_at: crate::routes::now_ms(),
        resolved_at: None,
        by_user: true,
        pending_id: None,
        reopens: false,
    };
    st.store.queue_session_message(&m).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/projects/{id}/files", get(list))
        .route("/projects/{id}/files/content", get(content).put(save).delete(self::delete))
        .route("/projects/{id}/files/rename", post(rename))
        .route("/projects/{id}/files/tell", post(tell))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_and_away_from_git() {
        assert_eq!(clean_path("").unwrap(), "");
        assert_eq!(clean_path("/src//main.rs").unwrap(), "src/main.rs");
        assert_eq!(clean_path("src\\lib\\x.rs").unwrap(), "src/lib/x.rs");
        assert_eq!(clean_path("./a/./b").unwrap(), "a/b");
        for bad in [
            "..",
            "a/../../b",
            "C:\\Windows",
            "c:/x",
            ".git/config",
            ".GIT",
            "a\0b",
            ".git./config",
            ".git ",
            "GIT~1/HEAD",
            "nested/.git/config",
            "sub/GIT~2/HEAD",
        ] {
            assert!(clean_path(bad).is_err(), "{bad}");
        }
        assert_eq!(clean_path("docs/.git-notes").unwrap(), "docs/.git-notes");
        assert_eq!(clean_path("git~notes/x").unwrap(), "git~notes/x");
    }

    #[test]
    fn written_paths_never_reach_any_git_folder() {
        assert_eq!(clean_write_path("src/new.rs").unwrap(), "src/new.rs");
        assert_eq!(clean_write_path("docs/.gitignore").unwrap(), "docs/.gitignore");
        for bad in
            ["", "/", ".git/HEAD", "sub/.git/config", "sub/.GIT", "x/.git./y", "x/.git /y", "../x", "sub/GIT~12/x"]
        {
            assert!(clean_write_path(bad).is_err(), "{bad}");
        }
    }

    /// A link that stays inside the checkout but leads into a `.git` folder (its own or a nested repo's) is refused
    /// as if it led out.
    #[cfg(unix)]
    #[test]
    fn a_link_into_a_git_folder_is_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("checkout");
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        std::fs::create_dir_all(checkout.join("nested").join(".git")).unwrap();
        std::fs::write(checkout.join(".git").join("config"), "secret").unwrap();
        std::fs::write(checkout.join("nested").join(".git").join("config"), "secret").unwrap();
        std::fs::write(checkout.join("ok.txt"), "ok").unwrap();
        std::os::unix::fs::symlink(".git/config", checkout.join("cfglink")).unwrap();
        std::os::unix::fs::symlink("nested/.git", checkout.join("gitdir")).unwrap();
        std::os::unix::fs::symlink("ok.txt", checkout.join("oklink")).unwrap();
        for bad in ["cfglink", "gitdir", "gitdir/config"] {
            assert_eq!(contained(&checkout, bad).unwrap_err().code(), "path_outside", "{bad}");
        }
        for good in ["ok.txt", "oklink", "nested", "missing.txt"] {
            assert!(contained(&checkout, good).is_ok(), "{good}");
        }
    }

    /// The handle refuses a path that leads out by itself, so a folder swapped for a symlink after
    /// [`writable`] checked it still can't take a write outside.
    #[cfg(unix)]
    #[test]
    fn the_checkout_handle_never_follows_a_link_out() {
        let tmp = tempfile::tempdir().unwrap();
        let (checkout, outside_dir) = (tmp.path().join("checkout"), tmp.path().join("outside"));
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(&outside_dir, checkout.join("swapped")).unwrap();
        let dir = checkout_dir(&checkout).unwrap();
        let e = dir.write("swapped/new.txt", "x").map_err(io_err).unwrap_err();
        assert_eq!(e.code(), "path_outside");
        assert!(dir.read("swapped/secret.txt").is_err());
        assert!(dir.remove_file("swapped/secret.txt").is_err());
        assert!(dir.rename("swapped/secret.txt", &dir, "mine.txt").is_err());
        assert!(!outside_dir.join("new.txt").exists());
        assert_eq!(std::fs::read_to_string(outside_dir.join("secret.txt")).unwrap(), "secret");
        dir.write("inside.txt", "ok").unwrap();
        assert_eq!(std::fs::read_to_string(checkout.join("inside.txt")).unwrap(), "ok");
    }

    #[test]
    fn the_agent_is_told_which_files_changed() {
        assert_eq!(
            tell_text(&["a.rs".into()]),
            "[PDT] The user edited this file in the Files view: `a.rs`. Read it again before you change it."
        );
        assert!(
            tell_text(&["a.rs".into(), "b.rs".into()])
                .contains("these files in the Files view: `a.rs`, `b.rs`. Read them")
        );
    }

    #[test]
    fn entries_are_the_direct_children_with_status() {
        let files: Vec<String> =
            ["README.md", "src/main.rs", "src/deep/x.rs", "web/a.ts"].iter().map(|s| s.to_string()).collect();
        let status = vec![("src/deep/x.rs".to_string(), "??".to_string()), ("README.md".to_string(), "M".to_string())];
        let root = entries("", &files, &status);
        let names: Vec<(&str, bool, Option<&str>)> =
            root.iter().map(|e| (e.name.as_str(), e.dir, e.status.as_deref())).collect();
        assert_eq!(names, [("src", true, Some("M")), ("web", true, None), ("README.md", false, Some("M"))]);
        let src = entries("src", &files, &status);
        assert_eq!(src.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["src/deep", "src/main.rs"]);
    }
}
