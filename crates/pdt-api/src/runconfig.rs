use crate::error::{ApiError, codes};
use crate::extract::ApiQuery;
use crate::routes::AppState;
use axum::Json;
use axum::extract::{Path, State};
use pdt_core::brand::PROJECT_CONFIG_FILE;
use pdt_core::project::Project;
use pdt_core::runconfig::{RunConfig, RunConfigError, Source, merge, parse};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};
use ts_rs::TS;

impl From<RunConfigError> for ApiError {
    fn from(e: RunConfigError) -> Self {
        ApiError::bad_request(codes::INVALID_RUN_CONFIG, e.to_string())
    }
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunConfigView {
    pub file_path: String,
    /// The file's text, or null when the checkout has none.
    pub file: Option<String>,
    pub overrides: Option<String>,
    /// Null when the file or the overrides are invalid (see `error`).
    pub effective: Option<RunConfig>,
    pub error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Where {
    worktree_id: Option<String>,
}

/// The folder a run in this place uses, and its branch: the worktree, or the project's main checkout.
pub(crate) async fn checkout_dir(
    st: &AppState,
    project: &Project,
    worktree_id: Option<&str>,
) -> Result<(PathBuf, String), ApiError> {
    match worktree_id {
        Some(wid) => {
            let wt = st
                .store
                .get_worktree(wid)
                .await?
                .filter(|w| w.project_id == project.id)
                .ok_or_else(|| ApiError::invalid("worktree does not belong to this project"))?;
            Ok((PathBuf::from(wt.path), wt.branch))
        }
        None => {
            let repo = PathBuf::from(&project.repo_path);
            let r = repo.clone();
            let info =
                tokio::task::spawn_blocking(move || pdt_git::resolve_repo(&r)).await.map_err(ApiError::internal)??;
            Ok((repo, info.current_branch.unwrap_or_else(|| project.base_branch.clone())))
        }
    }
}

/// Parsed effective configurations by checkout folder, so the 2 s polls (`GET /api/tickets` asks for the areas of
/// every project with active attempts) neither read nor parse a file that hasn't changed (PDT-137). An entry is
/// reused while the file's modification time and size and the project's overrides are the same.
#[derive(Debug, Default)]
pub(crate) struct ConfigCache {
    by_checkout: std::sync::Mutex<HashMap<PathBuf, Cached>>,
    /// Files read for a configuration (tests check that an unchanged one is not read again).
    reads: AtomicU64,
}

#[derive(Debug)]
struct Cached {
    stamp: Stamp,
    overrides: Option<String>,
    result: Result<RunConfig, RunConfigError>,
}

/// The file's modification time and size; None when there is no file.
type Stamp = Option<(SystemTime, u64)>;

/// A file modified this recently is not cached: a second edit within the file system's timestamp granularity could
/// keep the time and size the same.
const RACY: Duration = Duration::from_secs(2);

impl ConfigCache {
    pub(crate) fn reads(&self) -> u64 {
        self.reads.load(Ordering::Relaxed)
    }
}

/// The checkout's file's [`Stamp`], or an error when it can't be looked at (reading it would fail too).
async fn stamp(checkout: &FsPath) -> Result<Stamp, ApiError> {
    let path = checkout.join(PROJECT_CONFIG_FILE);
    let meta = tokio::task::spawn_blocking(move || std::fs::metadata(path)).await.map_err(ApiError::internal)?;
    match meta {
        Ok(m) => Ok(Some((m.modified()?, m.len()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ApiError::from(e)),
    }
}

/// The checkout's run configuration file, read on the blocking pool.
pub(crate) async fn read_file(checkout: &FsPath) -> Result<Option<String>, ApiError> {
    let path = checkout.join(PROJECT_CONFIG_FILE);
    let read = tokio::task::spawn_blocking(move || std::fs::read_to_string(path)).await.map_err(ApiError::internal)?;
    match read {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ApiError::from(e)),
    }
}

fn effective(file: Option<&str>, overrides: Option<&str>) -> Result<RunConfig, RunConfigError> {
    let f = file.map(|t| parse(t, Source::File)).transpose()?;
    let o = overrides.map(|t| parse(t, Source::Overrides)).transpose()?;
    merge(f, o)
}

/// What the overrides alone configure (entries the file has no part in); None when they are invalid alone.
pub(crate) fn overrides_only(text: &str) -> Option<RunConfig> {
    effective(None, Some(text)).ok()
}

/// The effective configuration for a run in `checkout`, from [`ConfigCache`] while the file and the overrides are
/// unchanged.
pub(crate) async fn load_effective(st: &AppState, project_id: &str, checkout: &FsPath) -> Result<RunConfig, ApiError> {
    // Stamped before reading: a file changed in between is stored under the old stamp and read again next time.
    let stamp = stamp(checkout).await?;
    let overrides = st.store.get_project_settings(project_id).await?.run_overrides;
    let cache = &st.runs.run_configs;
    if let Ok(m) = cache.by_checkout.lock()
        && let Some(c) = m.get(checkout)
        && c.stamp == stamp
        && c.overrides == overrides
    {
        return Ok(c.result.clone()?);
    }
    cache.reads.fetch_add(1, Ordering::Relaxed);
    let file = read_file(checkout).await?;
    let result = effective(file.as_deref(), overrides.as_deref());
    let settled = stamp.is_none_or(|(at, _)| SystemTime::now().duration_since(at).is_ok_and(|age| age >= RACY));
    if let Ok(mut m) = cache.by_checkout.lock() {
        if settled {
            m.insert(checkout.to_path_buf(), Cached { stamp, overrides, result: result.clone() });
        } else {
            m.remove(checkout);
        }
    }
    Ok(result?)
}

/// The effective configuration for a checkout whose file text is `file` (e.g. read from a branch with git).
pub(crate) async fn effective_for_file(
    st: &AppState,
    project_id: &str,
    file: Option<&str>,
) -> Result<RunConfig, ApiError> {
    let overrides = st.store.get_project_settings(project_id).await?.run_overrides;
    Ok(effective(file, overrides.as_deref())?)
}

/// The run configuration file of a worktree on a remote instance, read there, with that instance's system (PDT-634);
/// None for a place on this instance.
pub(crate) async fn remote_file(
    st: &AppState,
    worktree_id: Option<&str>,
) -> Result<Option<crate::exec::RemoteConfig>, ApiError> {
    let Some(wt) = (match worktree_id {
        Some(id) => st.store.get_worktree(id).await?,
        None => None,
    }) else {
        return Ok(None);
    };
    match crate::exec::worktree_instance(st, &wt).await? {
        Some(i) => Ok(Some(crate::exec::remote_run_config(st, &i, Some(&wt.branch)).await?)),
        None => Ok(None),
    }
}

/// Checks override text before it is stored. Unlike the repository's file, which may be written for a newer PDT, the
/// overrides are written for this one, so a section it does not know is a mistake.
pub(crate) fn validate_overrides(text: &str) -> Result<(), ApiError> {
    let o = parse(text, Source::Overrides)?;
    if let Some(s) = o.ignored.first() {
        return Err(ApiError::bad_request(
            codes::INVALID_RUN_CONFIG,
            format!("{} is not valid: unknown section `{s}` (expected run, test or area)", Source::Overrides),
        ));
    }
    // Branch names on this host are the project's Branch names setting; only the repository's file names them too.
    if o.branch.is_some() {
        return Err(ApiError::bad_request(
            codes::INVALID_RUN_CONFIG,
            format!("{} is not valid: [branch] goes in the project's Branch names setting", Source::Overrides),
        ));
    }
    Ok(())
}

pub(crate) async fn get_config(
    State(st): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(w): ApiQuery<Where>,
) -> Result<Json<RunConfigView>, ApiError> {
    let project = st.project(&id).await?;
    let (dir, _) = checkout_dir(&st, &project, w.worktree_id.as_deref()).await?;
    let (file, os) = match remote_file(&st, w.worktree_id.as_deref()).await? {
        Some(r) => (r.file, r.os),
        None => (read_file(&dir).await?, std::env::consts::OS.to_string()),
    };
    let overrides = st.store.get_project_settings(&id).await?.run_overrides;
    // Only the runs and tests that run there are offered.
    let (effective, error) = match effective(file.as_deref(), overrides.as_deref()) {
        Ok(mut c) => {
            c.runs.retain(|d| d.runs_on(&os));
            c.tests.retain(|d| d.runs_on(&os));
            (Some(c), None)
        }
        Err(e) => (None, Some(e.to_string())),
    };
    Ok(Json(RunConfigView {
        file_path: dir.join(PROJECT_CONFIG_FILE).to_string_lossy().into_owned(),
        file,
        overrides,
        effective,
        error,
    }))
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::get;
    axum::Router::new().route("/projects/{id}/run-config", get(get_config))
}
