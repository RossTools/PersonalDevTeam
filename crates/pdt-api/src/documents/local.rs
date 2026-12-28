//! PDT's local document provider (PDT-315): documents as files in the local documents folder (the project's, else the
//! host's, else `documents` in PDT's data folder), a doc as a `.md` and a sheet as a `.xlsx` (IronCalc, `pdt_sheet`),
//! with PDT's record, comments and charts in the store. Its reference to a file is the file's full path.
//!
//! An open sheet is live: pdtd holds one model per sheet ([`LocalProvider::live`]), which views load
//! ([`LocalProvider::sheet_bytes`]) and send their edits to as IronCalc diffs ([`LocalProvider::view_diffs`]); agents'
//! edits ([`DocumentProvider::apply`]) change the same model. Every change goes to the document's event stream
//! ([`LocalProvider::subscribe`]), numbered, so each view applies them in order and reloads when it missed one. A file
//! changed outside PDT is noticed when a view's stream next checks ([`LocalProvider::check_external`]).

use super::{CommentInput, DocumentProvider, NewFile, ProviderError, ProviderResult};
use crate::error::{ApiError, codes};
use crate::workflow::catalog::BoxFut;
use pdt_core::document::{
    Chart, ChartCut, ChartSeriesView, ChartView, CommentReply, DocumentBackup, DocumentComment, DocumentContent,
    DocumentEdit, DocumentKind, ProviderCapabilities, ProviderFile, ProviderSearch, cell_name, documents_folder,
    parse_range,
};
use pdt_core::document_ops::{EditError, apply_doc_edit};
use pdt_core::ticket::Actor;
use pdt_sheet::{Value, Workbook};
use pdt_store::{NewDocumentComment, Store};
use serde::Serialize;
use sha2::Digest;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::broadcast;

pub const ID: &str = "local";

/// A live sheet nobody has used for this long, with no view open, is dropped (the file has every change already).
const IDLE: Duration = Duration::from_secs(600);

/// The largest file PDT imports or a doc's image (bytes).
pub const MAX_FILE: usize = 50 * 1024 * 1024;

/// The largest document PDT keeps a copy of before an agent's unasked change (bytes, PDT-709).
const MAX_BACKUP: usize = 10 * 1024 * 1024;

/// What changed in a document, as its event stream sends it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DocEvent {
    /// A sheet's change: IronCalc diffs (base64), numbered; `from` is the view that made it (`pdt` for an agent's or
    /// PDT's own edit).
    Diffs { seq: u64, from: String, data: String },
    /// A sheet's model was replaced (its file changed outside PDT, or diffs could not be applied in order): load it
    /// again.
    Reload { seq: u64 },
    /// A doc's text changed (saved by someone else, an agent, or outside PDT).
    Changed { version: String },
    /// Its comments changed.
    Comments,
    /// A sheet's charts changed.
    Charts,
}

impl DocEvent {
    pub fn name(&self) -> &'static str {
        match self {
            DocEvent::Diffs { .. } => "diffs",
            DocEvent::Reload { .. } => "reload",
            DocEvent::Changed { .. } => "changed",
            DocEvent::Comments => "comments",
            DocEvent::Charts => "charts",
        }
    }
}

struct Live {
    wb: Workbook,
    /// The number of the last change (views send the one they have).
    seq: u64,
    used: Instant,
}

/// What a view's diffs did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DiffsApplied {
    /// The change's number.
    #[ts(type = "number")]
    pub seq: u64,
    /// Someone else changed the sheet since the view's last change: it should load the sheet again (it has both
    /// changes) and say so.
    pub conflict: bool,
}

/// A file to export.
pub struct Export {
    pub bytes: Vec<u8>,
    pub file_name: String,
    pub mime: &'static str,
}

/// What [`LocalProvider::restore`] wrote: the file's version, and whether a sheet's charts were put back too.
pub struct Restored {
    pub version: String,
    pub charts: ProviderResult<()>,
}

pub struct LocalProvider {
    store: Store,
    data_dir: PathBuf,
    home: crate::routes::HomeDir,
    files: Arc<Files>,
}

/// The provider's files and live sheets: everything that reads, parses or writes a file, called off the runtime's
/// threads ([`LocalProvider::blocking`]).
#[derive(Default)]
struct Files {
    /// One slot per live sheet, filled when it is first used: the map's lock is only held to find the slot, so
    /// loading one big workbook holds up that sheet alone.
    live: Mutex<HashMap<String, Arc<Mutex<Option<Live>>>>>,
    events: Mutex<HashMap<String, broadcast::Sender<DocEvent>>>,
    /// Each file's version as PDT last wrote or read it, to notice changes made outside PDT.
    known: Mutex<HashMap<String, Seen>>,
    /// Per doc: held while its file is read and remembered or written, so those don't interleave.
    doc_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Where a deleted document's files go ([`LocalProvider::set_trash`]); none (a bare `Files`) refuses deletes.
    trash: Mutex<Option<Trash>>,
}

/// Moves a deleted document's files (its file, and a doc's images folder) somewhere they can be got back from, never
/// deleting them for good (PDT-971): pdtd's is the OS trash ([`os_trash`]); a test state's a folder in its data
/// folder ([`folder_trash`]), so tests never fill the machine's trash.
pub type Trash = Arc<dyn Fn(&[PathBuf]) -> std::io::Result<()> + Send + Sync>;

/// The OS trash (the Trash, the Recycle Bin, the freedesktop trash), where the user can put a deleted file back.
pub fn os_trash(paths: &[PathBuf]) -> std::io::Result<()> {
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::default();
    // Finder's way asks for permission to script Finder and plays its sound; the file manager's does neither.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(&mut ctx, trash::macos::DeleteMethod::NsFileManager);
    ctx.delete_all(paths).map_err(std::io::Error::other)
}

/// Moves deleted files into `folder` (made when needed), each under a name not taken there yet.
pub fn folder_trash(folder: PathBuf) -> Trash {
    Arc::new(move |paths: &[PathBuf]| {
        std::fs::create_dir_all(&folder)?;
        for p in paths {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut to = folder.join(&name);
            let mut n = 2;
            while taken(&to) {
                to = folder.join(format!("{n} {name}"));
                n += 1;
            }
            std::fs::rename(p, &to)?;
        }
        Ok(())
    })
}

/// A file's version as PDT last saw it, and its modified time and length then.
struct Seen {
    version: String,
    stamp: Option<Stamp>,
}

type Stamp = (SystemTime, u64);

/// A file modified this recently may change again within its file system's clock tick without its stamp moving, so
/// its bytes are read all the same.
const SETTLED: Duration = Duration::from_secs(3);

fn stamp_of(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Whether a stamp can stand for the file's bytes: it is old enough that a later write would move it.
fn settled(stamp: &Stamp) -> bool {
    SystemTime::now().duration_since(stamp.0).is_ok_and(|age| age >= SETTLED)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// The local provider's failures are PDT's own, never `ProviderError::Failed` (a 502 that blames a service, PDT-831):
// a store error says what the API says for it, a full disk is a failed write the Inbox hears of.

/// A file write's failure: a full disk or read-only volume is `write_failed`, which the Inbox hears of.
fn saving(e: std::io::Error) -> ProviderError {
    ProviderError::local(ApiError::io("saving the document", e))
}

/// A file removal's failure.
fn deleting(e: std::io::Error) -> ProviderError {
    ProviderError::local(ApiError::io("deleting the document", e))
}

/// The trash's failure (a Linux machine with no desktop trash, a volume or network share without one): a 409 the
/// dialog answers by offering to delete the file permanently (PDT-1025).
fn untrashable(e: std::io::Error) -> ProviderError {
    tracing::warn!("moving a deleted document to the trash failed: {e}");
    ProviderError::local(ApiError::conflict(
        codes::TRASH_UNAVAILABLE,
        format!("the file can't go to the trash here ({e}); delete it permanently instead"),
    ))
}

/// A failure that isn't the disk's or the database's (IronCalc's, a blocking task's): logged, said as a 500.
fn internal(e: impl std::fmt::Display) -> ProviderError {
    ProviderError::local(ApiError::internal(e))
}

/// A file read's failure: [`ProviderError::NotFound`] only when the file is missing (PDT-524).
fn io_failed(e: std::io::Error) -> ProviderError {
    if e.kind() == std::io::ErrorKind::NotFound {
        return ProviderError::NotFound;
    }
    ProviderError::local(ApiError::io("reading the document", e))
}

/// The file a reference names, checked to be a doc or sheet that exists and is no symlink: a commit that turns an
/// imported doc into a link to a file elsewhere isn't read or written through it (PDT-994).
fn path_of(reference: &str) -> ProviderResult<(PathBuf, DocumentKind)> {
    let p = PathBuf::from(reference);
    let kind = kind_of(&p).ok_or(ProviderError::NotFound)?;
    if !p.is_absolute() || !plain_file(&p) {
        return Err(ProviderError::NotFound);
    }
    Ok((p, kind))
}

fn sheet_name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A file's version: a hash of its bytes.
fn version_of(bytes: &[u8]) -> String {
    hex::encode(&sha2::Sha256::digest(bytes)[..8])
}

/// How many folders down the import search looks.
const SEARCH_DEPTH: usize = 4;
/// How many files and folders the import search looks at, at most.
const SEARCH_ENTRIES: usize = 20_000;

fn kind_of(path: &Path) -> Option<DocumentKind> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "md" | "markdown" => Some(DocumentKind::Doc),
        "xlsx" => Some(DocumentKind::Sheet),
        _ => None,
    }
}

/// A file name from a title: letters, digits, spaces, `-` and `_` (others become `-`), at most 80 characters.
pub fn file_stem(title: &str) -> String {
    let s: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '-' })
        .take(80)
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches(|c| c == '-' || c == ' ').to_string();
    if s.is_empty() { "Untitled".into() } else { s }
}

/// Whether `p` is a file itself, not a symlink (to a file or not).
fn plain_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

/// Whether `p` is a folder itself, not a symlink to one.
fn plain_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// Whether anything is at `p`, a dangling symlink included.
fn taken(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// A path in `folder` for a new file named after `stem` that doesn't exist yet (`Plan.md`, `Plan 2.md`, …).
fn free_path(folder: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} {n}.{ext}") };
        let p = folder.join(name);
        if !taken(&p) && !taken(&assets_dir(&p)) {
            return p;
        }
        n += 1;
    }
}

/// Where a doc's images go: `<name>.assets/` beside it.
fn assets_dir(doc: &Path) -> PathBuf {
    let stem = doc.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    doc.with_file_name(format!("{stem}.assets"))
}

/// Writes beside the file, then renames over it, so a reader never sees half a file. The file beside it has a fresh
/// random name and is made new (`create_new` never opens a symlink), so a `<doc>.tmp` link a repository commits
/// can't send the text elsewhere (PDT-994); the rename replaces a link at `path` itself, never its target.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = write_new(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Writes a file that doesn't exist yet: fails on anything already there, a symlink included.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(bytes)
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Text(t) => t.trim().replace(',', "").parse().ok(),
        Value::Empty => None,
    }
}

/// Marks an error from a cell edit that the local provider can't do at all.
const UNSUPPORTED: &str = "unsupported: ";

fn edit_error(e: EditError) -> ProviderError {
    match e {
        EditError::Unsupported(m) => ProviderError::Unsupported(m),
        EditError::Invalid(m) => ProviderError::Invalid(m),
    }
}

/// A chart with its numbers: its data range's first column (under the header row) labels it, and each other column
/// is a series named by its header. The range is cut to the used cells and to what a chart draws
/// ([`Workbook::chart_range`]), so a chart over whole columns reads only the rows in use.
fn chart_view(wb: &Workbook, sheet: String, chart: Chart) -> ChartView {
    let mut labels = Vec::new();
    let mut series = Vec::new();
    let mut cut = ChartCut::default();
    if let Ok(Some((((r1, c1), (r2, c2)), limits))) = wb.chart_range(&sheet, &chart.spec.data) {
        cut = limits;
        let range = |a: (usize, usize), b: (usize, usize)| format!("{}:{}", cell_name(a.0, a.1), cell_name(b.0, b.1));
        let header =
            wb.shown(&sheet, &range((r1, c1), (r1, c2))).ok().and_then(|r| r.into_iter().next()).unwrap_or_default();
        if r2 > r1 {
            labels = wb
                .shown(&sheet, &range((r1 + 1, c1), (r2, c1)))
                .map(|rows| rows.into_iter().flatten().collect())
                .unwrap_or_default();
            for c in c1 + 1..=c2 {
                let values = wb
                    .values(&sheet, &range((r1 + 1, c), (r2, c)))
                    .map(|rows| rows.iter().flatten().map(number).collect())
                    .unwrap_or_default();
                let name = header.get(c - c1).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| cell_name(r1, c));
                series.push(ChartSeriesView { name, values });
            }
        }
    }
    ChartView { sheet, chart, labels, series, cut }
}

impl Files {
    /// A document's event sender, made when it has none; senders nobody listens to any more are let go.
    fn sender(&self, reference: &str) -> broadcast::Sender<DocEvent> {
        let mut all = lock(&self.events);
        all.retain(|r, tx| r == reference || tx.receiver_count() > 0);
        all.entry(reference.to_string()).or_insert_with(|| broadcast::channel(256).0).clone()
    }

    fn send(&self, reference: &str, e: DocEvent) {
        if let Some(tx) = lock(&self.events).get(reference) {
            let _ = tx.send(e);
        }
    }

    /// Remembers a file's version as PDT wrote or read it, with its stamp (taken before a read, after a write).
    fn remember(&self, reference: &str, version: &str, stamp: Option<Stamp>) {
        lock(&self.known).insert(reference.to_string(), Seen { version: version.to_string(), stamp });
    }

    /// Remembers the version of a file PDT just wrote.
    fn wrote(&self, reference: &str, bytes: &[u8]) -> String {
        let v = version_of(bytes);
        self.remember(reference, &v, stamp_of(Path::new(reference)));
        v
    }

    /// Whether the file is as PDT last saw it, by its modified time and length (no read).
    fn unchanged(&self, reference: &str, stamp: Option<&Stamp>) -> bool {
        let Some(stamp) = stamp.filter(|s| settled(s)) else { return false };
        lock(&self.known).get(reference).is_some_and(|s| s.stamp.as_ref() == Some(stamp))
    }

    /// Runs `f` on the live model of a sheet, loaded from its file when it isn't held yet. Sheets idle for a while,
    /// with no view open, are let go first.
    fn with_live<R>(&self, reference: &str, f: impl FnOnce(&mut Live) -> R) -> ProviderResult<R> {
        let (path, kind) = path_of(reference)?;
        if kind != DocumentKind::Sheet {
            return Err(ProviderError::Unsupported("a text document has no sheets or cells".into()));
        }
        let slot = {
            let mut all = lock(&self.live);
            let watched: Vec<String> = {
                let ev = lock(&self.events);
                ev.iter().filter(|(_, tx)| tx.receiver_count() > 0).map(|(r, _)| r.clone()).collect()
            };
            all.retain(|r, slot| {
                r == reference
                    || watched.contains(r)
                    || match slot.try_lock() {
                        Ok(l) => l.as_ref().is_some_and(|l| l.used.elapsed() < IDLE),
                        Err(std::sync::TryLockError::Poisoned(l)) => {
                            l.into_inner().as_ref().is_some_and(|l| l.used.elapsed() < IDLE)
                        }
                        // In use (or loading) right now.
                        Err(std::sync::TryLockError::WouldBlock) => true,
                    }
            });
            all.entry(reference.to_string()).or_default().clone()
        };
        let mut slot = lock(&slot);
        let l = match &mut *slot {
            Some(l) => l,
            empty => {
                let stamp = stamp_of(&path);
                let bytes = std::fs::read(&path).map_err(io_failed)?;
                let mut wb = Workbook::from_xlsx(&bytes, &sheet_name(&path)).map_err(ProviderError::Invalid)?;
                wb.flush();
                self.remember(reference, &version_of(&bytes), stamp);
                empty.insert(Live { wb, seq: 0, used: Instant::now() })
            }
        };
        l.used = Instant::now();
        Ok(f(l))
    }

    /// Reads a live sheet's file again (dropping what isn't saved), and tells its views to reload.
    fn reread(&self, reference: &str, l: &mut Live) {
        let path = Path::new(reference);
        let stamp = stamp_of(path);
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(mut wb) = Workbook::from_xlsx(&bytes, &sheet_name(path))
        {
            wb.flush();
            l.wb = wb;
            self.remember(reference, &version_of(&bytes), stamp);
        }
        l.seq += 1;
        self.send(reference, DocEvent::Reload { seq: l.seq });
    }

    /// Saves a live sheet to its file, and remembers the version written.
    fn save(&self, reference: &str, l: &Live) -> ProviderResult<String> {
        let bytes = l.wb.to_xlsx().map_err(internal)?;
        write_atomic(Path::new(reference), &bytes).map_err(saving)?;
        Ok(self.wrote(reference, &bytes))
    }

    /// What the file is now, to restore it from later (none when it is larger than [`MAX_BACKUP`]), with the version
    /// of the file it was taken from. A sheet's comes from its live model, the one edits apply to, once its file shows
    /// it is small enough (PDT-783: a big sheet isn't serialized to find out); the model is saved to the file with
    /// every change, so the file's version stands for it.
    fn backup(&self, reference: &str) -> ProviderResult<Option<(Vec<u8>, String)>> {
        let (path, kind) = path_of(reference)?;
        if std::fs::metadata(&path).map_err(io_failed)?.len() > MAX_BACKUP as u64 {
            return Ok(None);
        }
        let (bytes, version) = match kind {
            DocumentKind::Doc => {
                let doc = self.doc_lock(reference);
                let _held = lock(&doc);
                let bytes = std::fs::read(&path).map_err(io_failed)?;
                let v = version_of(&bytes);
                (bytes, v)
            }
            DocumentKind::Sheet => self.with_live(reference, |l| {
                let v = version_of(&std::fs::read(&path).map_err(io_failed)?);
                Ok::<_, ProviderError>((l.wb.to_xlsx().map_err(internal)?, v))
            })??,
        };
        Ok((bytes.len() <= MAX_BACKUP).then_some((bytes, version)))
    }

    /// Writes a backup over the file; open views load it again. The version written. With `over`, only while the
    /// file is still that version, checked under the same lock as the write (PDT-918): an edit since is never
    /// overwritten unkept.
    fn restore(&self, reference: &str, bytes: &[u8], over: Option<&str>) -> ProviderResult<String> {
        let (path, kind) = path_of(reference)?;
        let still = |path: &Path| -> ProviderResult<()> {
            let Some(over) = over else { return Ok(()) };
            if version_of(&std::fs::read(path).map_err(io_failed)?) == over {
                Ok(())
            } else {
                Err(ProviderError::Local {
                    status: 409,
                    code: super::access::RESTORE_CHANGED,
                    message: "The document changed while it was being restored, so nothing was restored: try again"
                        .into(),
                })
            }
        };
        match kind {
            DocumentKind::Doc => {
                let doc = self.doc_lock(reference);
                let _held = lock(&doc);
                // Deleted meanwhile: it isn't written back.
                if !plain_file(&path) {
                    return Err(ProviderError::NotFound);
                }
                still(&path)?;
                write_atomic(&path, bytes).map_err(saving)?;
                let v = self.wrote(reference, bytes);
                self.send(reference, DocEvent::Changed { version: v.clone() });
                Ok(v)
            }
            DocumentKind::Sheet => {
                Workbook::from_xlsx(bytes, &sheet_name(&path)).map_err(ProviderError::Invalid)?;
                self.with_live(reference, |l| {
                    still(&path)?;
                    write_atomic(&path, bytes).map_err(saving)?;
                    self.reread(reference, l);
                    Ok(version_of(bytes))
                })?
            }
        }
    }

    fn sheet_bytes(&self, reference: &str) -> ProviderResult<(Vec<u8>, u64)> {
        self.with_live(reference, |l| (l.wb.to_bytes(), l.seq))
    }

    fn view_diffs(&self, reference: &str, view: &str, seq: u64, diffs: &[u8]) -> ProviderResult<DiffsApplied> {
        self.with_live(reference, |l| {
            let conflict = seq != l.seq;
            if let Err(e) = l.wb.apply_diffs(diffs) {
                // A half-applied list: the model is read from the file again, and every view reloads it.
                self.reread(reference, l);
                return Err(ProviderError::Invalid(format!("the change could not be applied: {e}")));
            }
            l.seq += 1;
            self.save(reference, l)?;
            let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, diffs);
            self.send(reference, DocEvent::Diffs { seq: l.seq, from: view.to_string(), data });
            Ok(DiffsApplied { seq: l.seq, conflict })
        })?
    }

    fn check_external(&self, reference: &str) {
        let Ok((path, kind)) = path_of(reference) else { return };
        match kind {
            DocumentKind::Doc => {
                // Read, compare and remember under the doc's lock, so a save (which holds it while it writes and
                // remembers) can't land in between and make the old file look like a change.
                let doc = self.doc_lock(reference);
                let _held = lock(&doc);
                let stamp = stamp_of(&path);
                if self.unchanged(reference, stamp.as_ref()) {
                    return;
                }
                let Ok(bytes) = std::fs::read(&path) else { return };
                if let Some(v) = self.changed_outside(reference, &bytes, stamp) {
                    self.send(reference, DocEvent::Changed { version: v });
                }
            }
            DocumentKind::Sheet => {
                let Some(slot) = lock(&self.live).get(reference).cloned() else {
                    // Not open: nothing to reload; what the file is now is read when it opens.
                    return;
                };
                // The same for a live sheet: its saves hold its lock while they write and remember.
                let mut slot = lock(&slot);
                let Some(l) = slot.as_mut() else { return };
                let stamp = stamp_of(&path);
                if self.unchanged(reference, stamp.as_ref()) {
                    return;
                }
                let Ok(bytes) = std::fs::read(&path) else { return };
                if self.changed_outside(reference, &bytes, stamp).is_none() {
                    return;
                }
                let Ok(mut wb) = Workbook::from_xlsx(&bytes, &sheet_name(&path)) else { return };
                wb.flush();
                l.wb = wb;
                l.seq += 1;
                self.send(reference, DocEvent::Reload { seq: l.seq });
            }
        }
    }

    /// The file's new version when it differs from the one PDT last wrote or read (and remembers it); none when it
    /// is the same, or PDT hadn't seen the file yet.
    fn changed_outside(&self, reference: &str, bytes: &[u8], stamp: Option<Stamp>) -> Option<String> {
        let v = version_of(bytes);
        let before = lock(&self.known).insert(reference.to_string(), Seen { version: v.clone(), stamp });
        before.is_some_and(|b| b.version != v).then_some(v)
    }

    /// The lock a doc's file is read, written and remembered under; the locks nobody holds are let go.
    fn doc_lock(&self, reference: &str) -> Arc<Mutex<()>> {
        let mut all = lock(&self.doc_locks);
        all.retain(|r, l| r == reference || Arc::strong_count(l) > 1);
        all.entry(reference.to_string()).or_default().clone()
    }

    fn chart_views(&self, reference: &str, charts: Vec<(String, Chart)>) -> ProviderResult<Vec<ChartView>> {
        self.with_live(reference, |l| {
            charts.into_iter().map(|(sheet, chart)| chart_view(&l.wb, sheet, chart)).collect()
        })
    }

    fn export(&self, reference: &str, title: &str, format: &str, sheet: Option<&str>) -> ProviderResult<Export> {
        let (path, kind) = path_of(reference)?;
        let stem = file_stem(title);
        match (kind, format) {
            (DocumentKind::Doc, "md") => Ok(Export {
                bytes: std::fs::read(&path).map_err(io_failed)?,
                file_name: format!("{stem}.md"),
                mime: "text/markdown; charset=utf-8",
            }),
            (DocumentKind::Sheet, "xlsx") => {
                let bytes = self.with_live(reference, |l| l.wb.to_xlsx().map_err(internal))??;
                Ok(Export {
                    bytes,
                    file_name: format!("{stem}.xlsx"),
                    mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                })
            }
            (DocumentKind::Sheet, "csv") => self.with_live(reference, |l| {
                let names = l.wb.sheet_names();
                let name = sheet.map(str::to_string).unwrap_or_else(|| names[0].clone());
                let csv = l.wb.to_csv(&name).map_err(ProviderError::Invalid)?;
                let file_name =
                    if names.len() > 1 { format!("{stem} - {}.csv", file_stem(&name)) } else { format!("{stem}.csv") };
                Ok(Export { bytes: csv.into_bytes(), file_name, mime: "text/csv; charset=utf-8" })
            })?,
            (DocumentKind::Doc, _) => Err(ProviderError::Invalid("a text document exports as md".into())),
            (DocumentKind::Sheet, _) => Err(ProviderError::Invalid("a spreadsheet exports as xlsx or csv".into())),
        }
    }

    fn import_file(&self, folder: &Path, name: &str, bytes: &[u8]) -> ProviderResult<(ProviderFile, Vec<String>)> {
        let given = Path::new(name);
        let ext = given.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let title = given.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Imported".into());
        let title = pdt_core::document::clean_title(&title).unwrap_or_else(|_| "Imported".into());
        std::fs::create_dir_all(folder).map_err(saving)?;
        let (path, data, kind, dropped) = match ext.as_str() {
            "md" | "markdown" | "txt" => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| ProviderError::Invalid(format!("{name} is not a text file")))?;
                (free_path(folder, &file_stem(&title), "md"), text.as_bytes().to_vec(), DocumentKind::Doc, vec![])
            }
            "xlsx" => {
                let dropped = pdt_sheet::dropped_parts(bytes);
                let wb = Workbook::from_xlsx(bytes, &title).map_err(ProviderError::Invalid)?;
                (
                    free_path(folder, &file_stem(&title), "xlsx"),
                    wb.to_xlsx().map_err(internal)?,
                    DocumentKind::Sheet,
                    dropped,
                )
            }
            "csv" | "tsv" => {
                let text = String::from_utf8_lossy(bytes);
                let wb = Workbook::from_csv(&text, &title, "Sheet1").map_err(ProviderError::Invalid)?;
                (
                    free_path(folder, &file_stem(&title), "xlsx"),
                    wb.to_xlsx().map_err(internal)?,
                    DocumentKind::Sheet,
                    vec![],
                )
            }
            _ => {
                return Err(ProviderError::Invalid(
                    "PDT imports .md (a doc), and .xlsx or .csv (a spreadsheet)".into(),
                ));
            }
        };
        write_atomic(&path, &data).map_err(saving)?;
        let reference = path.to_string_lossy().into_owned();
        let version = self.wrote(&reference, &data);
        let modified = modified_ms(&path);
        Ok((
            ProviderFile { reference, title, kind, url: None, version: Some(version), modified, modified_by: None },
            dropped,
        ))
    }

    fn save_image(&self, reference: &str, name: &str, bytes: &[u8]) -> ProviderResult<String> {
        let (path, kind) = path_of(reference)?;
        if kind != DocumentKind::Doc {
            return Err(ProviderError::Unsupported("images go in text documents".into()));
        }
        let given = Path::new(name);
        let ext = given.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if !["png", "jpg", "jpeg", "gif", "webp", "svg"].contains(&ext.as_str()) {
            return Err(ProviderError::Invalid("an image is a .png, .jpg, .gif, .webp or .svg".into()));
        }
        let stem = file_stem(&given.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
            .replace(' ', "-");
        // Under the doc's lock, so an image never lands beside a doc deleted at the same moment.
        let doc = self.doc_lock(reference);
        let _held = lock(&doc);
        if !plain_file(&path) {
            return Err(ProviderError::NotFound);
        }
        let dir = assets_dir(&path);
        if !plain_dir(&dir) {
            // Made here, or refused when a symlink (or a file) has the name.
            std::fs::create_dir(&dir).map_err(saving)?;
        }
        let mut n = 1;
        let file = loop {
            let f = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
            if !taken(&dir.join(&f)) {
                break f;
            }
            n += 1;
        };
        write_new(&dir.join(&file), bytes).map_err(saving)?;
        let folder = dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(format!("{}/{file}", folder.replace(' ', "%20")))
    }

    fn asset(&self, reference: &str, rel: &str) -> ProviderResult<(Vec<u8>, &'static str)> {
        let (path, _) = path_of(reference)?;
        let rel = rel.replace("%20", " ");
        let mut parts = rel.split('/').filter(|p| !p.is_empty());
        let (Some(folder), Some(file), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(ProviderError::NotFound);
        };
        let dir = assets_dir(&path);
        if dir.file_name().map(|n| n.to_string_lossy() != folder).unwrap_or(true) || !plain_file_name(file) {
            return Err(ProviderError::NotFound);
        }
        // Neither the folder nor the image is followed when it is a symlink.
        if !plain_dir(&dir) || !plain_file(&dir.join(file)) {
            return Err(ProviderError::NotFound);
        }
        let bytes = std::fs::read(dir.join(file)).map_err(io_failed)?;
        let mime = match Path::new(file).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            Some("svg") => "image/svg+xml",
            _ => "application/octet-stream",
        };
        Ok((bytes, mime))
    }

    fn read_now(&self, reference: &str) -> ProviderResult<DocumentContent> {
        let (path, kind) = path_of(reference)?;
        match kind {
            DocumentKind::Doc => {
                let doc = self.doc_lock(reference);
                let _held = lock(&doc);
                let stamp = stamp_of(&path);
                let bytes = std::fs::read(&path).map_err(io_failed)?;
                let v = version_of(&bytes);
                self.remember(reference, &v, stamp);
                Ok(DocumentContent::Doc { markdown: String::from_utf8_lossy(&bytes).into_owned(), version: Some(v) })
            }
            DocumentKind::Sheet => {
                let sheets = self.with_live(reference, |l| l.wb.sheets().map_err(internal))??;
                Ok(DocumentContent::Sheet { sheets, version: self.version_now(reference) })
            }
        }
    }

    /// The file's version: the one PDT last saw when the file's stamp hasn't moved since, else a hash of it now.
    fn version_now(&self, reference: &str) -> Option<String> {
        let stamp = stamp_of(Path::new(reference));
        if self.unchanged(reference, stamp.as_ref()) {
            return lock(&self.known).get(reference).map(|s| s.version.clone());
        }
        std::fs::read(reference).ok().map(|b| version_of(&b))
    }

    fn apply_text(&self, reference: &str, edits: &[DocumentEdit]) -> ProviderResult<String> {
        let (path, _) = path_of(reference)?;
        let doc = self.doc_lock(reference);
        let _held = lock(&doc);
        let mut text = String::from_utf8_lossy(&std::fs::read(&path).map_err(io_failed)?).into_owned();
        for e in edits {
            text = apply_doc_edit(&text, e).map_err(edit_error)?;
        }
        write_atomic(&path, text.as_bytes()).map_err(saving)?;
        let v = self.wrote(reference, text.as_bytes());
        self.send(reference, DocEvent::Changed { version: v.clone() });
        Ok(v)
    }

    /// Cell edits on the live model, in order: all or none (a failed list leaves the model as the file has it).
    /// `chart_sheets` names the sheet of each chart already there (by id), to check an updated chart's range.
    fn apply_cells(
        &self,
        reference: &str,
        edits: &[DocumentEdit],
        chart_sheets: &[(String, String)],
    ) -> ProviderResult<String> {
        self.with_live(reference, |l| {
            let r = edits.iter().try_for_each(|e| match e {
                DocumentEdit::SetCells { sheet, cell, values } => l.wb.set_cells(sheet, cell, values),
                DocumentEdit::AddSheet { name } => l.wb.add_sheet(name),
                DocumentEdit::RenameSheet { sheet, name } => l.wb.rename_sheet(sheet, name),
                DocumentEdit::DeleteSheet { sheet } => l.wb.delete_sheet(sheet),
                DocumentEdit::FormatRange { sheet, range, format } => l.wb.format(sheet, range, format),
                DocumentEdit::ConditionalFormat { sheet, range, when, format } => {
                    l.wb.conditional_format(sheet, range, when, format)
                }
                DocumentEdit::Sort { sheet, range, by, header } => l.wb.sort(sheet, range, by, *header),
                DocumentEdit::Filter { sheet, range, column, when } => l.wb.filter(sheet, range, column, when),
                DocumentEdit::ClearFilter { sheet } => l.wb.clear_filter(sheet),
                DocumentEdit::AddChart { sheet, chart, .. } => l.wb.check_chart(sheet, &chart.data),
                DocumentEdit::UpdateChart { id, chart } => {
                    parse_range(&chart.data).ok_or_else(|| format!("{} is not a range", chart.data))?;
                    // A chart whose sheet was renamed earlier in the list is checked when it is drawn.
                    match chart_sheets.iter().find(|(c, _)| c == id) {
                        Some((_, sheet)) if l.wb.sheet_index(sheet).is_ok() => l.wb.check_chart(sheet, &chart.data),
                        _ => Ok(()),
                    }
                }
                DocumentEdit::DeleteChart { .. } => Ok(()),
                DocumentEdit::SetBorders { sheet, range, style, color, inner } => {
                    l.wb.borders(sheet, range, *style, color.as_deref(), *inner)
                }
                DocumentEdit::ColumnWidth { sheet, columns, width } => l.wb.column_width(sheet, columns, *width),
                DocumentEdit::Freeze { sheet, rows, columns } => l.wb.freeze(sheet, *rows, *columns),
                DocumentEdit::Validate { .. } => {
                    Err(format!("{UNSUPPORTED}PDT's local sheets have no data validation yet: leave validate out"))
                }
                e => Err(format!("{UNSUPPORTED}{} is for text documents, and this is a spreadsheet", e.op())),
            });
            if let Err(e) = r {
                // Undo what part of the list did by reading the file again; open views reload.
                self.reread(reference, l);
                return Err(match e.strip_prefix(UNSUPPORTED) {
                    Some(m) => ProviderError::Unsupported(m.to_string()),
                    None => ProviderError::Invalid(e),
                });
            }
            let diffs = l.wb.flush();
            let v = self.save(reference, l)?;
            if diffs.len() > 1 {
                l.seq += 1;
                let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &diffs);
                self.send(reference, DocEvent::Diffs { seq: l.seq, from: "pdt".into(), data });
            }
            Ok(v)
        })?
    }

    fn create(&self, new: &NewFile) -> ProviderResult<ProviderFile> {
        std::fs::create_dir_all(&new.folder).map_err(saving)?;
        let stem = file_stem(&new.title);
        let (path, bytes) = match new.kind {
            DocumentKind::Doc => {
                (free_path(&new.folder, &stem, "md"), new.markdown.clone().unwrap_or_default().into_bytes())
            }
            DocumentKind::Sheet => {
                let wb = Workbook::new(&new.title).map_err(internal)?;
                (free_path(&new.folder, &stem, "xlsx"), wb.to_xlsx().map_err(internal)?)
            }
        };
        write_atomic(&path, &bytes).map_err(saving)?;
        let reference = path.to_string_lossy().into_owned();
        let version = self.wrote(&reference, &bytes);
        let modified = modified_ms(&path);
        Ok(ProviderFile {
            reference,
            title: new.title.clone(),
            kind: new.kind,
            url: None,
            version: Some(version),
            modified,
            modified_by: None,
        })
    }

    /// Moves the file (and a doc's images folder) to the trash, or with `permanently` deletes them for good, under
    /// the doc's lock or the live sheet's, so an edit landing at the same moment either saves first or finds the file
    /// gone; it never writes it back (PDT-971). A trash that can't take them is `trash_unavailable` (PDT-1025).
    fn delete(&self, reference: &str, permanently: bool) -> ProviderResult<()> {
        let (path, kind) = path_of(reference)?;
        let trash = match permanently {
            true => None,
            false => Some(lock(&self.trash).clone().ok_or_else(|| internal("no trash to move deleted documents to"))?),
        };
        let mut paths = vec![path.clone()];
        let assets = assets_dir(&path);
        if plain_dir(&assets) {
            paths.push(assets);
        }
        let doc = self.doc_lock(reference);
        let _doc = lock(&doc);
        // A sheet's slot is taken even when it isn't loaded, so one loading now waits and then finds no file.
        let slot = match kind {
            DocumentKind::Doc => None,
            DocumentKind::Sheet => Some(lock(&self.live).entry(reference.to_string()).or_default().clone()),
        };
        let mut live = slot.as_deref().map(lock);
        if !plain_file(&path) {
            return Err(ProviderError::NotFound);
        }
        match trash {
            Some(trash) => trash(&paths).map_err(untrashable)?,
            None => {
                for p in &paths {
                    if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }.map_err(deleting)?;
                }
            }
        }
        if let Some(live) = live.as_deref_mut() {
            // Whoever waits on the slot finds it empty, and the file gone.
            *live = None;
        }
        lock(&self.live).remove(reference);
        lock(&self.known).remove(reference);
        Ok(())
    }

    /// The docs and sheets in `folders` and their subfolders whose names have every word of `q` (lowercase), newest
    /// first. Hidden folders (`.git`) and docs' image folders (`.assets`) are skipped, and the walk stops at
    /// [`SEARCH_DEPTH`] folders down and [`SEARCH_ENTRIES`] entries, so a folder holding a large tree stays quick; it
    /// says when either left something unlooked at (PDT-934).
    fn search(folders: &[PathBuf], q: &str, kind: Option<DocumentKind>) -> ProviderSearch {
        Self::search_within(folders, q, kind, SEARCH_DEPTH, SEARCH_ENTRIES)
    }

    fn search_within(
        folders: &[PathBuf],
        q: &str,
        kind: Option<DocumentKind>,
        max_depth: usize,
        mut entries_left: usize,
    ) -> ProviderSearch {
        let mut found: Vec<(SystemTime, ProviderFile)> = Vec::new();
        let mut seen = HashSet::new();
        let mut cut_short = false;
        let mut stack: Vec<(PathBuf, usize)> = folders.iter().rev().map(|f| (f.clone(), 0)).collect();
        'walk: while let Some((folder, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for e in entries.flatten() {
                if entries_left == 0 {
                    cut_short = true;
                    break 'walk;
                }
                entries_left -= 1;
                let p = e.path();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    let name = e.file_name();
                    let name = name.to_string_lossy();
                    if !name.starts_with('.') && !name.ends_with(".assets") {
                        if depth < max_depth {
                            stack.push((p, depth + 1));
                        } else {
                            cut_short = true;
                        }
                    }
                    continue;
                }
                let Some(k) = kind_of(&p) else { continue };
                let title = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if kind.is_some_and(|w| w != k)
                    || !q.split_whitespace().all(|w| title.to_lowercase().contains(w))
                    || !ft.is_file()
                {
                    continue;
                }
                let reference = p.to_string_lossy().into_owned();
                if !seen.insert(reference.clone()) {
                    continue;
                }
                let when = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                let modified = ms_of(when);
                found.push((
                    when,
                    ProviderFile { reference, title, kind: k, url: None, version: None, modified, modified_by: None },
                ));
            }
        }
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        ProviderSearch { files: found.into_iter().map(|(_, f)| f).collect(), cut_short }
    }
}

/// A file's last change, in ms since the epoch (none when the file system doesn't say).
fn modified_ms(path: &Path) -> Option<i64> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(ms_of)
}

fn ms_of(t: SystemTime) -> Option<i64> {
    t.duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok()).filter(|&ms| ms > 0)
}

impl LocalProvider {
    pub fn new(store: Store, data_dir: PathBuf, home: crate::routes::HomeDir) -> Self {
        let files = Files::default();
        *lock(&files.trash) = Some(folder_trash(data_dir.join("deleted documents")));
        Self { store, data_dir, home, files: Arc::new(files) }
    }

    /// Where deleted documents' files go from now on: pdtd sets [`os_trash`]; a test state keeps
    /// [`folder_trash`] in its data folder.
    pub fn set_trash(&self, trash: Trash) {
        *lock(&self.files.trash) = Some(trash);
    }

    /// Runs file work (reads, xlsx parsing and writing) on a blocking thread, not the runtime's.
    async fn blocking<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Files) -> ProviderResult<R> + Send + 'static,
    ) -> ProviderResult<R> {
        let files = self.files.clone();
        tokio::task::spawn_blocking(move || f(&files)).await.map_err(internal)?
    }

    /// A document's changes as they happen.
    pub fn subscribe(&self, reference: &str) -> broadcast::Receiver<DocEvent> {
        self.files.sender(reference).subscribe()
    }

    /// Tells a document's open views that its comments changed.
    pub fn comments_changed(&self, reference: &str) {
        self.files.send(reference, DocEvent::Comments);
    }

    /// A sheet's model as IronCalc's bytes, for a view to load, and the number of its last change.
    pub async fn sheet_bytes(&self, reference: &str) -> ProviderResult<(Vec<u8>, u64)> {
        let r = reference.to_string();
        self.blocking(move |f| f.sheet_bytes(&r)).await
    }

    /// A view's edits (IronCalc diffs) made on top of change `seq`: applied, saved, and passed on to the other views.
    /// When someone else's change came in between, they are applied all the same (the last write wins) and the view
    /// is told to load the sheet again.
    pub async fn view_diffs(
        &self,
        reference: &str,
        view: &str,
        seq: u64,
        diffs: Vec<u8>,
    ) -> ProviderResult<DiffsApplied> {
        let (r, view) = (reference.to_string(), view.to_string());
        self.blocking(move |f| f.view_diffs(&r, &view, seq, &diffs)).await
    }

    /// Notices a file changed outside PDT (an agent editing it in place, a sync tool): a doc's views are told, a live
    /// sheet is read again and its views reload. A file whose modified time and length haven't moved isn't read.
    pub async fn check_external(&self, reference: &str) {
        let r = reference.to_string();
        let _ = self
            .blocking(move |f| {
                f.check_external(&r);
                Ok(())
            })
            .await;
    }

    /// What a document is now, with a sheet's charts, kept before an agent's unasked change so the user can restore
    /// it (PDT-709), and the version of the file it was taken from (for [`LocalProvider::restore`]); none when the
    /// file is too large to keep.
    pub async fn backup(&self, document_id: &str, reference: &str) -> ProviderResult<Option<(DocumentBackup, String)>> {
        let r = reference.to_string();
        let Some((bytes, version)) = self.blocking(move |f| f.backup(&r)).await? else { return Ok(None) };
        let charts = self.store.document_charts(document_id).await.map_err(ProviderError::local)?;
        Ok(Some((DocumentBackup { bytes, charts }, version)))
    }

    /// Puts a document back as a backup had it: its file and a sheet's charts. With `over`, the file is written only
    /// while it is still that version (else a 409, [`super::access::RESTORE_CHANGED`], and nothing is written). The file's error
    /// means nothing was written; once the file is, the version written comes back, with the charts' error apart.
    pub async fn restore(
        &self,
        document_id: &str,
        reference: &str,
        backup: DocumentBackup,
        over: Option<String>,
    ) -> ProviderResult<Restored> {
        let (_, kind) = path_of(reference)?;
        let (r, bytes) = (reference.to_string(), backup.bytes);
        let version = self.blocking(move |f| f.restore(&r, &bytes, over.as_deref())).await?;
        let mut charts = Ok(());
        if kind == DocumentKind::Sheet {
            charts = self.store.set_document_charts(document_id, &backup.charts).await.map_err(ProviderError::local);
            self.files.send(reference, DocEvent::Charts);
        }
        Ok(Restored { version, charts })
    }

    /// A sheet's charts with the numbers they draw, read from the live model.
    pub async fn charts(&self, document_id: &str, reference: &str) -> ProviderResult<Vec<ChartView>> {
        let charts = self.store.document_charts(document_id).await.map_err(ProviderError::local)?;
        if charts.is_empty() {
            return Ok(vec![]);
        }
        let r = reference.to_string();
        self.blocking(move |f| f.chart_views(&r, charts)).await
    }

    /// A document as a file: a doc as `.md`; a sheet as `.xlsx`, or one of its sheets as `.csv`.
    pub async fn export(
        &self,
        reference: &str,
        title: &str,
        format: &str,
        sheet: Option<&str>,
    ) -> ProviderResult<Export> {
        let (r, title, format) = (reference.to_string(), title.to_string(), format.to_string());
        let sheet = sheet.map(str::to_string);
        self.blocking(move |f| f.export(&r, &title, &format, sheet.as_deref())).await
    }

    /// A file from the user's computer made into a local document in `folder`: `.md` (or `.markdown`, `.txt`) as a
    /// doc; `.xlsx` or `.csv` as a sheet. Its title, and what of it PDT can't keep (charts, images and pivot tables of
    /// a `.xlsx`).
    pub async fn import_file(
        &self,
        folder: PathBuf,
        name: String,
        bytes: Vec<u8>,
    ) -> ProviderResult<(ProviderFile, Vec<String>)> {
        self.blocking(move |f| f.import_file(&folder, &name, &bytes)).await
    }

    /// Saves an image for a doc beside it (`<doc>.assets/<name>`); the path to write in its Markdown.
    pub async fn save_image(&self, reference: &str, name: &str, bytes: Vec<u8>) -> ProviderResult<String> {
        let (r, name) = (reference.to_string(), name.to_string());
        self.blocking(move |f| f.save_image(&r, &name, &bytes)).await
    }

    /// One of a doc's images (a path under its `.assets` folder, as its Markdown names it), and its type.
    pub async fn asset(&self, reference: &str, rel: &str) -> ProviderResult<(Vec<u8>, &'static str)> {
        let (r, rel) = (reference.to_string(), rel.to_string());
        self.blocking(move |f| f.asset(&r, &rel)).await
    }

    /// The folders local documents can be in: the host's and each project's.
    async fn folders(&self) -> ProviderResult<Vec<PathBuf>> {
        let host = self.store.get_host_settings().await.map_err(ProviderError::local)?.documents_dir;
        let home = self.home.get();
        let mut out = vec![documents_folder(None, host.as_deref(), &self.data_dir, home.as_deref())];
        for p in self.store.list_projects().await.map_err(ProviderError::local)? {
            let own = self.store.project_document_settings(&p.id).await.map_err(ProviderError::local)?.folder;
            if own.is_some() {
                let f = documents_folder(own.as_deref(), None, &self.data_dir, home.as_deref());
                if !out.contains(&f) {
                    out.push(f);
                }
            }
        }
        Ok(out)
    }

    async fn document_id(&self, reference: &str) -> ProviderResult<String> {
        Ok(self
            .store
            .document_by_ref(ID, reference)
            .await
            .map_err(ProviderError::local)?
            .ok_or(ProviderError::NotFound)?
            .id)
    }

    async fn set_resolved(&self, reference: &str, comment: &str, resolved: bool) -> ProviderResult<()> {
        let id = self.document_id(reference).await?;
        if !self.store.resolve_document_comment(&id, comment, resolved).await.map_err(ProviderError::local)? {
            return Err(ProviderError::NotFound);
        }
        self.comments_changed(reference);
        Ok(())
    }

    async fn version_now(&self, reference: &str) -> Option<String> {
        let r = reference.to_string();
        self.blocking(move |f| Ok(f.version_now(&r))).await.ok().flatten()
    }
}

impl DocumentProvider for LocalProvider {
    fn id(&self) -> &'static str {
        ID
    }
    fn label(&self) -> &'static str {
        "Local"
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            docs: true,
            sheets: true,
            create: true,
            search: true,
            edit: true,
            rename: false,
            delete: true,
            comments: true,
            embed: false,
            charts: true,
            live: true,
        }
    }

    fn file<'a>(&'a self, reference: &'a str) -> BoxFut<'a, ProviderResult<ProviderFile>> {
        Box::pin(async move {
            let (path, kind) = path_of(reference)?;
            let title = match self.store.document_by_ref(ID, reference).await.map_err(ProviderError::local)? {
                Some(d) => d.title,
                None => {
                    // A file PDT doesn't know yet is only taken from a local documents folder.
                    let file = path.canonicalize().map_err(io_failed)?;
                    let inside =
                        self.folders().await?.iter().any(|f| f.canonicalize().is_ok_and(|f| file.starts_with(f)));
                    if !inside {
                        return Err(ProviderError::Invalid(
                            "PDT imports local files from the local documents folders only".into(),
                        ));
                    }
                    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
                }
            };
            Ok(ProviderFile {
                reference: reference.into(),
                title,
                kind,
                url: None,
                version: self.version_now(reference).await,
                modified: modified_ms(&path),
                modified_by: None,
            })
        })
    }

    fn read<'a>(&'a self, reference: &'a str) -> BoxFut<'a, ProviderResult<DocumentContent>> {
        Box::pin(async move {
            let r = reference.to_string();
            let mut content = self.blocking(move |f| f.read_now(&r)).await?;
            if let DocumentContent::Sheet { sheets, .. } = &mut content
                && let Some(d) = self.store.document_by_ref(ID, reference).await.map_err(ProviderError::local)?
            {
                for (sheet, chart) in self.store.document_charts(&d.id).await.map_err(ProviderError::local)? {
                    if let Some(s) = sheets.iter_mut().find(|s| s.name.eq_ignore_ascii_case(&sheet)) {
                        s.charts.push(chart);
                    }
                }
            }
            Ok(content)
        })
    }

    fn cells<'a>(
        &'a self,
        reference: &'a str,
        sheet: &'a str,
        range: &'a str,
        limit: usize,
    ) -> BoxFut<'a, ProviderResult<Option<super::RangeCells>>> {
        let (r, sheet, range) = (reference.to_string(), sheet.to_string(), range.to_string());
        Box::pin(async move {
            self.blocking(move |f| {
                f.with_live(&r, |l| l.wb.cells(&sheet, &range, limit).map_err(ProviderError::Invalid))?
            })
            .await
            .map(Some)
        })
    }

    fn search<'a>(&'a self, q: &'a str, kind: Option<DocumentKind>) -> BoxFut<'a, ProviderResult<ProviderSearch>> {
        Box::pin(async move {
            let q = q.to_lowercase();
            let folders = self.folders().await?;
            self.blocking(move |_| Ok(Files::search(&folders, &q, kind))).await
        })
    }

    fn create<'a>(&'a self, new: NewFile) -> BoxFut<'a, ProviderResult<ProviderFile>> {
        Box::pin(async move { self.blocking(move |f| f.create(&new)).await })
    }

    fn apply<'a>(&'a self, reference: &'a str, edits: Vec<DocumentEdit>) -> BoxFut<'a, ProviderResult<Option<String>>> {
        Box::pin(async move {
            let (_, kind) = path_of(reference)?;
            let r = reference.to_string();
            if kind == DocumentKind::Doc {
                return self.blocking(move |f| f.apply_text(&r, &edits)).await.map(Some);
            }
            let charting = edits.iter().any(|e| {
                matches!(
                    e,
                    DocumentEdit::AddChart { .. }
                        | DocumentEdit::UpdateChart { .. }
                        | DocumentEdit::DeleteChart { .. }
                        | DocumentEdit::RenameSheet { .. }
                        | DocumentEdit::DeleteSheet { .. }
                )
            });
            let doc = if charting { Some(self.document_id(reference).await?) } else { None };
            let mut chart_sheets = Vec::new();
            // Charts are PDT's: check the list against them before anything changes.
            if let Some(doc) = &doc {
                chart_sheets = self
                    .store
                    .document_charts(doc)
                    .await
                    .map_err(ProviderError::local)?
                    .into_iter()
                    .map(|(sheet, c)| (c.id, sheet))
                    .collect();
                let mut ids: Vec<String> = chart_sheets.iter().map(|(id, _)| id.clone()).collect();
                for e in &edits {
                    match e {
                        DocumentEdit::AddChart { id, .. } => {
                            let id = id.clone().filter(|i| !i.trim().is_empty());
                            let id = id.ok_or_else(|| ProviderError::Invalid("a new chart needs an id".into()))?;
                            if ids.contains(&id) {
                                return Err(ProviderError::Invalid(format!("there is a chart {id} already")));
                            }
                            ids.push(id);
                        }
                        DocumentEdit::UpdateChart { id, .. } | DocumentEdit::DeleteChart { id }
                            if !ids.contains(id) =>
                        {
                            return Err(ProviderError::Invalid(format!("there is no chart {id}")));
                        }
                        DocumentEdit::DeleteChart { id } => ids.retain(|i| i != id),
                        _ => {}
                    }
                }
            }
            let (v, edits) = self
                .blocking(move |f| {
                    let v = f.apply_cells(&r, &edits, &chart_sheets);
                    Ok((v, edits))
                })
                .await?;
            let v = v?;
            if let Some(doc) = doc {
                let mut charts = self.store.document_charts(&doc).await.map_err(ProviderError::local)?;
                let mut changed = false;
                for e in edits {
                    match e {
                        DocumentEdit::AddChart { sheet, id: Some(id), chart } => {
                            let c = Chart { id, spec: chart };
                            self.store.put_document_chart(&doc, &sheet, &c).await.map_err(ProviderError::local)?;
                            // Later edits in the list (a delete of its sheet) see it.
                            charts.push((sheet, c));
                            changed = true;
                        }
                        DocumentEdit::UpdateChart { id, chart } => {
                            let sheet =
                                charts.iter().find(|(_, c)| c.id == id).map(|(s, _)| s.clone()).unwrap_or_default();
                            self.store
                                .put_document_chart(&doc, &sheet, &Chart { id, spec: chart })
                                .await
                                .map_err(ProviderError::local)?;
                            changed = true;
                        }
                        DocumentEdit::DeleteChart { id } => {
                            self.store.delete_document_chart(&doc, &id).await.map_err(ProviderError::local)?;
                            changed = true;
                        }
                        DocumentEdit::RenameSheet { sheet, name } => {
                            let from =
                                charts.iter().find(|(s, _)| s.eq_ignore_ascii_case(&sheet)).map(|(s, _)| s.clone());
                            if let Some(from) = from {
                                self.store
                                    .rename_chart_sheet(&doc, &from, name.trim())
                                    .await
                                    .map_err(ProviderError::local)?;
                                charts = self.store.document_charts(&doc).await.map_err(ProviderError::local)?;
                                changed = true;
                            }
                        }
                        // A deleted sheet's charts go with it.
                        DocumentEdit::DeleteSheet { sheet } => {
                            for (_, c) in charts.iter().filter(|(s, _)| s.eq_ignore_ascii_case(&sheet)) {
                                self.store.delete_document_chart(&doc, &c.id).await.map_err(ProviderError::local)?;
                                changed = true;
                            }
                            charts.retain(|(s, _)| !s.eq_ignore_ascii_case(&sheet));
                        }
                        _ => {}
                    }
                }
                if changed {
                    self.files.send(reference, DocEvent::Charts);
                }
            }
            Ok(Some(v))
        })
    }

    fn delete<'a>(&'a self, reference: &'a str) -> BoxFut<'a, ProviderResult<()>> {
        let r = reference.to_string();
        Box::pin(async move { self.blocking(move |f| f.delete(&r, false)).await })
    }

    fn delete_permanently<'a>(&'a self, reference: &'a str) -> BoxFut<'a, ProviderResult<()>> {
        let r = reference.to_string();
        Box::pin(async move { self.blocking(move |f| f.delete(&r, true)).await })
    }

    fn comments<'a>(&'a self, reference: &'a str) -> BoxFut<'a, ProviderResult<Vec<DocumentComment>>> {
        Box::pin(async move {
            let id = self.document_id(reference).await?;
            self.store.document_comments(&id).await.map_err(ProviderError::local)
        })
    }

    fn comment<'a>(&'a self, reference: &'a str, new: CommentInput) -> BoxFut<'a, ProviderResult<DocumentComment>> {
        Box::pin(async move {
            let document_id = self.document_id(reference).await?;
            let anchor = new.anchor.map(|a| a.cleaned()).transpose().map_err(ProviderError::Invalid)?;
            let id = uuid::Uuid::now_v7().to_string();
            let c = NewDocumentComment {
                id: id.clone(),
                document_id: document_id.clone(),
                parent_id: None,
                anchor,
                author: new.author,
                actor: new.actor,
                body: new.body,
                created_at: crate::routes::now_ms(),
            };
            if !self.store.add_document_comment(&c).await.map_err(ProviderError::local)? {
                return Err(ProviderError::NotFound);
            }
            self.comments_changed(reference);
            let all = self.store.document_comments(&document_id).await.map_err(ProviderError::local)?;
            all.into_iter().find(|c| c.id == id).ok_or(ProviderError::NotFound)
        })
    }

    fn reply<'a>(
        &'a self,
        reference: &'a str,
        comment: &'a str,
        body: &'a str,
        by: (Actor, String),
    ) -> BoxFut<'a, ProviderResult<CommentReply>> {
        Box::pin(async move {
            let document_id = self.document_id(reference).await?;
            let now = crate::routes::now_ms();
            let c = NewDocumentComment {
                id: uuid::Uuid::now_v7().to_string(),
                document_id,
                parent_id: Some(comment.to_string()),
                anchor: None,
                author: by.1.clone(),
                actor: by.0,
                body: body.to_string(),
                created_at: now,
            };
            if !self.store.add_document_comment(&c).await.map_err(ProviderError::local)? {
                return Err(ProviderError::NotFound);
            }
            self.comments_changed(reference);
            Ok(CommentReply { id: c.id, author: by.1, body: c.body, created_at: Some(now), actor: Some(by.0) })
        })
    }

    fn resolve<'a>(&'a self, reference: &'a str, comment: &'a str) -> BoxFut<'a, ProviderResult<()>> {
        Box::pin(self.set_resolved(reference, comment, true))
    }

    fn reopen<'a>(&'a self, reference: &'a str, comment: &'a str) -> BoxFut<'a, ProviderResult<()>> {
        Box::pin(self.set_resolved(reference, comment, false))
    }

    fn version<'a>(&'a self, reference: &'a str) -> BoxFut<'a, ProviderResult<Option<String>>> {
        Box::pin(async move {
            path_of(reference)?;
            Ok(self.version_now(reference).await)
        })
    }
}

/// Whether a name is one file name and nothing else: no `..`, no separator, no root and no Windows drive prefix
/// (`D:secret.txt` would replace the folder it is joined to, PDT-542).
fn plain_file_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(n)), None) if n == name)
        && !name.contains(['\\', '/', ':'])
        && !name.contains("..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_asset_name_is_one_plain_file_name() {
        assert!(plain_file_name("shot.png"));
        assert!(plain_file_name("my shot-2.png"));
        for bad in [
            "",
            ".",
            "..",
            "../x.png",
            "a/b.png",
            "a\\b.png",
            "/x.png",
            "D:secret.txt",
            "C:\\x.png",
            "\\\\h\\s\\x.png",
            "x..png",
        ] {
            assert!(!plain_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn local_failures_are_pdts_own_never_the_providers() {
        use std::io::{Error, ErrorKind};
        let said = |e: ProviderError| match e {
            ProviderError::Local { status, code, .. } => (status, code),
            other => panic!("not a local failure: {other:?}"),
        };
        assert_eq!(said(saving(Error::from(ErrorKind::StorageFull))), (503, crate::error::codes::WRITE_FAILED));
        assert_eq!(
            said(saving(Error::from(ErrorKind::PermissionDenied))),
            (403, crate::error::codes::PERMISSION_DENIED)
        );
        assert_eq!(
            said(deleting(Error::from(ErrorKind::ReadOnlyFilesystem))),
            (503, crate::error::codes::WRITE_FAILED)
        );
        assert_eq!(said(io_failed(Error::from(ErrorKind::PermissionDenied))).0, 403);
        assert!(matches!(io_failed(Error::from(ErrorKind::NotFound)), ProviderError::NotFound));
        let ProviderError::Local { status, message, .. } = internal("raw /Users/me/x text") else { panic!() };
        assert_eq!(status, 500);
        assert!(!message.contains("/Users/me"), "{message}");
    }

    #[test]
    fn file_names_come_from_titles() {
        assert_eq!(file_stem("PDT-7 design: Faster boards"), "PDT-7 design- Faster boards");
        assert_eq!(file_stem("../../etc/passwd"), "etc-passwd");
        assert_eq!(file_stem("///"), "Untitled");
        assert_eq!(file_stem(&"x".repeat(200)).len(), 80);
    }

    #[test]
    fn new_files_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let a = free_path(dir.path(), "Plan", "md");
        std::fs::write(&a, "").unwrap();
        let b = free_path(dir.path(), "Plan", "md");
        assert_eq!(b.file_name().unwrap(), "Plan 2.md");
        assert_eq!(assets_dir(&a).file_name().unwrap(), "Plan.assets");
    }

    fn sheet_file(dir: &Path, name: &str) -> String {
        let p = dir.join(name);
        std::fs::write(&p, Workbook::new("S").unwrap().to_xlsx().unwrap()).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn a_sheet_in_use_holds_up_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (sheet_file(dir.path(), "A.xlsx"), sheet_file(dir.path(), "B.xlsx"));
        let files = Arc::new(Files::default());
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let t = {
            let (files, a) = (files.clone(), a.clone());
            std::thread::spawn(move || {
                files
                    .with_live(&a, |_| {
                        held_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    })
                    .unwrap()
            })
        };
        held_rx.recv().unwrap();
        // A is held (as while it loads or saves): B still opens, and A isn't let go from under it.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        {
            let (files, b) = (files.clone(), b.clone());
            std::thread::spawn(move || done_tx.send(files.with_live(&b, |l| l.seq).unwrap()).unwrap());
        }
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(10)), Ok(0));
        assert!(lock(&files.live).contains_key(&a));
        go_tx.send(()).unwrap();
        t.join().unwrap();
    }

    /// PDT-918: a restore writes only over the document its copy of it was taken from; an edit that lands in between
    /// (an agent's, another tab's) gets a 409 and stays.
    #[test]
    fn a_restore_never_overwrites_an_edit_made_since_its_copy() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::default();
        let doc = dir.path().join("Notes.md");
        std::fs::write(&doc, "Now.\n").unwrap();
        let doc = doc.to_string_lossy().into_owned();
        let (copy, over) = files.backup(&doc).unwrap().unwrap();
        assert_eq!(copy, b"Now.\n");
        std::fs::write(&doc, "Edited since.\n").unwrap();
        let e = files.restore(&doc, b"Old.\n", Some(&over)).unwrap_err();
        assert!(matches!(e, ProviderError::Local { status: 409, .. }), "{e:?}");
        assert_eq!(std::fs::read_to_string(&doc).unwrap(), "Edited since.\n", "nothing written");
        let (_, over) = files.backup(&doc).unwrap().unwrap();
        files.restore(&doc, b"Old.\n", Some(&over)).unwrap();
        assert_eq!(std::fs::read_to_string(&doc).unwrap(), "Old.\n");

        let sheet = sheet_file(dir.path(), "Costs.xlsx");
        let old = std::fs::read(&sheet).unwrap();
        let set = |v: &str| {
            files
                .with_live(&sheet, |l| {
                    l.wb.set_cells("Sheet1", "A1", &[vec![v.to_string()]]).unwrap();
                    files.save(&sheet, l).unwrap();
                })
                .unwrap()
        };
        set("1");
        let (_, over) = files.backup(&sheet).unwrap().unwrap();
        set("2");
        let a1 = || files.with_live(&sheet, |l| l.wb.values("Sheet1", "A1").unwrap()[0][0].clone()).unwrap();
        let e = files.restore(&sheet, &old, Some(&over)).unwrap_err();
        assert!(matches!(e, ProviderError::Local { status: 409, .. }), "{e:?}");
        assert_eq!(a1(), Value::Number(2.0), "the edit since stays");
        let (_, over) = files.backup(&sheet).unwrap().unwrap();
        files.restore(&sheet, &old, Some(&over)).unwrap();
        assert_eq!(a1(), Value::Empty);
    }

    /// PDT-971: a delete moves the file and its images to the trash, under the doc's (or live sheet's) lock, so an
    /// edit landing at the same moment waits and then finds it gone, never writing it back.
    #[test]
    fn a_delete_trashes_the_file_and_an_edit_meanwhile_never_writes_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("trash");
        let files = Arc::new(Files::default());
        let (in_trash_tx, in_trash_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let go_rx = Mutex::new(go_rx);
        let to_folder = folder_trash(trash.clone());
        *lock(&files.trash) = Some(Arc::new(move |paths: &[PathBuf]| {
            in_trash_tx.send(()).unwrap();
            go_rx.lock().unwrap().recv().unwrap();
            to_folder(paths)
        }));
        let doc = dir.path().join("Notes.md");
        std::fs::write(&doc, "Kept.\n").unwrap();
        std::fs::create_dir(dir.path().join("Notes.assets")).unwrap();
        std::fs::write(dir.path().join("Notes.assets").join("a.png"), "png").unwrap();
        let doc = doc.to_string_lossy().into_owned();
        let sheet = sheet_file(dir.path(), "Costs.xlsx");
        files.with_live(&sheet, |_| ()).unwrap();

        type Edit<'a> = Box<dyn Fn(&Files) -> ProviderResult<()> + Send + Sync + 'a>;
        let edits: [(&str, Edit); 2] = [
            (
                &doc,
                Box::new(|f: &Files| {
                    f.apply_text(&doc, &[DocumentEdit::AppendText { markdown: "More.".into() }]).map(drop)
                }),
            ),
            (&sheet, Box::new(|f: &Files| f.with_live(&sheet, |l| f.save(&sheet, l).map(drop))?)),
        ];
        for (reference, edit) in edits {
            let deleting = {
                let (files, r) = (files.clone(), reference.to_string());
                std::thread::spawn(move || files.delete(&r, false))
            };
            in_trash_rx.recv().unwrap();
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            std::thread::scope(|s| {
                s.spawn(|| done_tx.send(edit(&files)).unwrap());
                assert!(done_rx.recv_timeout(Duration::from_millis(200)).is_err(), "the edit waits for the delete");
                go_tx.send(()).unwrap();
                deleting.join().unwrap().unwrap();
                let e = done_rx.recv().unwrap().unwrap_err();
                assert!(matches!(e, ProviderError::NotFound), "{e:?}");
            });
            assert!(!Path::new(reference).exists(), "not written back");
        }
        assert_eq!(std::fs::read_to_string(trash.join("Notes.md")).unwrap(), "Kept.\n");
        assert!(trash.join("Notes.assets").join("a.png").is_file());
        assert!(trash.join("Costs.xlsx").is_file());
        assert!(!lock(&files.live).contains_key(&sheet));
    }

    /// PDT-994: a repository used as a documents folder can commit symlinks. An edit never writes through a
    /// `<doc>.tmp` link, a doc that became a link (or a link to an image folder or image) is neither read nor written,
    /// and the search doesn't list a linked doc.
    #[cfg(unix)]
    #[test]
    fn local_documents_never_follow_symlinks() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.md");
        std::fs::write(&secret, "secret\n").unwrap();
        let files = Files::default();

        let plan = dir.path().join("Plan.md");
        std::fs::write(&plan, "Plan.\n").unwrap();
        symlink(&secret, dir.path().join("Plan.md.tmp")).unwrap();
        let reference = plan.to_string_lossy().into_owned();
        files.apply_text(&reference, &[DocumentEdit::AppendText { markdown: "More.".into() }]).unwrap();
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "secret\n", "the link's target is untouched");
        assert!(plain_file(&plan), "the doc is still a file, not the link");
        assert!(std::fs::read_to_string(&plan).unwrap().contains("More."));
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp") && n != "Plan.md.tmp")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // A doc that a later commit turns into a link to a file elsewhere.
        let linked = dir.path().join("Linked.md");
        symlink(&secret, &linked).unwrap();
        let linked = linked.to_string_lossy().into_owned();
        assert!(matches!(files.read_now(&linked), Err(ProviderError::NotFound)));
        let e = files.apply_text(&linked, &[DocumentEdit::AppendText { markdown: "x".into() }]).unwrap_err();
        assert!(matches!(e, ProviderError::NotFound), "{e:?}");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "secret\n");
        let found = Files::search(&[dir.path().to_path_buf()], "linked", None);
        assert!(found.files.is_empty(), "{:?}", found.files);

        // An image folder, or an image, that is a link.
        symlink(outside.path(), dir.path().join("Plan.assets")).unwrap();
        assert!(matches!(files.asset(&reference, "Plan.assets/secret.md"), Err(ProviderError::NotFound)));
        assert!(files.save_image(&reference, "shot.png", b"png").is_err());
        assert!(!outside.path().join("shot.png").exists(), "nothing written through the folder link");
        std::fs::remove_file(dir.path().join("Plan.assets")).unwrap();
        std::fs::create_dir(dir.path().join("Plan.assets")).unwrap();
        symlink(&secret, dir.path().join("Plan.assets").join("a.png")).unwrap();
        assert!(matches!(files.asset(&reference, "Plan.assets/a.png"), Err(ProviderError::NotFound)));
    }

    /// PDT-1025: a trash that can't take the file (no desktop trash, a share without one) is `trash_unavailable`
    /// and leaves the file; deleting it permanently removes it and its images.
    #[test]
    fn a_trash_that_fails_is_trash_unavailable_and_a_permanent_delete_removes_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::default();
        *lock(&files.trash) = Some(Arc::new(|_: &[PathBuf]| Err(std::io::Error::other("no trash on this volume"))));
        let doc = dir.path().join("Notes.md");
        std::fs::write(&doc, "Kept.\n").unwrap();
        let assets = dir.path().join("Notes.assets");
        std::fs::create_dir(&assets).unwrap();
        std::fs::write(assets.join("a.png"), "png").unwrap();
        let reference = doc.to_string_lossy().into_owned();

        let e = files.delete(&reference, false).unwrap_err();
        assert!(matches!(e, ProviderError::Local { status: 409, code: codes::TRASH_UNAVAILABLE, .. }), "{e:?}");
        assert!(doc.is_file() && assets.join("a.png").is_file(), "the files stay");

        files.delete(&reference, true).unwrap();
        assert!(!doc.exists() && !assets.exists());
        assert!(matches!(files.delete(&reference, true), Err(ProviderError::NotFound)));
    }

    #[test]
    fn senders_and_locks_nobody_uses_are_let_go() {
        let files = Files::default();
        let rx = files.sender("/a.md").subscribe();
        drop(rx);
        let _b = files.sender("/b.md").subscribe();
        assert_eq!(lock(&files.events).keys().collect::<Vec<_>>(), vec!["/b.md"]);
        drop(files.doc_lock("/a.md"));
        let _held = files.doc_lock("/b.md");
        assert_eq!(lock(&files.doc_locks).keys().collect::<Vec<_>>(), vec!["/b.md"]);
    }

    #[test]
    fn search_looks_in_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("plans/2026")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("Roadmap.assets")).unwrap();
        for f in ["Roadmap.md", "plans/Plan A.md", "plans/2026/Plan B.md", ".git/Plan C.md", "Roadmap.assets/Plan D.md"]
        {
            std::fs::write(root.join(f), "").unwrap();
        }
        sheet_file(&root.join("plans"), "Plan sheet.xlsx");
        let titles = |q: &str, kind| {
            let mut t: Vec<_> =
                Files::search(&[root.to_path_buf()], q, kind).files.into_iter().map(|f| f.title).collect();
            t.sort();
            t
        };
        assert_eq!(titles("plan", None), ["Plan A", "Plan B", "Plan sheet"], "hidden and image folders skipped");
        assert_eq!(titles("plan", Some(DocumentKind::Sheet)), ["Plan sheet"]);
        assert_eq!(titles("", None).len(), 4);
        // A folder inside another one searched lists its files once.
        let both = Files::search(&[root.to_path_buf(), root.join("plans")], "plan b", None);
        assert_eq!(both.files.len(), 1);
        assert!(!both.cut_short, "went through everything");
    }

    #[test]
    fn search_says_when_it_stopped_short() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join(".git/deep")).unwrap();
        for f in ["One.md", "Two.md", "a/Three.md", "a/b/Four.md"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        let search = |depth, entries| Files::search_within(&[root.to_path_buf()], "", None, depth, entries);
        // Root: One, Two, a, .git; a: Three, b; b: Four.
        let all = search(2, 7);
        assert_eq!((all.files.len(), all.cut_short), (4, false), "exactly enough entries");
        let count = search(2, 6);
        assert_eq!((count.files.len(), count.cut_short), (3, true), "out of entries before the last");
        let shallow = search(1, 100);
        assert_eq!((shallow.files.len(), shallow.cut_short), (3, true), "a folder too deep to open");
        // A hidden folder at the limit isn't one it would have opened.
        std::fs::remove_dir_all(root.join("a/b")).unwrap();
        let hidden = search(0, 100);
        assert_eq!((hidden.files.len(), hidden.cut_short), (2, true), "`a` is past the limit");
        std::fs::remove_dir_all(root.join("a")).unwrap();
        assert!(!search(0, 100).cut_short, "only .git is past it, and it's skipped anyway");
    }

    #[test]
    fn an_unmoved_file_is_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Plan.md");
        let reference = path.to_string_lossy().into_owned();
        let old = SystemTime::now() - Duration::from_secs(60);
        let write = |text: &str| {
            std::fs::write(&path, text).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        };
        write("one");
        let files = Files::default();
        let mut rx = files.sender(&reference).subscribe();
        let DocumentContent::Doc { version, .. } = files.read_now(&reference).unwrap() else { panic!() };
        // Same length and modified time: taken as unchanged, without reading it.
        write("two");
        files.check_external(&reference);
        assert!(rx.try_recv().is_err());
        assert_eq!(files.version_now(&reference), version);
        // Its length moved: read, and the views hear of it.
        write("three");
        files.check_external(&reference);
        assert!(matches!(rx.try_recv(), Ok(DocEvent::Changed { .. })));
        assert_eq!(files.version_now(&reference), Some(version_of(b"three")));
        // Modified just now: read whatever its stamp says.
        std::fs::write(&path, "four!").unwrap();
        files.check_external(&reference);
        assert!(matches!(rx.try_recv(), Ok(DocEvent::Changed { .. })));
    }
}
