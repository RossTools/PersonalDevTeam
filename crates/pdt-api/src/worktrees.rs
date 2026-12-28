use crate::error::{ApiError, OrNotFound, codes};
use crate::extract::ApiPath;
use crate::extract::ApiQuery;
use crate::routes::{AppState, now_ms};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use pdt_core::project::Project;
use pdt_core::worktree::{NewWorktree, WORKTREES_DIR, Worktree, worktree_path};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// A remote instance's worktree is never missing here: its folder is on that instance.
fn mark_missing(mut w: Worktree) -> Worktree {
    w.missing = w.instance.is_none() && !FsPath::new(&w.path).is_dir();
    w
}

pub(crate) async fn list(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Vec<Worktree>>, ApiError> {
    st.project(&id).await?;
    let worktrees = st.store.list_worktrees(&id).await?;
    // A folder on a hung network mount or a sleeping disk must not stall a runtime worker: the sidebar polls this.
    Ok(Json(crate::routes::blocking(move || worktrees.into_iter().map(mark_missing).collect()).await?))
}

/// The HEAD of `path` when git already has it as a worktree of `repo` checked out on `branch` (one made outside
/// PDT, e.g. with `git worktree add`), so PDT can register it instead of failing. Blocking.
pub(crate) fn adoptable(repo: &FsPath, path: &FsPath, branch: &str) -> Option<String> {
    let want = std::fs::canonicalize(path).ok()?;
    pdt_git::list_worktrees(repo)
        .ok()?
        .into_iter()
        .find(|w| w.branch.as_deref() == Some(branch) && std::fs::canonicalize(&w.path).ok().as_ref() == Some(&want))
        .map(|w| w.head)
}

pub(crate) async fn create(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<NewWorktree>, JsonRejection>,
) -> Result<(StatusCode, Json<Worktree>), ApiError> {
    let Json(input) = payload?;
    let valid = input.validate()?;
    let project = st.project(&id).await?;
    crate::projects::needs_repo(&project, "worktrees")?;
    let base = valid.base.unwrap_or_else(|| project.base_branch.clone());
    let wt = make_worktree(&st, &project, &valid.branch, &base, false).await?;
    Ok((StatusCode::CREATED, Json(wt)))
}

/// Makes `.worktrees/<branch>` on a new branch from `base` and records it. A worktree git already has there for
/// `branch` (made outside PDT) is adopted; any other folder there is `worktree_path_taken`. With `existing_branch`,
/// a branch that already exists is checked out instead of refused (`branch_exists`). A worktree made here that can't
/// be recorded (a full disk, a clashing row) is removed again, with the branch when it made it, so none is orphaned.
pub(crate) async fn make_worktree(
    st: &AppState,
    project: &Project,
    branch: &str,
    base: &str,
    existing_branch: bool,
) -> Result<Worktree, ApiError> {
    let repo = PathBuf::from(&project.repo_path);
    let path = worktree_path(&repo, branch);
    let (b, target, base) = (branch.to_string(), path.clone(), base.to_string());
    let (base_commit, made) = crate::routes::blocking(move || -> Result<(String, Made), ApiError> {
        pdt_git::check_worktree_path(&repo, &target)?;
        pdt_git::ensure_excluded(&repo, &format!("/{WORKTREES_DIR}/"))?;
        add_on_disk(&repo, &target, &b, &base, existing_branch)
    })
    .await??;
    let wt = Worktree {
        id: uuid::Uuid::now_v7().to_string(),
        project_id: project.id.clone(),
        branch: branch.to_string(),
        path: path.to_string_lossy().into_owned(),
        base_commit,
        created_at: now_ms(),
        missing: false,
        instance: None,
    };
    if let Err(e) = st.store.insert_worktree(&wt).await {
        if made != Made::Adopted {
            let (repo, branch) = (PathBuf::from(&project.repo_path), branch.to_string());
            let undone = tokio::task::spawn_blocking(move || {
                pdt_git::remove_worktree(&repo, &path, true)?;
                if made == Made::WorktreeAndBranch {
                    pdt_git::delete_branch(&repo, &branch)?;
                }
                Ok::<_, pdt_git::GitError>(())
            })
            .await;
            if let Ok(Err(err)) = undone {
                tracing::warn!(path = %wt.path, "could not remove a worktree PDT failed to record: {err}");
            }
        }
        return Err(e.into());
    }
    Ok(wt)
}

/// Makes the worktree `target` of `repo` on `branch` (see [`make_worktree`]): its head, and what it did. Blocking; also
/// a remote instance's, in a remote project's checkout.
pub(crate) fn add_on_disk(
    repo: &FsPath,
    target: &FsPath,
    branch: &str,
    base: &str,
    existing_branch: bool,
) -> Result<(String, Made), ApiError> {
    if target.exists() {
        let head = adoptable(repo, target, branch).ok_or_else(|| {
            ApiError::conflict(
                codes::WORKTREE_PATH_TAKEN,
                format!("the worktree folder {} is already in use (by another branch?)", target.display()),
            )
        })?;
        return Ok((head, Made::Adopted));
    }
    if existing_branch && pdt_git::branch_exists(repo, branch) {
        return Ok((pdt_git::add_worktree_for_branch(repo, target, branch)?, Made::Worktree));
    }
    Ok((pdt_git::add_worktree(repo, target, branch, base)?, Made::WorktreeAndBranch))
}

/// What `make_worktree` did on disk, so a failure to record it undoes only that.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    /// A worktree git already had, left as it was.
    Adopted,
    /// A new worktree on a branch that already existed.
    Worktree,
    /// A new worktree on a new branch.
    WorktreeAndBranch,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct RemoveQuery {
    /// Remove even with uncommitted changes (the user confirmed).
    force: bool,
    /// Also delete the branch.
    delete_branch: bool,
    /// Delete the branch even when it holds commits nothing else has (the user confirmed).
    force_branch: bool,
}

/// Removes a worktree's folder (git worktree remove) and forgets it. A worktree whose folder is already gone is
/// just forgotten.
pub(crate) async fn remove(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<RemoveQuery>,
) -> Result<StatusCode, ApiError> {
    remove_worktree(&st, &id, q.force, q.delete_branch, q.force_branch).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes a worktree (see `remove`): 409 `worktree_busy` while a session or run uses it, `worktree_attempt` while a
/// ticket's active attempt works in it, `worktree_dirty` with uncommitted changes unless `force`, `branch_unpushed`
/// when `delete_branch` would lose commits nothing else holds unless `force_branch`, `branch_not_deleted` when only
/// the branch stayed. One on a remote instance that is gone is only forgotten.
pub(crate) async fn remove_worktree(
    st: &AppState,
    id: &str,
    force: bool,
    delete_branch: bool,
    force_branch: bool,
) -> Result<(), ApiError> {
    let id = id.to_string();
    let wt = st.store.get_worktree(&id).await?.or_404("worktree")?;
    let attempts = st.store.list_active_attempts().await?;
    if let Some(a) = attempts.iter().find(|a| a.attempt.worktree_id.as_deref() == Some(id.as_str())) {
        let msg = format!("{} works in this worktree; finish the ticket or abandon its attempt first", a.ticket_key);
        return Err(ApiError::conflict(codes::WORKTREE_ATTEMPT, &msg));
    }
    let project = st.project(&wt.project_id).await?;
    let sessions: Vec<_> = st
        .store
        .list_sessions(&project.id)
        .await?
        .into_iter()
        .filter(|s| s.worktree_id.as_deref() == Some(&id))
        .collect();
    if sessions.iter().any(|s| st.terminal_running(&s.id)) {
        return Err(ApiError::conflict(codes::WORKTREE_BUSY, "stop this branch's sessions first"));
    }
    let active_run = st.store.list_active_runs().await?.into_iter().any(|r| r.worktree_id.as_deref() == Some(&id));
    if active_run {
        return Err(ApiError::conflict(codes::WORKTREE_BUSY, "stop this branch's runs first"));
    }
    let branch_error = match crate::exec::worktree_instance(st, &wt).await {
        Ok(Some(i)) => crate::exec::remove_worktree(st, &i, &wt.branch, force, delete_branch, force_branch).await?,
        // Its instance was removed or left (and dropped the project there): only the owner's row is left to go.
        Err(e) if e.code() == codes::REMOTE_PROJECT => {
            tracing::info!(worktree = %id, error = %e.message(), "forgetting a worktree on an instance that is gone");
            None
        }
        Err(e) => return Err(e),
        Ok(None) => {
            let (repo, path, branch) = (PathBuf::from(&project.repo_path), PathBuf::from(&wt.path), wt.branch.clone());
            crate::routes::blocking(move || remove_on_disk(&repo, &path, &branch, force, delete_branch, force_branch))
                .await??
        }
    };
    for s in sessions {
        crate::sessions::discard(st, &s.id).await;
    }
    st.store.delete_worktree(&id).await?;
    match branch_error {
        None => Ok(()),
        Some(msg) => Err(ApiError::conflict(
            codes::BRANCH_NOT_DELETED,
            format!("the worktree was removed, but its branch was not deleted: {msg}"),
        )),
    }
}

/// Removes the worktree `path` of `repo` (and with `delete_branch` its branch): why the branch stayed, if it did.
/// Refuses, before touching anything, uncommitted changes unless `force` and a branch holding commits no other branch,
/// remote-tracking branch or tag has unless `force_branch`: the check is made now, never trusted to a measured size.
/// Blocking; also a remote instance's.
pub(crate) fn remove_on_disk(
    repo: &FsPath,
    path: &FsPath,
    branch: &str,
    force: bool,
    delete_branch: bool,
    force_branch: bool,
) -> Result<Option<String>, ApiError> {
    let there = path.is_dir();
    if there && !force && pdt_git::is_dirty(path)? {
        return Err(ApiError::conflict(
            codes::WORKTREE_DIRTY,
            "this worktree has uncommitted changes; remove it anyway to discard them",
        ));
    }
    // Removals asked for at once (PDT-873) go one at a time: `git branch -D` takes the repository's `packed-refs.lock`
    // and fails when another holds it longer than git waits, and `git worktree remove` fails reading
    // `.git/worktrees/*` while another deletes its entry there. The branch check is in the same step (PDT-1038): read
    // while another removal deletes its branch, `rev-list --branches` fails on it, and two branches holding the same
    // commits would each count them as held by the other and both go.
    let lock = repo_lock(repo);
    let _one = lock.lock().unwrap_or_else(|e| e.into_inner());
    if delete_branch && !force_branch && pdt_git::branch_exists(repo, branch) {
        let only = pdt_git::commits_only_on(repo, branch)?;
        if only > 0 {
            let s = if only == 1 { "" } else { "s" };
            return Err(ApiError::conflict(
                codes::BRANCH_UNPUSHED,
                format!(
                    "the branch {branch} has {only} commit{s} no other branch or remote has; delete it anyway to lose them"
                ),
            ));
        }
    }
    if there {
        pdt_git::remove_worktree(repo, path, force)?;
    } else {
        pdt_git::prune_worktrees(repo)?;
    }
    // The folder is gone either way; a branch that won't delete is reported, not fatal.
    Ok(if delete_branch { pdt_git::delete_branch(repo, branch).err().map(|e| e.to_string()) } else { None })
}

/// The lock of `repo`'s removals ([`remove_on_disk`]).
fn repo_lock(repo: &FsPath) -> Arc<Mutex<()>> {
    static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);
    let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    // Forget the ones nobody holds or waits for.
    locks.retain(|_, l| Arc::strong_count(l) > 1);
    locks.entry(repo.to_path_buf()).or_default().clone()
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{delete, get};
    axum::Router::new()
        .route("/worktrees/{id}", delete(remove))
        .route("/projects/{id}/worktrees", get(list).post(create))
}
