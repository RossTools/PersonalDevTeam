//! The local forge (PDT-178): `forge = "local"` in `.pdt/project.toml`, for a repository with no remote. PDT is the
//! forge. An active attempt's branch with commits its base lacks has a change request, kept in the store; CI is the
//! `[ci]` command, run in the attempt's worktree on each new branch head (its log in `<data dir>/local-ci`); merging is
//! a fast-forward or a merge commit into the base in the project's checkout, once CI passes. No merge queue, no issues,
//! no reviews on the forge (PDT's own review only).
//!
//! The PR poller reads it like any forge; each read of a change request also moves it on (opens it, starts CI on a new
//! head, merges it once it is set to merge and CI passed). A run that ends wakes [`run_local_ci_watch`], which reads
//! the attempt again at once rather than at the next 60 s poll. Its runs are read as a CI provider, [`LocalCi`]
//! (PDT-242), the local forge's own CI.
//!
//! With `[push] remote` (PDT-245) the repository has a plain git remote on any host: the merge commit (or the branch
//! head, for a fast-forward) is pushed to the remote's base first, and the local base moves only once the remote took
//! it. A push the remote refuses because it moved on is recovered: fetch, fast-forward the local base, merge it into
//! the branch (whose new head CI runs on again), and merge once that passes. What can't be recovered is a notice in
//! the Inbox, and the change request waits for the next Merge. With `branches`, each ticket branch is pushed too as it
//! moves. Git uses the user's own credentials; PDT stores none.
//!
//! A remote attempt (PDT-730) has its branch and worktree on a remote instance: each read brings the branch's head
//! from there into the project's checkout first (`exec::pull_branch`), so the change request, its merge and the push
//! go on here as for any branch, and CI runs in its worktree there (`exec::start_remote_ci`), its output in the same
//! log. A refused push's catching up merges the base into the branch there. The branch is brought here before the
//! lock every project's change requests share is taken, and a merge's push and catching up run after it is let go, so
//! an instance or a git remote that is slow or hangs holds up only that branch (and its project's other merges).

use crate::error::{ApiError, OrNotFound, codes, short_text};
use crate::extract::ApiPath;
use crate::routes::{AppState, now_ms};
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use pdt_agents::log_file::{self, LOG_CAP};
use pdt_core::brand::SHORT_NAME;
use pdt_core::ci_retry::short_sha;
use pdt_core::forge::ForgeNotes;
use pdt_core::inbox::{InboxGroup, InboxKind};
use pdt_core::link::RemoteInstance;
use pdt_core::pr::{CiJob, CiRun, CiState, LOCAL_CI, Mergeable, PrState};
use pdt_core::runconfig::PushDef;
use pdt_core::ticket::Actor;
use pdt_forge::{
    Capabilities, ChangeRequest, CiCapabilities, CiConfig, CiProvider, Forge, ForgeError, MergeSettings, MergeStrategy,
};
use pdt_store::{AttemptInfo, LocalChange, LocalCiRun, Store};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The longest one CI run may take before it is stopped and fails.
const CI_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

/// How often a running CI command's log is checked against its cap ([`LOG_CAP`]).
const CAP_EVERY: Duration = Duration::from_secs(5);

/// How many times a change request's refused push is recovered before PDT asks the user instead.
const MAX_RECOVERIES: u32 = 3;

/// One branch's lock ([`LocalCiState::branch`]).
type BranchLock = Arc<tokio::sync::Mutex<()>>;

/// How a running CI process is stopped: by a newer commit on its branch, or by the user (PDT-921).
#[derive(Default)]
struct Stop {
    notify: tokio::sync::Notify,
    by_user: AtomicBool,
}

impl Stop {
    fn newer_commit(&self) {
        self.notify.notify_one();
    }

    fn by_user(&self) {
        self.by_user.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }

    /// How a stopped run ends, and what its log says. One the user stopped fails (it doesn't pass, and isn't started
    /// again as a run cut short would be); Re-run starts it again.
    fn ended(&self) -> (CiState, &'static str) {
        if self.by_user.load(Ordering::SeqCst) {
            (CiState::Failed, "stopped by the user")
        } else {
            (CiState::Cancelled, "stopped, the branch has a newer commit")
        }
    }
}

/// What every local-forge project shares: the CI runs going on in this pdtd, and the wake-up when one ends.
pub(crate) struct LocalCiState {
    /// Each running CI process by run id, with the signal that stops it.
    live: Mutex<HashMap<i64, Arc<Stop>>>,
    /// One change request moves on at a time (two reads at once would open two, or start CI twice). Never held across
    /// git's remote or a call to a remote instance: a remote attempt's branch is brought here under its branch's lock
    /// first, and a merge pushed to `[push] remote` (with a refused push's catching up) runs after it is let go, under
    /// the branch's lock and its project's [`Self::pushing`] lock (PDT-811).
    step: tokio::sync::Mutex<()>,
    /// By (project, branch): one read of a branch's change request at a time, from bringing a remote attempt's branch
    /// here to the end of its step, so the branch doesn't move under its own step (PDT-751).
    branches: Mutex<HashMap<(String, String), BranchLock>>,
    /// By project: one merge pushed to its remote at a time, as each moves the project's base (PDT-811).
    pushes: Mutex<HashMap<String, BranchLock>>,
    /// How many refused pushes each change request recovered from, by id (PDT-245).
    recoveries: Mutex<HashMap<i64, u32>>,
    /// (project, branch) of each run that ended.
    ended: tokio::sync::mpsc::UnboundedSender<(String, String)>,
    ended_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<(String, String)>>>,
}

impl Default for LocalCiState {
    fn default() -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        LocalCiState {
            live: Default::default(),
            step: Default::default(),
            branches: Default::default(),
            pushes: Default::default(),
            recoveries: Default::default(),
            ended: tx,
            ended_rx: Mutex::new(Some(rx)),
        }
    }
}

impl LocalCiState {
    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Arc<Stop>>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn recoveries(&self) -> std::sync::MutexGuard<'_, HashMap<i64, u32>> {
        self.recoveries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The lock of `branch` in `project` (the locks no read holds are dropped).
    fn branch(&self, project: &str, branch: &str) -> BranchLock {
        let mut m = self.branches.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, l| Arc::strong_count(l) > 1);
        m.entry((project.to_string(), branch.to_string())).or_default().clone()
    }

    /// The lock of `project`'s merges pushed to its remote (the locks no merge holds are dropped).
    fn pushing(&self, project: &str) -> BranchLock {
        let mut m = self.pushes.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, l| Arc::strong_count(l) > 1);
        m.entry(project.to_string()).or_default().clone()
    }
}

/// The local forge of one project.
pub(crate) struct LocalForge {
    st: AppState,
    store: Store,
    rt: tokio::runtime::Handle,
    ci: Arc<LocalCiState>,
    project_id: String,
    repo: PathBuf,
    /// The `[ci]` command; None: no CI, so a change request merges as soon as it is set to.
    command: Option<String>,
    /// `[push]`: the remote the base is pushed to on merge; None: it pushes nowhere.
    push: Option<PushDef>,
    logs: PathBuf,
    port: u16,
    /// The user's login PATH, so the command finds what a terminal would.
    path: Option<String>,
}

/// The URL of a local CI run's log (`GET /api/local-ci/runs/{id}/log`).
pub(crate) fn log_url(port: u16, id: i64) -> String {
    format!("http://127.0.0.1:{port}/api/local-ci/runs/{id}/log")
}

fn log_path(logs: &std::path::Path, id: i64) -> PathBuf {
    logs.join(format!("{id}.log"))
}

/// What a run's log reads as when its file isn't there (PDT-923): nothing yet while it is queued or running, and a
/// line saying it was removed once it has ended ([`prune_local_ci_logs`]), so it doesn't read as a run that printed
/// nothing.
fn missing_log(state: CiState) -> String {
    if matches!(state, CiState::Queued | CiState::Running) {
        return String::new();
    }
    format!(
        "{SHORT_NAME}: this run's log was removed. {SHORT_NAME} keeps the logs of each change request's last \
         {LOGS_KEPT_PER_CHANGE} runs, for 30 days after they end.\n"
    )
}

fn failed(e: impl std::fmt::Display) -> ForgeError {
    ForgeError::Failed(e.to_string())
}

/// A database error, said and logged as a route says it ([`ApiError`]'s `From<StoreError>`, PDT-944): a failed write
/// keeps "PDT can't save changes", which [`crate::forge::api_error`] answers as `write_failed`; the database's own
/// text goes to the log.
fn store_failed(e: pdt_store::StoreError) -> ForgeError {
    ForgeError::Failed(ApiError::from(e).message().to_string())
}

/// A git error, said and logged as a route says it (`From<GitError>`, PDT-944): git's stderr shortened, its paths cut.
fn git_failed(e: pdt_git::GitError) -> ForgeError {
    ForgeError::Failed(ApiError::from(e).message().to_string())
}

/// Where a change request's CI runs.
enum CiAt {
    /// The attempt's worktree here.
    Local(PathBuf),
    /// The attempt's worktree on a remote instance.
    Remote(Box<RemoteInstance>),
}

/// A change request moved on: as stored, and whether it conflicts with its base.
struct Stepped {
    change: LocalChange,
    mergeable: Mergeable,
    /// The newest CI run's log.
    url: String,
}

impl LocalForge {
    pub(crate) fn new(
        st: &AppState,
        project_id: &str,
        repo_path: &str,
        command: Option<String>,
        push: Option<PushDef>,
    ) -> Self {
        LocalForge {
            st: st.clone(),
            store: st.store.clone(),
            rt: tokio::runtime::Handle::current(),
            ci: st.local_ci.clone(),
            project_id: project_id.to_string(),
            repo: PathBuf::from(repo_path),
            command,
            push,
            logs: st.data_dir.join("local-ci"),
            port: st.listen_port,
            path: st.platform.login_path.clone(),
        }
    }

    /// Runs the forge's async work from the blocking thread a forge is called on.
    fn block<T>(&self, f: impl Future<Output = Result<T, ForgeError>>) -> Result<T, ForgeError> {
        self.rt.block_on(f)
    }

    /// Moves `branch`'s change request on (see the module docs) and gives it; None when it has none.
    async fn step(&self, branch: &str) -> Result<Option<Stepped>, ForgeError> {
        let lock = self.ci.branch(&self.project_id, branch);
        let _branch = lock.lock().await;
        // A remote attempt's branch is brought here first, before `step` is taken: the instance may be slow (a whole
        // repository's first bundle) or hang, and every project's change requests wait on `step`. Err: its instance
        // can't be asked now (it has left, or can't be reached), so the branch is as last seen and CI waits.
        let pulled = match self.attempt(branch).await? {
            Some(a) if a.instance_id.is_some() => Some(self.pull(&a).await),
            _ => None,
        };
        let one = self.ci.step.lock().await;
        let change = self.store.local_change_for_branch(&self.project_id, branch).await.map_err(store_failed)?;
        let attempt = self.attempt(branch).await?;
        let remote = match &attempt {
            Some(a) if a.instance_id.is_some() => {
                Some(pulled.unwrap_or_else(|| Err("the attempt moved to another instance".into())))
            }
            _ => None,
        };
        let head = match &remote {
            Some(Ok((_, head))) => head.clone(),
            _ => {
                let (repo, b) = (self.repo.clone(), branch.to_string());
                tokio::task::spawn_blocking(move || pdt_git::rev_parse(&repo, &format!("refs/heads/{b}")))
                    .await
                    .map_err(failed)?
            }
        };
        let remote: Option<Option<RemoteInstance>> = remote.map(|r| r.ok().map(|(i, _)| i));
        // An ended attempt's (or a deleted branch's) change request stays as it was.
        let (Some(attempt), Some(head)) = (attempt, head) else {
            return Ok(match change {
                Some(c) => Some(self.stepped(c, Mergeable::Mergeable).await),
                None => None,
            });
        };
        let base = match &change {
            Some(c) if c.state == PrState::Open => c.base_branch.clone(),
            _ => attempt.attempt.base_branch.clone(),
        };
        let (repo, b, base_c) = (self.repo.clone(), branch.to_string(), base.clone());
        let preview = tokio::task::spawn_blocking(move || pdt_git::merge_preview(&repo, &b, &base_c))
            .await
            .map_err(failed)?
            .map_err(git_failed)?;
        let mut change = match change {
            Some(c) if c.state == PrState::Open => {
                if preview.commits == 0 {
                    // Its commits reached the base some other way (merged by hand): merged.
                    self.store.end_local_change(c.id, PrState::Merged, &head, now_ms()).await.map_err(store_failed)?;
                    return self.reread(branch, Mergeable::Mergeable).await;
                }
                if c.head_sha != head {
                    self.store.set_local_change_head(c.id, &head).await.map_err(store_failed)?;
                    self.push_branch(branch);
                }
                LocalChange { head_sha: head.clone(), ..c }
            }
            // Nothing of its own yet (or only what is merged): no change request to open.
            other if preview.commits == 0 => {
                return Ok(match other {
                    Some(c) => Some(self.stepped(c, Mergeable::Mergeable).await),
                    None => None,
                });
            }
            _ => {
                let title = match self.store.get_ticket_summary(&attempt.ticket_id).await.map_err(store_failed)? {
                    Some(t) => format!("{}: {}", attempt.ticket_key, t.title),
                    None => attempt.ticket_key.clone(),
                };
                let c = self
                    .store
                    .open_local_change(&self.project_id, branch, &base, &title, &head, now_ms())
                    .await
                    .map_err(store_failed)?;
                tracing::info!(ticket = %attempt.ticket_key, number = c.number, "opened a local change request");
                self.push_branch(branch);
                c
            }
        };
        let mergeable = if preview.conflicts.is_empty() { Mergeable::Mergeable } else { Mergeable::Conflicting };
        let at = match &remote {
            Some(i) => i.clone().map(|i| CiAt::Remote(Box::new(i))),
            None => attempt.worktree_path.as_deref().map(PathBuf::from).filter(|w| w.is_dir()).map(CiAt::Local),
        };
        let ci = match (&self.command, at) {
            // A command the user hasn't approved waits for them (PDT-405).
            (Some(command), Some(_)) if !self.approved(&change, command).await? => None,
            (Some(command), Some(at)) => self.run_ci(&change, command, at).await?,
            // No worktree to run in (or its instance can't be reached): CI waits for one.
            (Some(_), None) => None,
            // No CI: a run queued before `[ci]` was dropped would never start (PDT-960).
            (None, _) => {
                self.cancel_queued(&change).await?;
                Some(CiState::Passed)
            }
        };
        // A remote attempt merges only as it is there now: not while its instance can't be asked.
        let reached = !matches!(remote, Some(None));
        let remote = remote.flatten();
        let ready = change.auto_merge && reached && mergeable == Mergeable::Mergeable && ci == Some(CiState::Passed);
        if ready && let Some(push) = &self.push {
            // The push, and a refused one's catching up, wait on the remote (git's, or the instance the branch is on):
            // every project's change requests wait on `step`, so it is let go first. The branch's lock keeps this
            // change request's reads out, and the project's push lock its other merges.
            drop(one);
            let pushing = self.ci.pushing(&self.project_id);
            let _pushing = pushing.lock().await;
            let message = format!("Merge {branch}: {}", change.title);
            // Merged or not, the stored change request has the news (merged, or no longer set to merge).
            self.merge_and_push(&attempt, &change, push, &message, remote.as_ref()).await?;
            return self.reread(branch, mergeable).await;
        }
        if ready {
            let message = format!("Merge {branch}: {}", change.title);
            let (repo, b, base) = (self.repo.clone(), branch.to_string(), change.base_branch.clone());
            let merged = tokio::task::spawn_blocking(move || pdt_git::merge_fast_forward(&repo, &b, &base, &message))
                .await
                .map_err(failed)?;
            match merged {
                Ok(pdt_git::MergeOutcome::Merged { commit }) => {
                    self.store
                        .end_local_change(change.id, PrState::Merged, &head, now_ms())
                        .await
                        .map_err(store_failed)?;
                    tracing::info!(ticket = %attempt.ticket_key, number = change.number, commit = %commit,
                        "merged a local change request");
                    return self.reread(branch, mergeable).await;
                }
                // Conflicts are the agent's (the poller tells it); a dirty base checkout, the user's.
                Ok(other) => tracing::warn!(ticket = %attempt.ticket_key, outcome = ?other,
                    "could not merge a local change request"),
                Err(e) => tracing::warn!(ticket = %attempt.ticket_key, error = %e,
                    "could not merge a local change request"),
            }
            change.auto_merge = true;
        }
        Ok(Some(self.stepped(change, mergeable).await))
    }

    /// The project's active attempt on `branch`.
    async fn attempt(&self, branch: &str) -> Result<Option<AttemptInfo>, ForgeError> {
        let attempts = self.store.list_active_attempts().await.map_err(store_failed)?;
        Ok(attempts.into_iter().find(|a| a.project_id == self.project_id && a.attempt.branch == branch))
    }

    /// Brings a remote attempt's branch from its instance into the project's checkout: the instance, and the branch's
    /// head (None when it has none there).
    async fn pull(&self, a: &AttemptInfo) -> Result<(RemoteInstance, Option<String>), String> {
        let id = a.instance_id.as_deref().unwrap_or_default();
        let i =
            crate::exec::remote_instance(&self.st, &self.project_id, id).await.map_err(|e| e.message().to_string())?;
        let (branch, base) = (&a.attempt.branch, &a.attempt.base_branch);
        match crate::exec::pull_branch(&self.st, &i, &self.repo, branch, base).await {
            Ok(head) => Ok((i, head)),
            Err(e) => {
                tracing::debug!(ticket = %a.ticket_key, instance = %i.name, error = %e,
                    "could not bring a remote attempt's branch here");
                Err(e)
            }
        }
    }

    async fn reread(&self, branch: &str, mergeable: Mergeable) -> Result<Option<Stepped>, ForgeError> {
        match self.store.local_change_for_branch(&self.project_id, branch).await.map_err(store_failed)? {
            Some(c) => Ok(Some(self.stepped(c, mergeable).await)),
            None => Ok(None),
        }
    }

    /// Pushes `branch` to the remote in the background when `[push] branches` asks for it (a backup, or for CI that
    /// watches pushed branches). The agent may rewrite its branch, so it is forced; a failure is only logged.
    fn push_branch(&self, branch: &str) {
        let Some(push) = self.push.clone().filter(|p| p.branches) else { return };
        let (repo, spec) = (self.repo.clone(), format!("+refs/heads/{branch}:refs/heads/{branch}"));
        self.rt.spawn_blocking(move || {
            if let Err(e) = push_to(&repo, &push.remote, &spec) {
                tracing::warn!(remote = %push.remote, %spec, error = %e, "could not push a ticket branch");
            }
        });
    }

    /// Merges the change request by way of the remote: the commit its base becomes is pushed there first, and the local
    /// base moves only once the remote took it. A refused push is recovered ([`Self::recover`]).
    async fn merge_and_push(
        &self,
        attempt: &AttemptInfo,
        change: &LocalChange,
        push: &PushDef,
        message: &str,
        there: Option<&RemoteInstance>,
    ) -> Result<(), ForgeError> {
        let (repo, b, base, m) =
            (self.repo.clone(), change.branch.clone(), change.base_branch.clone(), message.to_string());
        let prepared =
            tokio::task::spawn_blocking(move || pdt_git::prepare_merge(&repo, &b, &base, &m)).await.map_err(failed)?;
        let (old, commit) = match prepared {
            Ok(pdt_git::PreparedMerge::Ready { old, commit }) => (old, commit),
            // Conflicts are the agent's (the poller tells it); a dirty base checkout, the user's.
            other => {
                tracing::warn!(ticket = %attempt.ticket_key, outcome = ?other, "could not merge a local change request");
                return Ok(());
            }
        };
        let base = &change.base_branch;
        let (repo, remote, spec) = (self.repo.clone(), push.remote.clone(), format!("{commit}:refs/heads/{base}"));
        let pushed = tokio::task::spawn_blocking(move || push_to(&repo, &remote, &spec)).await.map_err(failed)?;
        match pushed {
            Ok(pdt_git::PushOutcome::Pushed) => {}
            Ok(pdt_git::PushOutcome::Rejected(why)) => {
                self.recover(attempt, change, push, &why, there).await?;
                return Ok(());
            }
            Err(e) => {
                let cause = e.to_string();
                let text = format!(
                    "{SHORT_NAME} could not push `{base}` to the remote `{}` for change request #{} ({}): {}\n\n\
                     Git pushes with your own credentials (ssh keys or a credential helper) and can't ask for them. \
                     Fix the remote or the credentials, then Merge again.",
                    push.remote,
                    change.number,
                    change.branch,
                    git_text(&e)
                );
                self.give_up(attempt, change, "push-failed", "Could not push to the remote", text, &cause).await;
                return Ok(());
            }
        }
        let (repo, base_c, old_c, commit_c) = (self.repo.clone(), base.clone(), old.clone(), commit.clone());
        let advanced = tokio::task::spawn_blocking(move || pdt_git::advance_branch(&repo, &base_c, &old_c, &commit_c))
            .await
            .map_err(failed)?;
        if let Err(e) = advanced {
            // The remote has the merge; the local base catches up by hand (a pull), after which the change is merged.
            let cause = e.to_string();
            let text = format!(
                "{SHORT_NAME} pushed change request #{} ({}) to `{base}` on the remote `{}`, but could not move the \
                 local `{base}` to it: {}\n\nPull `{base}` from `{}` in the project's checkout.",
                change.number,
                change.branch,
                push.remote,
                git_text(&e),
                push.remote
            );
            let title = "Merged on the remote, not here";
            self.give_up(attempt, change, "advance-failed", title, text, &cause).await;
            return Ok(());
        }
        self.store
            .end_local_change(change.id, PrState::Merged, &change.head_sha, now_ms())
            .await
            .map_err(store_failed)?;
        self.ci.recoveries().remove(&change.id);
        tracing::info!(ticket = %attempt.ticket_key, number = change.number, commit = %commit, remote = %push.remote,
            "merged a local change request and pushed it");
        Ok(())
    }

    /// The remote refused the push because its base moved on: fetch it, fast-forward the local base to it and merge
    /// that into the branch, whose new head CI runs on again before the merge is tried again. What can't be done this
    /// way (the bases diverged, a dirty checkout, too many tries) is a notice for the user.
    async fn recover(
        &self,
        attempt: &AttemptInfo,
        change: &LocalChange,
        push: &PushDef,
        why: &str,
        there: Option<&RemoteInstance>,
    ) -> Result<(), ForgeError> {
        let (base, branch, remote) = (&change.base_branch, &change.branch, &push.remote);
        let tries = {
            let mut r = self.ci.recoveries();
            let n = r.entry(change.id).or_default();
            *n += 1;
            *n
        };
        if tries > MAX_RECOVERIES {
            let text = format!(
                "The remote `{remote}` refused change request #{} ({branch}) {MAX_RECOVERIES} times: its `{base}` \
                 keeps moving on.\n\n{}\n\nMerge again to try once more.",
                change.number,
                short_text(why)
            );
            let title = "The remote keeps refusing the merge";
            self.give_up(attempt, change, "push-rejected", title, text, why).await;
            return Ok(());
        }
        tracing::info!(ticket = %attempt.ticket_key, number = change.number, %remote, "the remote moved on; catching up");
        let (repo, r, b) = (self.repo.clone(), remote.clone(), base.clone());
        let caught_up = tokio::task::spawn_blocking(move || catch_up(&repo, &r, &b)).await.map_err(failed)?;
        let tip = match caught_up {
            Ok(tip) => tip,
            Err(e) => {
                let cause = e.to_string();
                let text = format!(
                    "The remote `{remote}` refused change request #{} ({branch}) because its `{base}` moved on, and \
                     {SHORT_NAME} could not catch up with it: {}\n\nBring the local `{base}` and `{remote}/{base}` \
                     together by hand (pull, then push), then Merge again.",
                    change.number,
                    git_text(&e)
                );
                let title = "Could not catch up with the remote";
                self.give_up(attempt, change, "catch-up-failed", title, text, &cause).await;
                return Ok(());
            }
        };
        let merged = match there {
            // There, where the branch is: the next read brings its new head here.
            Some(i) => merge_base_there(&self.st, i, branch, base).await.map_err(pdt_git::GitError::Command),
            None => {
                let message = format!("Merge {base} into {branch}");
                let (repo, b, br) = (self.repo.clone(), base.clone(), branch.clone());
                // `base` into `branch`: in the attempt's worktree, which has the branch checked out (it must be clean).
                tokio::task::spawn_blocking(move || pdt_git::merge_local(&repo, &b, &br, &message, false))
                    .await
                    .map_err(failed)?
            }
        };
        let note = match merged {
            Ok(pdt_git::MergeOutcome::Merged { .. }) => format!(
                "`{base}` on the remote `{remote}` had moved on (to {}), so {SHORT_NAME} merged it into the branch; CI \
                 runs again before change request #{} merges.",
                short_sha(&tip),
                change.number
            ),
            Ok(pdt_git::MergeOutcome::Nothing) => return Ok(()),
            // The next read finds the conflict and tells the agent, as for any conflict with the base.
            Ok(pdt_git::MergeOutcome::Conflict { .. }) => format!(
                "`{base}` on the remote `{remote}` had moved on (to {}) and conflicts with the branch: merge `{base}` \
                 in and resolve it; change request #{} then merges once CI passes.",
                short_sha(&tip),
                change.number
            ),
            Ok(pdt_git::MergeOutcome::BaseDirty { checkout }) => {
                let text = format!(
                    "`{base}` on the remote `{remote}` moved on, and {SHORT_NAME} could not merge it into {branch}: \
                     the worktree of `{branch}` has uncommitted changes. Commit them (or merge `{base}` in), then \
                     Merge again."
                );
                let cause = format!("uncommitted changes in {}", checkout.display());
                let title = "Could not catch up with the remote";
                self.give_up(attempt, change, "worktree-dirty", title, text, &cause).await;
                return Ok(());
            }
            Err(e) => {
                let text = format!(
                    "`{base}` on the remote `{remote}` moved on, and {SHORT_NAME} could not merge it into {branch}: {}",
                    git_text(&e)
                );
                let title = "Could not catch up with the remote";
                self.give_up(attempt, change, "merge-failed", title, text, &e.to_string()).await;
                return Ok(());
            }
        };
        if let Err(e) = self.store.add_comment_by(&attempt.ticket_id, &note, Actor::System, None, now_ms()).await {
            tracing::warn!(ticket = %attempt.ticket_key, error = %e, "could not note catching up with the remote");
        }
        // Read the attempt again at once: CI starts on the new head.
        let _ = self.ci.ended.send((self.project_id.clone(), branch.clone()));
        Ok(())
    }

    /// Stops trying to merge `change` (it waits for the next Merge) and tells the user in the Inbox, once per head and
    /// `key`. It closes once the attempt ends. `text` carries only a short form of git's output; `cause`, the full
    /// error, goes to the log.
    async fn give_up(
        &self,
        attempt: &AttemptInfo,
        change: &LocalChange,
        key: &str,
        title: &str,
        text: String,
        cause: &str,
    ) {
        tracing::warn!(ticket = %attempt.ticket_key, number = change.number, %key, %text, %cause,
            "a local merge needs the user");
        self.ci.recoveries().remove(&change.id);
        if let Err(e) = self.store.set_local_change_auto_merge(change.id, false).await {
            tracing::warn!(ticket = %attempt.ticket_key, error = %e, "could not stop a local merge");
        }
        let title = format!("{title}: change request #{}", change.number);
        let body = serde_json::json!({"notice": null, "key": key, "text": text});
        let item = crate::inbox::new_item(InboxKind::Notice, InboxGroup::Notice, title, body)
            .project(attempt.project_id.clone())
            .ticket(attempt.ticket_id.clone())
            .attempt(attempt.attempt.id.clone());
        let dedupe = format!("local-push:{}:{}:{key}", attempt.attempt.id, change.head_sha);
        match self.store.add_inbox_item_once(&item, &dedupe).await {
            Ok(_) => crate::notifications::kick(&self.st),
            Err(e) => tracing::warn!(ticket = %attempt.ticket_key, error = %e, "could not put a notice in the Inbox"),
        }
    }

    async fn stepped(&self, change: LocalChange, mergeable: Mergeable) -> Stepped {
        let newest = self.store.local_ci_runs(change.id).await.ok().and_then(|r| r.last().map(|r| r.id));
        Stepped { url: newest.map(|id| log_url(self.port, id)).unwrap_or_default(), change, mergeable }
    }

    /// Whether the user approved the CI command; when not, the Inbox says CI waits on them.
    async fn approved(&self, change: &LocalChange, command: &str) -> Result<bool, ForgeError> {
        let repo = self.repo.to_string_lossy();
        let commands = vec![pdt_core::command_trust::of_ci(command)];
        let left = crate::command_trust::untrusted(&self.st, &self.project_id, &repo, commands)
            .await
            .map_err(|e| failed(e.message()))?;
        if left.is_empty() {
            return Ok(true);
        }
        let what = format!("CI for change request #{}", change.number);
        crate::command_trust::notify(&self.st, &self.project_id, &left, &what).await;
        Ok(false)
    }

    /// Cancels the change request's queued CI runs.
    async fn cancel_queued(&self, change: &LocalChange) -> Result<(), ForgeError> {
        let runs = self.store.local_ci_runs(change.id).await.map_err(store_failed)?;
        for r in runs.iter().filter(|r| r.state == CiState::Queued) {
            self.store.finish_local_ci_run(r.id, CiState::Cancelled, None, now_ms()).await.map_err(store_failed)?;
        }
        Ok(())
    }

    /// CI on the change request's head: stops runs of older heads, starts one on the head unless it has one (a run
    /// this pdtd isn't running any more was cut short by a restart: it is cancelled and run again; a queued one, a
    /// re-run, starts). Its state.
    async fn run_ci(&self, change: &LocalChange, command: &str, at: CiAt) -> Result<Option<CiState>, ForgeError> {
        let runs = self.store.local_ci_runs(change.id).await.map_err(store_failed)?;
        let head = &change.head_sha;
        for r in runs.iter().filter(|r| r.state == CiState::Queued && &r.head_sha != head) {
            self.store.finish_local_ci_run(r.id, CiState::Cancelled, None, now_ms()).await.map_err(store_failed)?;
        }
        for r in runs.iter().filter(|r| r.state == CiState::Running) {
            let stop = self.ci.live().get(&r.id).cloned();
            match stop {
                Some(stop) if &r.head_sha != head => stop.newer_commit(),
                Some(_) => {}
                None => {
                    self.store
                        .finish_local_ci_run(r.id, CiState::Cancelled, None, now_ms())
                        .await
                        .map_err(store_failed)?;
                    // One a remote instance may still be running.
                    if let CiAt::Remote(i) = &at {
                        let (st, i, id) = (self.st.clone(), i.clone(), r.id);
                        self.rt.spawn(async move { crate::exec::stop_remote_ci(&st, &i, id).await });
                    }
                }
            }
        }
        let on_head = runs.iter().rfind(|r| &r.head_sha == head);
        // A run on the head that was cut short (a restart here or there, a remote start that failed) runs again.
        let queued = match on_head {
            Some(r) if self.ci.live().contains_key(&r.id) => return Ok(Some(r.state)),
            Some(r) if r.state == CiState::Queued => Some(r.id),
            Some(r) if r.state != CiState::Running && r.state != CiState::Cancelled => return Ok(Some(r.state)),
            _ => None,
        };
        let id = match queued {
            Some(id) if self.store.start_local_ci_run(id, command).await.map_err(store_failed)? => id,
            _ => self.store.add_local_ci_run(change.id, head, command, now_ms()).await.map_err(store_failed)?.id,
        };
        let stop = Arc::new(Stop::default());
        self.ci.live().insert(id, stop.clone());
        let log = log_path(&self.logs, id);
        match at {
            CiAt::Local(worktree) => {
                let job = CiProcess {
                    store: self.store.clone(),
                    ci: self.ci.clone(),
                    id,
                    command: command.to_string(),
                    dir: worktree,
                    log,
                    path: self.path.clone(),
                    branch: change.branch.clone(),
                    project_id: self.project_id.clone(),
                };
                self.rt.spawn(job.run(stop));
            }
            CiAt::Remote(instance) => {
                let job = RemoteCi {
                    st: self.st.clone(),
                    ci: self.ci.clone(),
                    instance: *instance,
                    id,
                    command: command.to_string(),
                    log,
                    branch: change.branch.clone(),
                    project_id: self.project_id.clone(),
                };
                self.rt.spawn(job.run(stop));
            }
        }
        Ok(Some(CiState::Running))
    }
}

/// `[push] remote` is one of the checkout's own remotes (PDT-648). Git reads a name it doesn't know as a path, so a
/// repository's config naming a folder (or a remote since removed) would push the user's work there.
fn known_remote(repo: &std::path::Path, remote: &str) -> Result<(), pdt_git::GitError> {
    match pdt_git::remote_url(repo, remote) {
        Some(_) => Ok(()),
        None => Err(pdt_git::GitError::Command(format!(
            "`{remote}` is not one of this repository's remotes (`git remote` lists them)"
        ))),
    }
}

/// Pushes `spec` to `remote`, once it is known to be one of the checkout's remotes.
fn push_to(repo: &std::path::Path, remote: &str, spec: &str) -> Result<pdt_git::PushOutcome, pdt_git::GitError> {
    known_remote(repo, remote)?;
    pdt_git::push(repo, remote, &[spec], pdt_git::BACKGROUND_REMOTE_TIMEOUT)
}

/// Fetches `remote`'s `base` and fast-forwards the local `base` to it; the remote's tip. Err when they diverged (the
/// local base has commits the remote lacks) or the local base can't move.
fn catch_up(repo: &std::path::Path, remote: &str, base: &str) -> Result<String, pdt_git::GitError> {
    use pdt_git::GitError::Command;
    known_remote(repo, remote)?;
    let tracking = format!("refs/remotes/{remote}/{base}");
    pdt_git::fetch_refspec(
        repo,
        remote,
        &format!("+refs/heads/{base}:{tracking}"),
        pdt_git::BACKGROUND_REMOTE_TIMEOUT,
    )?;
    let tip = pdt_git::rev_parse(repo, &tracking).ok_or_else(|| Command(format!("`{remote}` has no `{base}`")))?;
    let old =
        pdt_git::rev_parse(repo, &format!("refs/heads/{base}")).ok_or_else(|| Command(format!("no local `{base}`")))?;
    if old == tip || pdt_git::is_ancestor(repo, &tip, &old) {
        return Ok(tip);
    }
    if !pdt_git::is_ancestor(repo, &old, &tip) {
        return Err(Command(format!(
            "the local `{base}` and `{remote}/{base}` have diverged (each has commits the other lacks)"
        )));
    }
    pdt_git::advance_branch(repo, base, &old, &tip)?;
    Ok(tip)
}

/// What a notice says of `e`: the failing line of git's output without its folders (the log keeps all of it), not
/// the `git command failed:` wrapper.
fn git_text(e: &pdt_git::GitError) -> String {
    match e {
        pdt_git::GitError::Command(said) => short_text(said),
        _ => short_text(&e.to_string()),
    }
}

/// Merges `base` into `branch` in the remote attempt's worktree on `i` (`attempt.update_base` there).
async fn merge_base_there(
    st: &AppState,
    i: &RemoteInstance,
    branch: &str,
    base: &str,
) -> Result<pdt_git::MergeOutcome, String> {
    let (port, output) = crate::exec::update_base(st, i, branch, base, false).await?;
    Ok(match port.as_str() {
        "updated" => pdt_git::MergeOutcome::Merged { commit: String::new() },
        "current" => pdt_git::MergeOutcome::Nothing,
        "conflict" => {
            let files = output["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(String::from);
            pdt_git::MergeOutcome::Conflict { files: files.collect() }
        }
        _ => return Err(output["reason"].as_str().unwrap_or("the update was skipped").to_string()),
    })
}

/// Appends `text` to a CI run's log.
async fn note(log: &std::path::Path, text: &str) {
    use tokio::io::AsyncWriteExt;
    let file = tokio::fs::OpenOptions::new().create(true).append(true).open(log).await;
    if let Err(e) = match file {
        Ok(mut f) => f.write_all(text.as_bytes()).await,
        Err(e) => Err(e),
    } {
        tracing::warn!(log = %log.display(), error = %e, "could not write to a local CI log");
    }
}

/// One CI run going on in a remote attempt's worktree on its instance (PDT-730).
struct RemoteCi {
    st: AppState,
    ci: Arc<LocalCiState>,
    instance: RemoteInstance,
    id: i64,
    command: String,
    log: PathBuf,
    branch: String,
    project_id: String,
}

impl RemoteCi {
    async fn run(self, stop: Arc<Stop>) {
        let (state, code, ran) = self.execute(&stop).await;
        if let Err(e) = self.st.store.finish_local_ci_run(self.id, state, code, now_ms()).await {
            tracing::warn!(run = self.id, error = %e, "could not record the end of a local CI run");
        }
        self.ci.live().remove(&self.id);
        // One that never started there runs again at the next read, not at once.
        if ran {
            let _ = self.ci.ended.send((self.project_id.clone(), self.branch.clone()));
        }
    }

    /// Runs the command there, its output in the log: how it ended, and whether it started.
    async fn execute(&self, stop: &Stop) -> (CiState, Option<i64>, bool) {
        let name = &self.instance.name;
        if let Some(dir) = self.log.parent()
            && let Err(e) = tokio::fs::create_dir_all(dir).await
        {
            tracing::warn!(run = self.id, error = %e, "could not create a local CI log");
        }
        let _ = tokio::fs::remove_file(&self.log).await;
        note(&self.log, &format!("$ {}\n({SHORT_NAME} runs it on {name})\n\n", self.command)).await;
        let started = crate::exec::start_remote_ci(
            &self.st,
            &self.instance,
            self.id,
            &self.branch,
            &self.command,
            self.log.clone(),
        )
        .await;
        let ended = match started {
            Ok(rx) => rx,
            Err(why) => {
                note(&self.log, &format!("\n{SHORT_NAME}: could not start it on {name}: {why}\n")).await;
                return (CiState::Cancelled, None, false);
            }
        };
        tokio::select! {
            e = ended => match e {
                Ok(e) => {
                    if e.state != CiState::Passed {
                        let why = match (e.code, e.why) {
                            (Some(c), _) => format!("the command exited with {c}"),
                            (None, Some(why)) => why,
                            (None, None) => "it stopped".into(),
                        };
                        note(&self.log, &format!("\n{SHORT_NAME}: {why}\n")).await;
                    }
                    (e.state, e.code, true)
                }
                // Stopped from here meanwhile.
                Err(_) => (CiState::Cancelled, None, true),
            },
            _ = stop.notify.notified() => {
                crate::exec::stop_remote_ci(&self.st, &self.instance, self.id).await;
                let (state, why) = stop.ended();
                note(&self.log, &format!("\n{SHORT_NAME}: {why}\n")).await;
                (state, None, true)
            }
            _ = tokio::time::sleep(CI_LIMIT) => {
                crate::exec::stop_remote_ci(&self.st, &self.instance, self.id).await;
                note(&self.log, &format!("\n{SHORT_NAME}: stopped after {} minutes\n", CI_LIMIT.as_secs() / 60)).await;
                (CiState::Failed, None, true)
            }
        }
    }
}

/// One CI run going on.
struct CiProcess {
    store: Store,
    ci: Arc<LocalCiState>,
    id: i64,
    command: String,
    dir: PathBuf,
    log: PathBuf,
    path: Option<String>,
    branch: String,
    project_id: String,
}

impl CiProcess {
    async fn run(self, stop: Arc<Stop>) {
        let (state, code) = self.execute(&stop).await;
        if let Err(e) = self.store.finish_local_ci_run(self.id, state, code, now_ms()).await {
            tracing::warn!(run = self.id, error = %e, "could not record the end of a local CI run");
        }
        self.ci.live().remove(&self.id);
        let _ = self.ci.ended.send((self.project_id.clone(), self.branch.clone()));
    }

    /// Runs the command with its output in the log; how it ended.
    async fn execute(&self, stop: &Stop) -> (CiState, Option<i64>) {
        use std::io::Write;
        // The log's folder and file are made on the blocking pool, like the process itself.
        let (folder, file, header) =
            (self.log.parent().unwrap_or(&self.dir).to_path_buf(), self.log.clone(), format!("$ {}\n", self.command));
        let opened = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&folder)?;
            // Appended to, so it can be capped while the command writes to it.
            let mut log = log_file::create_append(&file)?;
            let _ = writeln!(log, "{header}");
            let (out, err) = (log.try_clone()?, log.try_clone()?);
            Ok::<_, std::io::Error>((log, out, err))
        })
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        let (mut log, out, err) = match opened {
            Ok(files) => files,
            Err(e) => {
                tracing::warn!(run = self.id, error = %e, "could not create a local CI log");
                return (CiState::Failed, None);
            }
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut c = tokio::process::Command::new("cmd");
            // As typed: `arg` would escape its quotes as `\"`, which cmd doesn't read (a quoted path then isn't
            // found). /S takes off only the outer quotes added here.
            c.args(["/D", "/S", "/C"]).raw_arg(format!("\"{}\"", self.command));
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(&self.command);
            c.process_group(0);
            c
        };
        cmd.current_dir(&self.dir)
            .env("CI", "true")
            .env("PDT_RUN_BRANCH", &self.branch)
            .stdin(std::process::Stdio::null())
            .stdout(out)
            .stderr(err)
            .kill_on_drop(true);
        if let Some(p) = &self.path {
            cmd.env("PATH", p);
        }
        let mut child = match pdt_agents::launch::spawn_child(cmd).await {
            Ok(c) => c,
            Err(e) => {
                let _ = writeln!(log, "could not run the command: {e}");
                return (CiState::Failed, None);
            }
        };
        let mut guard = crate::workflow::nodes::command::TreeGuard(child.id());
        let (wait, stopped, limit) = (child.wait(), stop.notify.notified(), tokio::time::sleep(CI_LIMIT));
        tokio::pin!(wait, stopped, limit);
        let mut cap = tokio::time::interval(CAP_EVERY);
        loop {
            tokio::select! {
                status = &mut wait => {
                    guard.0 = None;
                    return match status {
                        Ok(s) if s.success() => (CiState::Passed, s.code().map(i64::from)),
                        Ok(s) => {
                            let _ = writeln!(log, "\n{SHORT_NAME}: the command exited with {}", s.code().map_or("a signal".into(), |c| c.to_string()));
                            (CiState::Failed, s.code().map(i64::from))
                        }
                        Err(e) => {
                            let _ = writeln!(log, "\n{SHORT_NAME}: {e}");
                            (CiState::Failed, None)
                        }
                    };
                }
                _ = &mut stopped => {
                    end_tree(&mut guard).await;
                    let (state, why) = stop.ended();
                    let _ = writeln!(log, "\n{SHORT_NAME}: {why}");
                    return (state, None);
                }
                _ = &mut limit => {
                    end_tree(&mut guard).await;
                    let _ = writeln!(log, "\n{SHORT_NAME}: stopped after {} minutes", CI_LIMIT.as_secs() / 60);
                    return (CiState::Failed, None);
                }
                _ = cap.tick() => {
                    let path = self.log.clone();
                    if let Ok(Err(e)) = tokio::task::spawn_blocking(move || log_file::keep_tail(&path, LOG_CAP)).await {
                        tracing::warn!(run = self.id, error = %e, "could not cap a local CI log");
                    }
                }
            }
        }
    }
}

/// Ends a CI command's process tree before its run ends, while the command is still a child of this process (its
/// handle open, not yet killed on drop): on Windows `taskkill /T` then finds everything it started, and the command's
/// id isn't free for the next run's to take and be ended in its place (PDT-930).
async fn end_tree(guard: &mut crate::workflow::nodes::command::TreeGuard) {
    if let Some(pid) = guard.0.take() {
        let _ = tokio::task::spawn_blocking(move || pdt_agents::proc::kill_group_now(pid)).await;
    }
}

impl Forge for LocalForge {
    fn name(&self) -> &'static str {
        "the local forge"
    }

    fn capabilities(&self) -> Capabilities {
        // PDT holds the merge until CI passes, as a forge's required checks would.
        Capabilities { merge_queue: false, required_checks: true, issues: false, reviews: false, releases: false }
    }

    fn agent_notes(&self) -> ForgeNotes {
        let api = format!("http://127.0.0.1:{}/api", self.port);
        if let Some(push) = &self.push {
            let ci = match &self.command {
                Some(c) => format!(
                    " runs its CI (`{c}`) in this worktree on each new commit (a run's log is at `GET {api}/local-ci/runs/<id>/log`; `POST {api}/local-ci/runs/<id>/rerun` runs a flaky one again, but not one the user stopped unless they ask) and, once it passes,"
                ),
                None => String::new(),
            };
            let ci = format!(
                "Commit on `{{branch}}`; don't push, and don't push the base. {SHORT_NAME}{ci} merges the branch into \
                 its base itself and pushes the base to the remote `{}`.",
                push.remote
            );
            return ForgeNotes { ci: Some(ci), reply: None, watch: None };
        }
        let ci = match &self.command {
            Some(c) => format!(
                "This project has no remote: commit on `{{branch}}`, don't push. {SHORT_NAME} runs its CI (`{c}`) in \
                 this worktree on each new commit and merges the branch into its base itself once CI passes; a run's \
                 log is at `GET {api}/local-ci/runs/<id>/log`, and `POST {api}/local-ci/runs/<id>/rerun` runs a \
                 flaky one again (not one the user stopped, unless they ask)."
            ),
            None => format!(
                "This project has no remote: commit on `{{branch}}`, don't push. {SHORT_NAME} merges the branch into \
                 its base itself."
            ),
        };
        ForgeNotes { ci: Some(ci), reply: None, watch: None }
    }

    fn change_request(&self, _repo: &str, branch: &str) -> Result<Option<ChangeRequest>, ForgeError> {
        let Some(s) = self.block(self.step(branch))? else { return Ok(None) };
        let c = s.change;
        Ok(Some(ChangeRequest {
            number: c.number,
            url: s.url,
            title: c.title,
            state: c.state,
            draft: false,
            head_sha: c.head_sha,
            base_branch: c.base_branch,
            mergeable: s.mergeable,
            behind: false,
            auto_merge: c.auto_merge,
            in_merge_queue: false,
            queue_position: None,
            queue_removal: None,
            created_at: Some(c.created_at),
        }))
    }

    fn merge_settings(&self, _repo: &str, _base: &str) -> Result<MergeSettings, ForgeError> {
        Ok(MergeSettings { squash: false, merge: true, rebase: false, queue: false, auto_merge: true })
    }

    /// Sets the change request to merge once CI passes; one whose CI passed merges now.
    fn merge(&self, _repo: &str, number: u32, _strategy: Option<MergeStrategy>) -> Result<(), ForgeError> {
        self.block(async {
            let c = self.store.local_change(&self.project_id, number).await.map_err(store_failed)?;
            let c = c.filter(|c| c.state == PrState::Open);
            let c = c.ok_or_else(|| ForgeError::Failed(format!("change request #{number} is not open")))?;
            self.store.set_local_change_auto_merge(c.id, true).await.map_err(store_failed)?;
            self.step(&c.branch).await.map(|_| ())
        })
    }
}

/// The local forge's CI (PDT-242): the runs of the `[ci]` command on a branch's change request, which the local forge
/// starts as it moves the change request on. Each run has one job, the command, whose log is PDT's.
pub(crate) struct LocalCi {
    st: AppState,
    store: Store,
    rt: tokio::runtime::Handle,
    project_id: String,
    logs: PathBuf,
    port: u16,
}

impl LocalCi {
    pub(crate) fn new(st: &AppState, project_id: &str) -> Self {
        LocalCi {
            st: st.clone(),
            store: st.store.clone(),
            rt: tokio::runtime::Handle::current(),
            project_id: project_id.to_string(),
            logs: st.data_dir.join("local-ci"),
            port: st.listen_port,
        }
    }

    fn block<T>(&self, f: impl Future<Output = Result<T, ForgeError>>) -> Result<T, ForgeError> {
        self.rt.block_on(f)
    }
}

impl CiProvider for LocalCi {
    fn id(&self) -> &str {
        LOCAL_CI
    }

    fn label(&self) -> &str {
        "Local CI"
    }

    fn capabilities(&self) -> CiCapabilities {
        CiCapabilities { logs: true, retry: true, ..CiCapabilities::NONE }
    }

    /// It is the project's `[ci]` command: there when there is one.
    fn config_paths(&self) -> CiConfig {
        CiConfig::Known(true)
    }

    fn runs(&self, _repo: &str, branch: &str, _sha: Option<&str>) -> Result<Vec<CiRun>, ForgeError> {
        self.block(async {
            let Some(c) = self.store.local_change_for_branch(&self.project_id, branch).await.map_err(store_failed)?
            else {
                return Ok(vec![]);
            };
            let runs = self.store.local_ci_runs(c.id).await.map_err(store_failed)?;
            Ok(runs
                .into_iter()
                .map(|r| CiRun {
                    provider: LOCAL_CI.into(),
                    id: r.id.to_string(),
                    attempt: 1,
                    name: "ci".into(),
                    state: r.state,
                    url: log_url(self.port, r.id),
                    head_sha: r.head_sha,
                    branch: branch.to_string(),
                    // Ordered as text: fixed width.
                    created_at: format!("{:020}", r.created_at),
                    // One the user stopped has no failed job (PDT-960).
                    failed_jobs: if r.state == CiState::Failed && !r.stopped_by_user {
                        vec![r.command]
                    } else {
                        vec![]
                    },
                    stopped_by_user: r.state == CiState::Failed && r.stopped_by_user,
                    started_at: String::new(),
                })
                .collect())
        })
    }

    fn jobs(&self, _repo: &str, run: &CiRun) -> Result<Vec<CiJob>, ForgeError> {
        let Ok(id) = run.id.parse::<i64>() else { return Ok(vec![]) };
        let found = self.block(async { self.store.local_ci_run(id).await.map_err(store_failed) })?;
        Ok(found
            .map(|r| {
                vec![CiJob {
                    id: r.id.to_string(),
                    name: r.command,
                    state: r.state,
                    url: log_url(self.port, r.id),
                    key: None,
                    retryable: true,
                }]
            })
            .unwrap_or_default())
    }

    fn job_log_tail(&self, _repo: &str, _run: &CiRun, job: &CiJob, lines: usize) -> Result<String, ForgeError> {
        let id = job.id.parse::<i64>().map_err(|_| ForgeError::Failed(format!("{} is not a local CI run", job.id)))?;
        // Read from the end: only the last lines are wanted.
        match log_file::tail_lines(&log_path(&self.logs, id), lines) {
            Ok((last, more)) => {
                let tail = pdt_forge::ci::log_tail(&last.join("\n"), lines, |l| l);
                Ok(if more { format!("… (earlier lines)\n{tail}") } else { tail })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(missing_log(job.state)),
            Err(e) => Err(failed(e)),
        }
    }

    /// Runs CI on the head again ([`rerun_run`]): the run has one job, so `failed_only` changes nothing.
    fn retry(&self, _repo: &str, run: &CiRun, _failed_only: bool) -> Result<(), ForgeError> {
        let id = run.id.parse::<i64>().map_err(|_| ForgeError::Failed(format!("{} is not a local CI run", run.id)))?;
        self.block(async {
            rerun_run(&self.st, id).await.map(|_| ()).map_err(|e| ForgeError::Failed(e.message().into()))
        })
    }
}

/// Reads again at once the attempt whose local CI run just ended (its CI news, and a merge waiting for it), then
/// checks it for the merge. pdtd runs it for its lifetime, as the `local CI` loop: each ended run is handled in its
/// own task, so a panic ends only that one (PDT-657).
pub async fn run_local_ci_watch(st: AppState) {
    let Some(ended) = st.local_ci.ended_rx.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    crate::loops::run_on(st, "local CI", LOCAL_CI_HEARTBEAT, ended, |st, (project, branch)| async move {
        let attempts = st.store.list_active_attempts().await.unwrap_or_default();
        if let Some(info) = attempts.into_iter().find(|a| a.project_id == project && a.attempt.branch == branch) {
            crate::github::refresh_attempt(&st, &info).await;
            crate::start::end_if_merged(&st, &info).await;
        }
    })
    .await;
}

/// How often the local CI watch records a pass while no run ends.
const LOCAL_CI_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(60);

/// `GET /api/local-ci/runs/{id}/log`: a local CI run's output so far, as text.
pub(crate) async fn run_log(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let run = st.store.local_ci_run(id).await?.or_404("CI run")?;
    let path = log_path(&st.data_dir.join("local-ci"), id);
    // A log is capped while its command runs; one from before the cap is read from the end to the same size.
    let read = tokio::task::spawn_blocking(move || log_file::tail_bytes(&path, LOG_CAP)).await;
    let text = match read.unwrap_or_else(|e| Err(std::io::Error::other(e))) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing_log(run.state),
        Err(e) => return Err(ApiError::from(e)),
    };
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text))
}

/// Wakes the local CI watch for the change request of run `id`: it reads the attempt again at once.
async fn wake(store: &Store, ci: &LocalCiState, change_id: i64) {
    if let Ok(Some(c)) = store.local_change_by_id(change_id).await {
        let _ = ci.ended.send((c.project_id, c.branch));
    }
}

/// Stops CI run `id` (PDT-921): it fails, its log saying the user stopped it, so it doesn't merge and isn't started
/// again until Re-run. A queued run (or one a restart cut short) ends without running. It is marked stopped by the
/// user, so the agent isn't told to fix it (PDT-960).
async fn stop_run(store: &Store, ci: &LocalCiState, logs: &std::path::Path, id: i64) -> Result<(), ApiError> {
    let run = store.local_ci_run(id).await?.or_404("CI run")?;
    // `step` keeps a read from starting a queued run meanwhile.
    let step = ci.step.lock().await;
    let live = ci.live().get(&id).cloned();
    if let Some(stop) = live {
        // Marked first, so no read sees it failed as a failure to fix (PDT-960). It ends (and wakes the watch) as its
        // process stops.
        store.set_local_ci_run_stopped_by_user(id).await?;
        stop.by_user();
        return Ok(());
    }
    if !store.stop_local_ci_run(id, now_ms()).await? {
        return Err(ApiError::conflict(codes::ALREADY_FINISHED, format!("CI run {id} has already ended")));
    }
    drop(step);
    note(&log_path(logs, id), &format!("\n{SHORT_NAME}: stopped by the user\n")).await;
    wake(store, ci, run.change_id).await;
    Ok(())
}

/// Runs CI again on the head of run `id`'s change request (PDT-921): a run queued with its command, which the local
/// forge starts as it reads the change request (at once: the watch is woken). Only for the change request's head, not
/// while CI runs there, and only when it can start: the project has a `[ci]` command and the attempt a worktree
/// (PDT-960; else the run would wait queued for good).
async fn rerun_run(st: &AppState, id: i64) -> Result<LocalCiRun, ApiError> {
    let (store, ci) = (&st.store, &st.local_ci);
    let run = store.local_ci_run(id).await?.or_404("CI run")?;
    let change = store.local_change_by_id(run.change_id).await?.or_404("change request")?;
    if change.state != PrState::Open {
        return Err(ApiError::conflict(codes::CHANGE_CLOSED, format!("change request #{} is not open", change.number)));
    }
    let head = &change.head_sha;
    if &run.head_sha != head {
        return Err(ApiError::conflict(
            codes::NOT_HEAD,
            format!(
                "CI run {id} is of an older commit ({}): CI runs on the head, {}",
                short_sha(&run.head_sha),
                short_sha(head)
            ),
        ));
    }
    let attempts = store.list_active_attempts().await?;
    let attempt = attempts.iter().find(|a| a.project_id == change.project_id && a.attempt.branch == change.branch);
    let Some(attempt) = attempt else {
        return Err(ApiError::conflict(
            codes::WORKTREE_MISSING,
            format!("{} has no active attempt: CI has no worktree to run in", change.branch),
        ));
    };
    // A remote attempt's worktree is on its instance; one here must still be there.
    let worktree = attempt.instance_id.is_some()
        || attempt.worktree_path.as_deref().is_some_and(|w| std::path::Path::new(w).is_dir());
    if !worktree {
        return Err(ApiError::conflict(
            codes::WORKTREE_MISSING,
            format!("the worktree of {} is gone: CI has nowhere to run", change.branch),
        ));
    }
    let config = crate::forge::run_config(st, &change.project_id, &attempt.repo_path).await;
    if config.and_then(|c| c.ci).is_none() {
        return Err(ApiError::conflict(
            codes::NO_CI_COMMAND,
            "the project has no CI command (`[ci]` in .pdt/project.toml): there is nothing to run",
        ));
    }
    let step = ci.step.lock().await;
    let runs = store.local_ci_runs(change.id).await?;
    if let Some(r) = runs.iter().rfind(|r| &r.head_sha == head)
        && matches!(r.state, CiState::Running | CiState::Queued)
    {
        return Err(ApiError::conflict(
            codes::ALREADY_RUNNING,
            format!("CI on {} is running: stop it first", short_sha(head)),
        ));
    }
    let queued = store.queue_local_ci_run(change.id, head, &run.command, now_ms()).await?;
    drop(step);
    let _ = ci.ended.send((change.project_id, change.branch));
    Ok(queued)
}

/// `POST /api/local-ci/runs/{id}/stop`: stops a running or queued CI run ([`stop_run`]).
pub(crate) async fn stop(State(st): State<AppState>, ApiPath(id): ApiPath<i64>) -> Result<StatusCode, ApiError> {
    stop_run(&st.store, &st.local_ci, &st.data_dir.join("local-ci"), id).await?;
    forget_inbox_ci(&st.store, id).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/local-ci/runs/{id}/rerun`: runs CI again on the head ([`rerun_run`]).
pub(crate) async fn rerun(State(st): State<AppState>, ApiPath(id): ApiPath<i64>) -> Result<StatusCode, ApiError> {
    rerun_run(&st, id).await?;
    forget_inbox_ci(&st.store, id).await;
    Ok(StatusCode::NO_CONTENT)
}

/// After a Stop or Re-run of run `id`: the Inbox reads its branch's CI again rather than a kept read (PDT-949).
async fn forget_inbox_ci(store: &Store, id: i64) {
    let Ok(Some(run)) = store.local_ci_run(id).await else { return };
    if let Ok(Some(c)) = store.local_change_by_id(run.change_id).await {
        crate::inbox_ci::forget(&c.branch);
    }
}

/// How many CI logs each change request keeps (its newest runs').
const LOGS_KEPT_PER_CHANGE: u32 = 5;

/// Deletes the CI logs no longer kept (PDT-855): each change request keeps its newest runs' logs
/// ([`LOGS_KEPT_PER_CHANGE`]) until 30 days after they ended; a run gone with its project takes its log with it.
/// pdtd's housekeeping runs it every minute, and removing a project at once.
pub async fn prune_local_ci_logs(st: &AppState) {
    let dir = st.data_dir.join("local-ci");
    let listed = dir.clone();
    // Listed before the runs are read: a run's row is written before its log, so a new log's run is always seen.
    let logs: Vec<(i64, PathBuf)> = tokio::task::spawn_blocking(move || {
        std::fs::read_dir(&listed)
            .map(|r| {
                r.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        Some((name.strip_suffix(".log")?.parse().ok()?, e.path()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    if logs.is_empty() {
        return;
    }
    let kept = match st.store.kept_local_ci_logs(LOGS_KEPT_PER_CHANGE, now_ms() - pdt_store::EVENT_RETENTION_MS).await {
        Ok(k) => k,
        Err(e) => return tracing::warn!(error = %e, "could not read which local CI logs to keep"),
    };
    let gone: Vec<PathBuf> = logs.into_iter().filter(|(id, _)| !kept.contains(id)).map(|(_, p)| p).collect();
    let _ = tokio::task::spawn_blocking(move || {
        for path in gone {
            if let Err(e) = std::fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(log = %path.display(), error = %e, "could not remove an old local CI log");
            }
        }
    })
    .await;
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/local-ci/runs/{id}/log", get(run_log))
        .route("/local-ci/runs/{id}/stop", post(stop))
        .route("/local-ci/runs/{id}/rerun", post(rerun))
}

#[cfg(test)]
mod tests {
    use super::git_text;
    use pdt_git::GitError;

    #[test]
    fn a_notice_has_gits_failing_line_without_the_wrapper_or_folders() {
        let one =
            GitError::Command("fatal: unable to access 'https://example.com/r.git/': Could not resolve host".into());
        assert_eq!(git_text(&one), "unable to access 'https://example.com/r.git/': Could not resolve host");
        let many = GitError::Command("hint: x\nerror: cannot lock ref in /home/me/p/.git/refs/heads/main\n".into());
        assert_eq!(git_text(&many), "cannot lock ref in main");
        assert_eq!(git_text(&GitError::GitMissing), "git is not installed or not on PATH");
    }
}
