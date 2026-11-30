//! Add project by URL (PDT-712): the clone runs as a job of its own, so a page that reloads or closes doesn't strand
//! it. The request waits for it and answers with the project; the clones under way are listed with git's progress,
//! and one can be cancelled (git is killed, its folder removed). A finished clone stays listed for [`KEEP`] with how
//! it ended (PDT-780), so a page reloaded meanwhile hears of a failure; DELETE dismisses it sooner.
//!
//! What would refuse the project once cloned (a key in use, a repository that is a remote project here) is checked
//! before git starts, and again when the project is added (a race), so a long download isn't thrown away over it.
//!
//! Git writes into a hidden staging folder beside the destination (`.pdt-cloning-<repo>`), renamed into place once
//! the clone is complete, and each clone under way is recorded in the data folder's `clones/` (PDT-779). A pdtd
//! that stops cancels its clones; one that was killed leaves the records, and the next start removes their staging
//! folders. So a restart mid-clone never leaves a half-made repository where the retry goes.

use crate::error::{ApiError, codes};
use crate::projects::{add, ensure_parent, projects_dir};
use crate::routes::{AppState, now_ms};
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use pdt_core::project::{CloneError, CloneJob, CloneProject, CloneResult, Project};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// How long a finished clone stays listed with its result.
const KEEP: Duration = Duration::from_secs(10 * 60);

struct Running {
    job: Mutex<CloneJob>,
    cancel: AtomicBool,
    /// Set once git is done: a Cancel then comes too late.
    cloned: AtomicBool,
    /// When it finished (its `result` is set), for [`KEEP`].
    ended: OnceLock<Instant>,
}

impl Running {
    fn job(&self) -> MutexGuard<'_, CloneJob> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn finished(&self) -> bool {
        self.ended.get().is_some()
    }
}

/// The clones under way in this pdtd, by id.
#[derive(Default)]
pub(crate) struct CloneJobs(Mutex<HashMap<String, Arc<Running>>>);

impl CloneJobs {
    /// The jobs, without the finished ones older than [`KEEP`].
    fn map(&self) -> MutexGuard<'_, HashMap<String, Arc<Running>>> {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, r| r.ended.get().is_none_or(|t| t.elapsed() < KEEP));
        map
    }

    /// Registers `job`, unless its id is taken, another clone already goes into its folder or the folder exists. The
    /// clone under way is checked first: "add it by path" would be the wrong advice for a folder it is about to make.
    fn start(&self, job: CloneJob) -> Result<Arc<Running>, ApiError> {
        let mut map = self.map();
        if map.contains_key(&job.id) {
            return Err(ApiError::conflict(codes::CONFLICT, "a clone with this id already exists"));
        }
        if map.values().any(|r| !r.finished() && r.job().dest == job.dest) {
            return Err(ApiError::conflict(codes::PATH_EXISTS, format!("{} is already being cloned", job.dest)));
        }
        if std::path::Path::new(&job.dest).exists() {
            return Err(ApiError::conflict(
                codes::PATH_EXISTS,
                format!("{} already exists; add it by path instead", job.dest),
            ));
        }
        let running = Arc::new(Running {
            job: Mutex::new(job.clone()),
            cancel: AtomicBool::new(false),
            cloned: AtomicBool::new(false),
            ended: OnceLock::new(),
        });
        map.insert(job.id, running.clone());
        Ok(running)
    }

    fn list(&self) -> Vec<CloneJob> {
        let mut list: Vec<CloneJob> = self.map().values().map(|r| r.job().clone()).collect();
        list.sort_by(|a, b| a.started_at.cmp(&b.started_at).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// Whether a clone is still running (not yet finished, whether or not it is cancelled).
    fn any_running(&self) -> bool {
        self.map().values().any(|r| !r.finished())
    }
}

/// Takes a clone's record out of the data folder when it is over, however it ended, and the job off the list unless
/// it finished with a result to keep (a cancelled one, or one whose task panicked, has none).
struct Done(Arc<CloneJobs>, String, Option<PathBuf>);

impl Drop for Done {
    fn drop(&mut self) {
        if let Some(record) = &self.2 {
            let _ = std::fs::remove_file(record);
        }
        let mut map = self.0.map();
        if map.get(&self.1).is_some_and(|r| !r.finished()) {
            map.remove(&self.1);
        }
    }
}

/// Keeps how `running` ended on the list; a cancel keeps nothing (the user asked for it).
fn finish(running: &Running, out: &Result<(StatusCode, Json<Project>), ApiError>) {
    let (project_id, error) = match out {
        Ok((_, Json(p))) => (Some(p.id.clone()), None),
        Err(e) if e.code() == codes::CLONE_CANCELLED => return,
        Err(e) => (None, Some(CloneError { code: e.code().into(), message: e.message().into() })),
    };
    running.job().result = Some(CloneResult { ok: error.is_none(), project_id, error, finished_at: now_ms() });
    let _ = running.ended.set(Instant::now());
}

/// The start of a staging folder's name: what marks a folder as a PDT clone that isn't finished.
fn staging_prefix() -> String {
    format!(".{}-cloning-", pdt_core::brand::SLUG)
}

/// Where git writes a clone into `dest` until it is complete.
fn staging_for(dest: &std::path::Path) -> PathBuf {
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dest.with_file_name(format!("{}{name}", staging_prefix()))
}

/// Whether `path` is (or is inside) the staging folder of a clone that never finished.
pub(crate) fn is_unfinished_clone(path: &std::path::Path) -> bool {
    let prefix = staging_prefix();
    path.ancestors().any(|a| a.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)))
}

/// The data folder's records of the clones under way, one file per clone holding its staging folder's path.
fn records_dir(st: &AppState) -> PathBuf {
    st.data_dir.join("clones")
}

/// Records a clone's staging folder, so a pdtd that is killed before it ends has the next start remove it.
fn record(st: &AppState, id: &str, staging: &std::path::Path) -> Option<PathBuf> {
    let dir = records_dir(st);
    let file = dir.join(id);
    match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, staging.to_string_lossy().as_bytes())) {
        Ok(()) => Some(file),
        Err(e) => {
            tracing::warn!(error = %e, file = %file.display(), "could not record a clone under way");
            None
        }
    }
}

/// At startup: removes the staging folders of the clones the previous pdtd left unfinished (it was killed, or its
/// machine stopped), and their records. Only folders named as staging folders are ever removed.
pub async fn remove_unfinished_clones(st: &AppState) {
    let dir = records_dir(st);
    let removed = tokio::task::spawn_blocking(move || {
        let Ok(entries) = std::fs::read_dir(&dir) else { return 0 };
        let mut removed = 0;
        for entry in entries.flatten() {
            let file = entry.path();
            if let Ok(staging) = std::fs::read_to_string(&file) {
                let staging = PathBuf::from(staging.trim());
                let ours = staging.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&staging_prefix()));
                if ours && staging.exists() {
                    match std::fs::remove_dir_all(&staging) {
                        Ok(()) => removed += 1,
                        Err(e) => {
                            tracing::warn!(error = %e, folder = %staging.display(), "could not remove an unfinished clone");
                            continue;
                        }
                    }
                }
            }
            let _ = std::fs::remove_file(&file);
        }
        removed
    })
    .await
    .unwrap_or(0);
    if removed > 0 {
        tracing::info!(clones = removed, "removed clones the previous run left unfinished");
    }
}

/// pdtd is stopping: cancels every clone under way (git is killed, its staging folder removed, the request that
/// started it answers `clone_cancelled`) and waits a few seconds for them to end.
pub async fn shutdown_clones(st: &AppState) {
    let running: Vec<Arc<Running>> = st.clone_jobs.map().values().filter(|r| !r.finished()).cloned().collect();
    if running.is_empty() {
        return;
    }
    for r in &running {
        r.cancel.store(true, Ordering::SeqCst);
    }
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
    while st.clone_jobs.any_running() && tokio::time::Instant::now() < until {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tracing::info!(clones = running.len(), "cancelled the clones under way");
}

pub(crate) async fn clone(
    State(st): State<AppState>,
    payload: Result<Json<CloneProject>, JsonRejection>,
) -> Result<(StatusCode, Json<Project>), ApiError> {
    let Json(input) = payload?;
    let url = input.url.trim().to_string();
    let bad = |m: &str| ApiError::invalid(m.to_string());
    if url.is_empty() || url.starts_with('-') {
        return Err(bad("enter the repository's URL"));
    }
    let repo = pdt_core::git_url::repo_name(&url).ok_or_else(|| bad("the URL does not name a repository"))?;
    let key = input.key.as_deref().filter(|k| !k.trim().is_empty()).map(pdt_core::project::valid_key).transpose()?;
    let id = match input.id.as_deref().map(str::trim) {
        Some(id) if !pdt_core::project::valid_clone_id(id) => return Err(bad("the clone id is not valid")),
        Some(id) => id.to_string(),
        None => uuid::Uuid::now_v7().to_string(),
    };
    // What `add` would refuse once git is done, checked before the download (`add` checks again).
    crate::projects::refuse_taken_key(&st, key.as_deref()).await?;
    crate::remote_projects::refuse_if_remote_url(&st, &url).await?;
    let name = input.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&repo).to_string();
    let parent = match input.parent_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => pdt_core::project::resolve_folder(d, st.home_dir.get().as_deref())
            .map_err(|e| ApiError::bad_request(codes::INVALID_FOLDER, e.to_string()))?,
        None => {
            let setting = st.store.get_host_settings().await?.projects_dir;
            projects_dir(&st, setting.as_deref()).ok_or_else(|| bad("set a Projects folder in Host settings"))?
        }
    };
    let check = parent.clone();
    tokio::task::spawn_blocking(move || ensure_parent(&check)).await.map_err(ApiError::internal)??;
    let dest = parent.join(&repo);
    let running = st.clone_jobs.start(CloneJob {
        id,
        url: url.clone(),
        dest: dest.to_string_lossy().into_owned(),
        name: name.clone(),
        progress: String::new(),
        started_at: now_ms(),
        result: None,
    })?;
    // A task of its own: dropping this request (a reload) leaves it to finish and add the project.
    tokio::spawn(run(st, running, url, dest, name, key)).await.map_err(ApiError::internal)?
}

async fn run(
    st: AppState,
    running: Arc<Running>,
    url: String,
    dest: PathBuf,
    name: String,
    key: Option<String>,
) -> Result<(StatusCode, Json<Project>), ApiError> {
    let id = running.job().id.clone();
    let staging = staging_for(&dest);
    let _done = Done(st.clone_jobs.clone(), id.clone(), record(&st, &id, &staging));
    let out = clone_and_add(&st, running.clone(), url, dest, staging, name, key).await;
    finish(&running, &out);
    out
}

async fn clone_and_add(
    st: &AppState,
    running: Arc<Running>,
    url: String,
    dest: PathBuf,
    staging: PathBuf,
    name: String,
    key: Option<String>,
) -> Result<(StatusCode, Json<Project>), ApiError> {
    let target = dest.clone();
    let job = running.clone();
    let source = url.clone();
    let cloned = tokio::task::spawn_blocking(move || {
        let mut progress = |line: &str| line.clone_into(&mut running.job().progress);
        let watch = pdt_git::CloneWatch {
            stall: pdt_git::CLONE_STALL_TIMEOUT,
            cancel: &running.cancel,
            progress: &mut progress,
        };
        pdt_git::clone_watched(&source, &target, &staging, watch)
    })
    .await
    .map_err(ApiError::internal)?;
    cloned.map_err(|e| match e {
        pdt_git::GitError::Command(m) => {
            tracing::warn!(error = %m, "git clone failed");
            ApiError::upstream(codes::CLONE_FAILED, format!("git clone failed: {}", crate::error::short_text(&m)))
        }
        other => other.into(),
    })?;
    // A Cancel that got in as git finished still wins (see `cancel`): either it sees `cloned` and is refused, or
    // this sees its flag.
    job.cloned.store(true, Ordering::SeqCst);
    if job.cancel.load(Ordering::SeqCst) {
        remove_clone(dest).await;
        return Err(pdt_git::GitError::Cancelled.into());
    }
    match add(st, dest.clone(), name, None, key).await {
        Ok(p) => Ok((StatusCode::CREATED, Json(p))),
        Err(e) => {
            // The clone is ours and unused: don't leave it behind.
            remove_clone(dest).await;
            // Its folder is gone, so the message names the repository instead.
            if e.code() == codes::NO_COMMITS {
                return Err(ApiError::bad_request(
                    codes::NO_COMMITS,
                    format!("{url} has no commits yet: push a first commit, then clone it again"),
                ));
            }
            Err(e)
        }
    }
}

/// Deletes an unused fresh clone, a whole repository, on the blocking pool.
async fn remove_clone(dest: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dest)).await;
}

pub(crate) async fn list(State(st): State<AppState>) -> Json<Vec<CloneJob>> {
    Json(st.clone_jobs.list())
}

/// Stops a clone: git is killed and its folder removed; the request that started it answers `clone_cancelled`. Once
/// git is done and the project is being added, it is too late (409 `clone_finished`). A finished clone is dismissed:
/// taken off the list.
pub(crate) async fn cancel(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let running = {
        let mut map = st.clone_jobs.map();
        let running = map.get(&id).cloned().ok_or_else(|| ApiError::not_found("clone"))?;
        if running.finished() {
            map.remove(&id);
            return Ok(StatusCode::NO_CONTENT);
        }
        running
    };
    if running.cloned.load(Ordering::SeqCst) {
        return Err(ApiError::conflict(codes::CLONE_FINISHED, "the clone has finished; the project is being added"));
    }
    running.cancel.store(true, Ordering::SeqCst);
    Ok(StatusCode::NO_CONTENT)
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/projects/clone", post(clone))
        .route("/projects/clones", get(list))
        .route("/projects/clones/{id}", delete(cancel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, dest: &str) -> CloneJob {
        CloneJob {
            id: id.into(),
            url: "u".into(),
            dest: dest.into(),
            name: "n".into(),
            progress: String::new(),
            started_at: 0,
            result: None,
        }
    }

    #[test]
    fn one_clone_per_folder_and_off_the_list_when_done() {
        let jobs = Arc::new(CloneJobs::default());
        let tmp = tempfile::tempdir().unwrap();
        let (r, s) = (tmp.path().join("r"), tmp.path().join("s"));
        let (r, s) = (r.to_str().unwrap(), s.to_str().unwrap());
        jobs.start(job("a", r)).unwrap();
        // git has made the folder: a second clone hears it's under way, not "add it by path".
        std::fs::create_dir(r).unwrap();
        let busy = jobs.start(job("b", r)).err().unwrap();
        assert_eq!(busy.code(), codes::PATH_EXISTS);
        assert!(busy.message().contains("already being cloned"), "{}", busy.message());
        jobs.start(job("c", s)).unwrap();
        assert_eq!(jobs.list().iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        drop(Done(jobs.clone(), "a".into(), None));
        assert_eq!(jobs.list().len(), 1);
        let there = jobs.start(job("b", r)).err().unwrap();
        assert!(there.message().contains("add it by path"), "{}", there.message());
        std::fs::remove_dir(r).unwrap();
        jobs.start(job("b", r)).unwrap();
    }

    #[test]
    fn a_finished_clone_stays_listed_with_its_result_and_frees_its_folder() {
        let jobs = Arc::new(CloneJobs::default());
        let dest = std::env::temp_dir().join("pdt-780-never-made").to_string_lossy().into_owned();
        let failed = jobs.start(job("a", &dest)).unwrap();
        finish(&failed, &Err(ApiError::conflict(codes::KEY_TAKEN, "another project already uses this key")));
        drop(Done(jobs.clone(), "a".into(), None));
        let list = jobs.list();
        let error = list[0].result.as_ref().and_then(|r| r.error.as_ref()).unwrap();
        assert_eq!((list[0].result.as_ref().unwrap().ok, error.code.as_str()), (false, codes::KEY_TAKEN));
        assert_eq!(jobs.start(job("a", "elsewhere")).err().map(|e| e.code()), Some(codes::CONFLICT), "id taken");
        // Its folder is free for the retry, and the kept result is no clone under way.
        let retry = jobs.start(job("b", &dest)).unwrap();
        assert!(jobs.any_running());
        finish(&retry, &Err(pdt_git::GitError::Cancelled.into()));
        drop(Done(jobs.clone(), "b".into(), None));
        assert_eq!(jobs.list().iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["a"], "a cancel keeps nothing");
        assert!(!jobs.any_running());
    }

    #[test]
    fn staging_folders_sit_beside_the_clone_and_are_told_apart() {
        let dest = std::env::temp_dir().join("work").join("hang");
        let staging = staging_for(&dest);
        assert_eq!(staging.parent(), dest.parent());
        assert_eq!(staging.file_name().unwrap(), ".pdt-cloning-hang");
        assert!(is_unfinished_clone(&staging));
        assert!(is_unfinished_clone(&staging.join("src")));
        assert!(!is_unfinished_clone(&dest));
    }
}
