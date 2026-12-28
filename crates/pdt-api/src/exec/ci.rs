//! The local forge's CI on a remote instance (PDT-730). A remote attempt's `[ci]` command runs in its worktree there,
//! driven as a test is ([`super::runs`]: `/link/exec/run/start` and `/run/stop`, its reports with the sessions'
//! events) under the run id `local-ci-<id>`. The owner keeps no run row for it: its output goes to the local CI run's
//! log and its end to the local forge, which records it ([`start`] hands back where it arrives).

use super::owner::{call, ensure_poller};
use super::runs::{RunOut, START_PATH, STOP_PATH, StartReq, Started, WireRunEvent};
use crate::link::PeerError;
use crate::routes::{AppState, now_ms};
use base64::Engine;
use pdt_agents::log_file;
use pdt_core::link::RemoteInstance;
use pdt_core::pr::CiState;
use pdt_core::run::{RunKind, RunState};
use pdt_core::runconfig::RunDef;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

const PREFIX: &str = "local-ci-";
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// How a remote CI run ended.
#[derive(Debug)]
pub(crate) struct Ended {
    pub state: CiState,
    pub code: Option<i64>,
    /// Why, when it didn't pass (the remote's reason, or that it stopped running it).
    pub why: Option<String>,
}

/// A remote CI run going on.
struct Watched {
    link_id: String,
    proc: String,
    log: PathBuf,
    /// When its start came back (ms; `i64::MAX` while it is being started).
    started_at: i64,
    done: tokio::sync::oneshot::Sender<Ended>,
}

/// The owner's remote CI runs going on, by their run id there.
#[derive(Default)]
pub(super) struct CiSide(Mutex<HashMap<String, Watched>>);

impl CiSide {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Watched>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn run_id(id: i64) -> String {
    format!("{PREFIX}{id}")
}

pub(super) fn is_ci(run_id: &str) -> bool {
    run_id.starts_with(PREFIX)
}

/// Whether `run_id`, from the owner, is one it makes: a UUID, or a CI run's `local-ci-<n>`. It names this instance's
/// files for the run (`runs/scripts/<run id>`, its logs), so anything else could lead outside them.
pub(super) fn valid_run_id(run_id: &str) -> bool {
    uuid::Uuid::try_parse(run_id).is_ok()
        || run_id.strip_prefix(PREFIX).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// How many remote CI runs go on on the instance on `link_id` (its poller keeps reading while there are).
pub(super) fn active_on(st: &AppState, link_id: &str) -> usize {
    st.exec.ci.map().values().filter(|w| w.link_id == link_id).count()
}

/// Starts the local CI run `id`'s `command` in `branch`'s worktree on `i`, its output appended to `log`. Its end
/// arrives on the receiver; Err (why) when it couldn't be started.
pub(crate) async fn start(
    st: &AppState,
    i: &RemoteInstance,
    id: i64,
    branch: &str,
    command: &str,
    log: PathBuf,
) -> Result<tokio::sync::oneshot::Receiver<Ended>, String> {
    let (rid, proc) = (run_id(id), uuid::Uuid::now_v7().to_string());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let w = Watched { link_id: i.link_id.clone(), proc: proc.clone(), log, started_at: i64::MAX, done: tx };
    st.exec.ci.map().insert(rid.clone(), w);
    ensure_poller(st, &i.link_id);
    let def = RunDef {
        name: "CI".into(),
        setup: None,
        command: command.into(),
        web: false,
        data: false,
        detach: false,
        env: [("CI".to_string(), "true".to_string())].into(),
        os: vec![],
    };
    let req = StartReq {
        run_id: rid.clone(),
        proc,
        kind: RunKind::Test,
        branch: Some(branch.into()),
        run_branch: branch.into(),
        def,
    };
    match call::<Started>(st, i, START_PATH, &req, CALL_TIMEOUT).await {
        Ok(_) => {
            if let Some(w) = st.exec.ci.map().get_mut(&rid) {
                w.started_at = now_ms();
            }
            Ok(rx)
        }
        Err(e) => {
            st.exec.ci.map().remove(&rid);
            Err(e.into_api(&i.name).message().to_string())
        }
    }
}

/// Stops the local CI run `id` on `i` (one it doesn't run has stopped); its reports are ignored from now. A stop that
/// can't reach the instance is sent again in the background until it answers (PDT-960): the run is recorded stopped
/// here, so the command running on there would go on beside the next run. It is kept in the store until then, so a
/// restart here sends it again ([`resume_stops`], PDT-1028).
pub(crate) async fn stop(st: &AppState, i: &RemoteInstance, id: i64) {
    st.exec.ci.map().remove(&run_id(id));
    if send_stop(st, i, id, true).await {
        return;
    }
    let pending = PendingStop { link_id: i.link_id.clone(), id, until: now_ms() + as_ms(stop_retry_gaps().sum()) };
    if let Err(e) = st.store.put_host_value(&pending.key(), &serde_json::json!(pending)).await {
        tracing::warn!(run = id, error = %e, "could not keep a remote CI run's stop for after a restart");
    }
    retry_stop(st, i, pending, stop_retry_gaps().collect());
}

/// A remote CI run's stop its instance hasn't had yet, kept as a host value until it has or [`PendingStop::until`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingStop {
    link_id: String,
    id: i64,
    /// When to give up sending it (ms).
    until: i64,
}

const PENDING_PREFIX: &str = "exec.ci_stop.";

impl PendingStop {
    fn key(&self) -> String {
        format!("{PENDING_PREFIX}{}.{}", self.link_id, self.id)
    }
}

fn as_ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Sends `pending` to `i` in the background after each of `gaps` until it is delivered, then forgets it.
fn retry_stop(st: &AppState, i: &RemoteInstance, pending: PendingStop, gaps: Vec<Duration>) {
    let (st, i) = (st.clone(), i.clone());
    tokio::spawn(async move {
        let id = pending.id;
        if !until_delivered(|| send_stop(&st, &i, id, false), gaps).await {
            tracing::warn!(run = id, instance = %i.name, "gave up stopping a remote CI run: its instance never answered");
        }
        if let Err(e) = st.store.delete_host_value(&pending.key()).await {
            tracing::warn!(run = id, error = %e, "could not forget a remote CI run's stop");
        }
    });
}

/// At startup: sends again the stops of remote CI runs the last run of pdtd couldn't deliver, until they are or their
/// time is up. Those of instances that are gone, or past their time, are forgotten.
pub(super) async fn resume_stops(st: &AppState) {
    let keys = match st.store.host_keys_with_prefix(PENDING_PREFIX).await {
        Ok(k) => k,
        Err(e) => return tracing::warn!(error = %e, "could not read the remote CI runs' stops to send"),
    };
    let now = now_ms();
    for key in keys {
        let pending = match st.store.get_host_value(&key).await {
            Ok(v) => v.and_then(|v| serde_json::from_value::<PendingStop>(v).ok()),
            Err(e) => {
                tracing::warn!(error = %e, "could not read a remote CI run's stop to send");
                continue;
            }
        };
        let instance = match &pending {
            Some(p) if p.until > now => st.store.get_remote_instance(&p.link_id).await.ok().flatten(),
            _ => None,
        };
        match (pending, instance) {
            (Some(p), Some(i)) => {
                let left = Duration::from_millis(u64::try_from(p.until - now).unwrap_or(0));
                retry_stop(st, &i, p, resumed_gaps(left));
            }
            _ => {
                if let Err(e) = st.store.delete_host_value(&key).await {
                    tracing::warn!(error = %e, "could not forget a remote CI run's stop");
                }
            }
        }
    }
}

/// How long to wait before each try of a stop sent again after a restart, `left` before it is given up: at once, then
/// as [`stop_retry_gaps`], to at most `left` in all.
fn resumed_gaps(left: Duration) -> Vec<Duration> {
    let mut total = Duration::ZERO;
    std::iter::once(Duration::ZERO)
        .chain(stop_retry_gaps())
        .take_while(|g| {
            total += *g;
            total <= left
        })
        .collect()
}

/// How long to wait before each new try of an undelivered stop: soon at first, then every 5 minutes for about as long
/// as a CI run may take.
fn stop_retry_gaps() -> impl Iterator<Item = Duration> {
    [10, 30, 60, 120].into_iter().chain(std::iter::repeat_n(300, 24)).map(Duration::from_secs)
}

/// Sends `send` again after each of `gaps` until it is delivered; whether it was.
async fn until_delivered<F, Fut>(mut send: F, gaps: impl IntoIterator<Item = Duration>) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for gap in gaps {
        tokio::time::sleep(gap).await;
        if send().await {
            return true;
        }
    }
    false
}

/// Sends the stop of CI run `id` to `i`: whether the instance answered (an error it answers with is its own, and
/// sending again won't change it). `first`: the first try, whose failure is the one logged.
async fn send_stop(st: &AppState, i: &RemoteInstance, id: i64, first: bool) -> bool {
    let req = super::runs::RunReq { run_id: run_id(id) };
    match call::<serde_json::Value>(st, i, STOP_PATH, &req, CALL_TIMEOUT).await {
        Ok(_) => {
            if !first {
                tracing::info!(run = id, instance = %i.name, "stopped a remote CI run once its instance answered");
            }
            true
        }
        Err(e @ PeerError::Unreachable(_)) => {
            if first {
                tracing::warn!(run = id, instance = %i.name, error = %e.text(),
                    "could not reach a remote CI run's instance to stop it; trying again");
            }
            false
        }
        Err(e) => {
            tracing::warn!(run = id, instance = %i.name, error = %e.text(), "a remote instance refused to stop a CI run");
            true
        }
    }
}

fn ci_state(state: RunState) -> CiState {
    match state {
        RunState::Passed => CiState::Passed,
        RunState::Stopped => CiState::Cancelled,
        _ => CiState::Failed,
    }
}

/// Applies the remote CI runs' reports after `after` (the instance's [`is_ci`] ones): the highest number read.
pub(super) async fn apply(st: &AppState, i: &RemoteInstance, events: Vec<WireRunEvent>, after: i64) -> i64 {
    let mut last = after;
    for e in events {
        if e.seq <= after {
            continue;
        }
        last = last.max(e.seq);
        let log = match st.exec.ci.map().get(&e.run_id) {
            // Another start's, or another instance's.
            Some(w) if w.proc == e.proc && w.link_id == i.link_id => w.log.clone(),
            _ => continue,
        };
        match e.out {
            RunOut::State { .. } => {}
            RunOut::Output { data, .. } => {
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.as_bytes()) else { continue };
                if let Err(err) = super::runs::append(&log, &bytes).await {
                    tracing::warn!(run = %e.run_id, error = %err, "could not keep a remote CI run's output");
                }
                // Kept to the cap, as a CI run here is.
                let capped = tokio::task::spawn_blocking(move || log_file::keep_tail(&log, log_file::LOG_CAP)).await;
                if let Ok(Err(err)) = capped {
                    tracing::warn!(run = %e.run_id, error = %err, "could not cap a remote CI run's log");
                }
            }
            RunOut::Finished { state, code, error } => {
                if let Some(w) = st.exec.ci.map().remove(&e.run_id) {
                    let ended = Ended { state: ci_state(state), code: code.map(i64::from), why: error };
                    let _ = w.done.send(ended);
                }
            }
        }
    }
    last
}

/// The instance's CI runs it no longer drives, though no end came for them (it restarted): cancelled, so CI runs
/// again. Those started after the poll was sent (`sent_at`) may not have reached it yet.
pub(super) fn reconcile(st: &AppState, i: &RemoteInstance, alive: &[String], sent_at: i64) {
    let gone: Vec<Watched> = {
        let mut map = st.exec.ci.map();
        let ids: Vec<String> = map
            .iter()
            .filter(|(id, w)| w.link_id == i.link_id && w.started_at < sent_at && !alive.contains(id))
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| map.remove(id)).collect()
    };
    for w in gone {
        let why = Some(format!("{} no longer runs it (it restarted?)", i.name));
        let _ = w.done.send(Ended { state: CiState::Cancelled, code: None, why });
    }
}

/// The link `link_id` ended (its instance was removed or left): its CI runs are cancelled, saying `why`.
pub(super) fn end_link(st: &AppState, link_id: &str, why: &str) {
    let gone: Vec<Watched> = {
        let mut map = st.exec.ci.map();
        let ids: Vec<String> = map.iter().filter(|(_, w)| w.link_id == link_id).map(|(id, _)| id.clone()).collect();
        ids.iter().filter_map(|id| map.remove(id)).collect()
    };
    for w in gone {
        let _ = w.done.send(Ended { state: CiState::Cancelled, code: None, why: Some(why.to_string()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PDT-960: a stop the instance didn't get is sent again until it answers, for about as long as CI may run.
    #[tokio::test]
    async fn an_undelivered_stop_is_sent_again_until_it_is_delivered() {
        let tries = std::sync::atomic::AtomicU32::new(0);
        let send = || async {
            let n = tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            n == 3
        };
        assert!(until_delivered(send, [Duration::from_millis(1); 5]).await);
        assert_eq!(tries.load(std::sync::atomic::Ordering::SeqCst), 3, "it stops once delivered");
        tries.store(10, std::sync::atomic::Ordering::SeqCst);
        assert!(!until_delivered(send, [Duration::from_millis(1); 2]).await, "never delivered");
        let total: Duration = stop_retry_gaps().sum();
        assert!(total >= Duration::from_secs(2 * 60 * 60), "{total:?}");
    }

    /// PDT-1028: after a restart a kept stop is sent at once, then on the usual schedule, only for the time it had left.
    #[test]
    fn a_resumed_stop_is_sent_at_once_and_only_for_the_time_left() {
        let gaps = resumed_gaps(Duration::from_secs(100));
        assert_eq!(gaps, [0, 10, 30, 60].map(Duration::from_secs));
        assert_eq!(resumed_gaps(Duration::ZERO), [Duration::ZERO]);
        let all = resumed_gaps(Duration::from_secs(3 * 60 * 60));
        assert_eq!(all.len(), stop_retry_gaps().count() + 1);
    }

    #[test]
    fn a_run_id_from_the_owner_is_a_uuid_or_a_ci_runs() {
        assert!(valid_run_id(&uuid::Uuid::now_v7().to_string()));
        assert!(valid_run_id(&run_id(42)));
        for bad in ["", "r", "local-ci-", "local-ci-1\\..", "..\\..\\x", "../x", "C:\\x"] {
            assert!(!valid_run_id(bad), "{bad}");
        }
    }
}
