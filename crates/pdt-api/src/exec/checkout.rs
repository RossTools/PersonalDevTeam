//! A remote project's checkout on this instance (the remote end of a project link): where it is, cloning or fetching
//! it, its worktrees, and the git questions the owner asks about a branch.

use super::*;
use crate::error::{ApiError, codes};
use crate::link::{self, Signed};
use crate::routes::AppState;
use axum::Json;
use axum::extract::State;
use pdt_core::link::OwnerLink;
use pdt_core::worktree::{WORKTREES_DIR, worktree_path};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// By link: held while its checkout is made or fetched, so two first tickets never clone at once (PDT-777).
#[derive(Default)]
pub(super) struct Checkouts(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

/// Checks a branch the owner names before it becomes a worktree's folder (`worktree_path` only replaces `/`, so on
/// Windows a `\\..\\` or `C:\\` would leave `.worktrees`), and gives it back as checked (trimmed).
pub(super) fn valid_branch(branch: &str) -> Result<String, ApiError> {
    pdt_core::worktree::NewWorktree { branch: branch.to_string(), base: None }
        .validate()
        .map(|v| v.branch)
        .map_err(|e| ApiError::invalid(e.to_string()))
}

/// `branch`'s worktree folder in `repo` (a remote project's checkout), which may not be there yet: the branch must be
/// a plain branch name, and no symlink on the way may send the folder outside the checkout (PDT-643: the checkout is
/// a clone of the owner's repository, which can commit `.worktrees -> ../..`). Blocking (it looks at the folders).
pub(super) fn worktree_in(repo: &Path, branch: &str) -> Result<PathBuf, ApiError> {
    let path = worktree_path(repo, &valid_branch(branch)?);
    pdt_git::check_worktree_path(repo, &path)?;
    Ok(path)
}

/// `branch`'s worktree folder in the remote project's checkout for the owner on `link` ([`worktree_in`]), which must
/// be there (`worktree_missing` when it isn't). Blocking.
pub(super) fn worktree_of(st: &AppState, link: &OwnerLink, branch: &str) -> Result<PathBuf, ApiError> {
    let path = worktree_in(&checkout_dir(st, link), branch)?;
    if !path.is_dir() {
        return Err(crate::review::missing());
    }
    Ok(path)
}

/// [`worktree_of`] for an agent or terminal the owner opens here: a missing worktree is a `remote_project` refusal
/// that names this instance, which the owner shows as it is.
pub(super) async fn open_worktree(st: &AppState, link: &OwnerLink, branch: &str) -> Result<PathBuf, ApiError> {
    match worktree_of(st, link, branch) {
        Err(e) if e.code() == codes::WORKTREE_MISSING => Err(ApiError::conflict(
            codes::REMOTE_PROJECT,
            format!("{} has no worktree for {}", link::instance_name(st).await?, branch.trim()),
        )),
        r => r,
    }
}

/// Where this instance keeps a remote project's checkout: the link's folder, else `checkouts/<owner's project id>`, so
/// pairing again with the same project finds the same checkout. A checkout made before PDT-777 is in
/// `checkouts/<link id>`, and stays there.
pub(crate) fn checkout_dir(st: &AppState, link: &OwnerLink) -> PathBuf {
    match link.checkout_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(crate::host::expand_home(p, st.home_dir.get().as_deref())),
        None => {
            let old = st.data_dir.join("checkouts").join(&link.link_id);
            if old.join(".git").exists() { old } else { st.data_dir.join("checkouts").join(&link.owner_project_id) }
        }
    }
}

/// Whether `dir` holds a checkout already.
pub(crate) fn has_checkout(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// The remote project's checkout, cloned from the owner's `origin` on first use, else fetched (best effort). With no
/// `origin` (the owner's repository has none) it is made from, and catches up with, the owner's `base` over the link
/// (PDT-730).
///
/// One at a time per link: a second ticket waits for the first one's clone instead of finding it half made. git clones
/// into a folder beside the checkout, which is renamed into place once it is complete.
pub(super) async fn ensure_checkout(st: &AppState, link: &OwnerLink, base: &str) -> Result<PathBuf, ApiError> {
    Ok(checkout_with_base(st, link, base).await?.0)
}

/// [`ensure_checkout`], and why its `base` may not be the newest, when getting it failed (the fetch's error, shortened,
/// as Start tells the user; PDT-1028).
async fn checkout_with_base(
    st: &AppState,
    link: &OwnerLink,
    base: &str,
) -> Result<(PathBuf, Option<String>), ApiError> {
    let lock =
        st.exec.checkouts.0.lock().unwrap_or_else(|e| e.into_inner()).entry(link.link_id.clone()).or_default().clone();
    let _one = lock.lock().await;
    let dir = checkout_dir(st, link);
    let (d, url, b) = (dir.clone(), link.repo_url.clone(), base.to_string());
    let (from_owner, failed) = crate::routes::blocking(move || -> Result<(Option<bool>, Option<String>), ApiError> {
        if has_checkout(&d) {
            if pdt_git::remote_url(&d, "origin").is_none() {
                return Ok((Some(true), None));
            }
            let failed = match pdt_git::fetch(&d, "origin", &b, pdt_git::QUICK_FETCH_TIMEOUT) {
                Ok(()) => None,
                Err(e) => {
                    tracing::info!(error = %e, "could not fetch the base branch; using the checkout's refs");
                    let said = match e {
                        pdt_git::GitError::Command(m) => m,
                        e => e.to_string(),
                    };
                    Some(pdt_core::start::short_git_error(&said))
                }
            };
            return Ok((None, failed));
        }
        if d.read_dir().is_ok_and(|mut r| r.next().is_some()) {
            return Err(ApiError::conflict(
                codes::REMOTE_PROJECT,
                format!("{} isn't empty and isn't a checkout of the project: pick another folder", d.display()),
            ));
        }
        let _ = std::fs::remove_dir(&d);
        let Some(url) = url else { return Ok((Some(false), None)) };
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "checkout".into());
        let staging = d.with_file_name(format!(".{name}.cloning"));
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let watch = pdt_git::CloneWatch { stall: pdt_git::CLONE_STALL_TIMEOUT, cancel: &cancel, progress: &mut |_| {} };
        pdt_git::clone_watched(&url, &d, &staging, watch)?;
        Ok((None, None))
    })
    .await??;
    let failed = match from_owner {
        Some(true) => match super::git_sync::sync_base(st, link, &dir, base).await {
            Ok(()) => failed,
            Err(e) => {
                tracing::info!(error = %e.message(), "could not catch up with the owner's base branch; using the checkout's refs");
                Some(pdt_core::start::short_git_error(e.message()))
            }
        },
        Some(false) => {
            super::git_sync::sync_base(st, link, &dir, base).await?;
            failed
        }
        None => failed,
    };
    Ok((dir, failed))
}

pub(crate) async fn worktree_route(
    State(st): State<AppState>,
    Signed(link, mut req): Signed<WorktreeReq>,
) -> Result<Json<WorktreeMade>, ApiError> {
    req.branch = valid_branch(&req.branch)?;
    let (repo, fetch_error) = checkout_with_base(&st, &link, &req.base).await?;
    let target = worktree_in(&repo, &req.branch)?;
    let (r, t, b, base) = (repo.clone(), target.clone(), req.branch.clone(), req.base.clone());
    let (base_commit, _) = crate::routes::blocking(move || {
        pdt_git::ensure_excluded(&r, &format!("/{WORKTREES_DIR}/"))?;
        let from = if pdt_git::remote_url(&r, "origin").is_some() { pdt_git::start_point(&r, &base) } else { base };
        crate::worktrees::add_on_disk(&r, &t, &b, &from, req.existing_branch)
    })
    .await??;
    Ok(Json(WorktreeMade { path: target.to_string_lossy().into_owned(), base_commit, fetch_error }))
}

pub(crate) async fn remove_worktree_route(
    State(st): State<AppState>,
    Signed(link, mut req): Signed<RemoveWorktreeReq>,
) -> Result<Json<Removed>, ApiError> {
    req.branch = valid_branch(&req.branch)?;
    let repo = checkout_dir(&st, &link);
    let path = worktree_in(&repo, &req.branch)?;
    let rows = st.store.list_open_exec_sessions(Some(&link.link_id)).await?;
    let busy = {
        let ptys = super::remote_pty::alive(&st, &link.link_id);
        rows.iter().any(|e| {
            Path::new(&e.cwd) == path && (st.exec.remote.is_running(&e.session_id) || ptys.contains(&e.session_id))
        })
    };
    if busy {
        return Err(ApiError::conflict(codes::WORKTREE_BUSY, "stop this branch's sessions first"));
    }
    let branch_error = crate::routes::blocking(move || {
        crate::worktrees::remove_on_disk(&repo, &path, &req.branch, req.force, req.delete_branch, req.force_branch)
    })
    .await??;
    Ok(Json(Removed { branch_error }))
}

pub(crate) async fn git_route(
    State(st): State<AppState>,
    Signed(link, mut req): Signed<GitReq>,
) -> Result<Json<Value>, ApiError> {
    req.branch = valid_branch(&req.branch)?;
    let repo = checkout_dir(&st, &link);
    let worktree = worktree_in(&repo, &req.branch)?;
    Ok(Json(match req.op {
        GitOp::HasChanges { base, base_commit } => {
            let branch = req.branch.clone();
            let changes = crate::routes::blocking(move || {
                let dirty = worktree.is_dir() && pdt_git::is_dirty(&worktree).unwrap_or(true);
                let origin = format!("origin/{base}");
                let own = |head: String| pdt_git::has_own_commits(&repo, &head, &base_commit, &[&base, &origin]);
                dirty || pdt_git::rev_parse(&repo, &format!("refs/heads/{branch}")).is_none_or(own)
            })
            .await?;
            serde_json::json!({ "changes": changes })
        }
        GitOp::Head => {
            let branch = req.branch.clone();
            let head =
                crate::routes::blocking(move || pdt_git::rev_parse(&repo, &format!("refs/heads/{branch}"))).await?;
            serde_json::json!({ "head": head })
        }
        GitOp::Changes { base, fallback, known } => {
            let (st, branch) = (st.clone(), req.branch.clone());
            let reply = crate::routes::blocking(move || {
                let wt = super::files::place(&st, &link, Some(&branch))?;
                super::review::changes_there(&wt, &base, &fallback, known.as_deref())
            })
            .await??;
            serde_json::to_value(reply).map_err(ApiError::internal)?
        }
        GitOp::Sides { base, fallback, path, old_path } => {
            let (st, branch) = (st.clone(), req.branch.clone());
            let sides = crate::routes::blocking(move || {
                let wt = super::files::place(&st, &link, Some(&branch))?;
                let (rel, old) = (crate::files::clean_path(&path)?, crate::files::clean_path(&old_path)?);
                if rel.is_empty() || old.is_empty() {
                    return Err(ApiError::invalid("name a file"));
                }
                crate::review::sides_in(&wt, &base, &fallback, rel, old)
            })
            .await??;
            serde_json::to_value(sides).map_err(ApiError::internal)?
        }
        GitOp::ChangedFiles { base, fallback } => {
            let (st, branch) = (st.clone(), req.branch.clone());
            let files = crate::routes::blocking(move || {
                let wt = super::files::place(&st, &link, Some(&branch))?;
                Ok::<_, ApiError>(pdt_git::changed_files(&wt, &base, &fallback)?)
            })
            .await??;
            serde_json::json!(files)
        }
        GitOp::MergeCheck { base } => {
            let (st, branch) = (st.clone(), req.branch.clone());
            let check = crate::routes::blocking(move || {
                let wt = super::files::place(&st, &link, Some(&branch))?;
                super::review::merge_check_there(&repo, &wt, &branch, &base)
            })
            .await??;
            serde_json::to_value(check).map_err(ApiError::internal)?
        }
        GitOp::UpdateBase { base, remote_pr } => {
            // With no `origin` to fetch it from, the base the branch catches up with is the owner's.
            let r = repo.clone();
            let own = crate::routes::blocking(move || pdt_git::remote_url(&r, "origin").is_none()).await?;
            if own && let Err(e) = super::git_sync::sync_base(&st, &link, &repo, &base).await {
                tracing::info!(error = %e.message(), "could not catch up with the owner's base branch");
            }
            let (port, output) = crate::workflow::nodes::conflicts::update_without_rules(
                &repo,
                &worktree,
                &base,
                &req.branch,
                remote_pr,
            )
            .await;
            serde_json::json!({ "port": port, "output": output })
        }
    }))
}
