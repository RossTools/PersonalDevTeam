//! The executor (PDT-632): where an attempt's work runs. Local is everything else in pdt-api; remote is this module,
//! the commands an owner sends one of its remote instances over the project link and the reports that come back.
//!
//! - **Conversations.** The owner keeps every conversation's logic (its events in the store, activity, cards,
//!   approvals, workflows): a remote session's live process is a [`owner::RemoteLive`] in place of an adapter's, and
//!   the remote instance runs only the agent's adapter, numbering its outputs in a buffer the owner reads
//!   (`/link/exec/events`, a long poll), so a dropped link or a restarted owner loses nothing.
//! - **Agents' PDT tools.** The remote instance serves `/api/mcp` to its agents and passes each call, with the session's
//!   token, to the owner (`/link/exec/mcp`), retrying while the link is down: the owner answers it as its own.
//! - **Terminals** (PDT-633). A remote terminal session (an agent's TUI or a shell) is a PTY on the remote instance,
//!   under the owner's session id, in the remote project's checkout or one of its worktrees and nowhere else
//!   ([`terminals`] on the owner, `remote_pty` there). The remote keeps its scrollback while nobody watches; a browser's
//!   terminal on the owner is bridged to it (`/link/exec/pty/ws/{ticket}`, a one-time ticket the owner gets with a
//!   signed call), and its exit comes back with the events. Its agent's hooks are passed on to the owner
//!   (`/link/exec/activity`).
//! - **Git.** The remote instance keeps the project's checkout (cloned on first use) and its worktrees; the owner asks
//!   it to make and remove worktrees and to look at or update a branch.
//! - **Runs and tests** ([`runs`]). The owner keeps each run's row and decides (its configuration, approval, the
//!   system it runs on); the remote instance drives the process with `run_manager` and reports its state and output
//!   with the sessions' events. A web run's link is the remote instance's own (its `tailscale serve`, owner-checked).
//! - **Files, Changes and overlaps** (PDT-635, [`files`], [`review`]): one call per request, each run there by the
//!   functions a local one uses, in a folder the remote instance picks; Changes come whole and are kept on the owner
//!   until the diff changes.
//! - **The local forge** (PDT-730, [`git_sync`], [`ci`]): a project with no `origin` reaches the remote checkout as
//!   bundles of the owner's base; a remote attempt's branch comes back to the owner's checkout the same way, where the
//!   local forge opens its change request and merges it, and its CI runs there as a test does.
//! - **Secrets** (PDT-637, [`secrets`]): a remote session's `run_with_secrets` and `write_secret_file` run there, with
//!   the owner's values forwarded for that one call and the remote instance's own secrets for the project winning.
//!
//! Owner → remote calls are signed with the owner's key for the link and checked by `link::from_owner`; the remote's
//! with its key, checked by `link::from_remote`.

mod checkout;
mod ci;
mod files;
mod git_sync;
mod owner;
mod remote;
mod remote_pty;
mod review;
mod runs;
mod secrets;
mod terminals;

pub(crate) use checkout::{checkout_dir, has_checkout};
pub(crate) use ci::{start as start_remote_ci, stop as stop_remote_ci};
pub(crate) use files::{FilesOp, download, files};
pub(crate) use git_sync::pull_branch;
pub use git_sync::sweep_bundles;
pub use owner::resume_pollers;
pub(crate) use owner::{
    attempt_instance, branch_head, end_link, has_changes, instance as remote_instance, is_routed, joined_instance,
    make_worktree, open as open_remote, remove_worktree, update_base, worktree_instance,
};
pub use remote::RunningView;
pub(crate) use remote::{close_link, hosted_busy, is_relayed, relay_mcp, running_view};
pub(crate) use remote_pty::relay_activity;
pub(crate) use review::{changed_files, changes, file_sides, merge_check};
pub(crate) use runs::RemoteConfig;
pub(crate) use runs::{
    claim as claim_remote_run, config_file as remote_run_config, config_of as remote_run_config_of,
    launch as launch_remote_run, mirror_logs as remote_run_logs, relaunch as relaunch_remote_run,
    resume as resume_remote_run, run_ports as remote_run_ports, stop as stop_remote_run,
};
pub(crate) use secrets::{SecretOp, own_secret_names, remote_secrets, use_secrets};
pub(crate) use terminals::{
    bridge as bridge_pty, close as close_terminal, is_remote_terminal, open as open_terminal, write as write_terminal,
};

use pdt_agents::adapter::{AdapterOutput, AgentInfo};
use pdt_core::conversation::{
    AgentCapabilities, AgentEvent, Answer, BackgroundTask, Delivery, DeltaField, PermissionMode,
};
use pdt_core::host::CredentialPolicy;
use pdt_core::session::AgentKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The executor's paths, under `/api`.
pub(crate) const OPEN_PATH: &str = "/api/link/exec/open";
pub(crate) const SEND_PATH: &str = "/api/link/exec/send";
pub(crate) const ANSWER_PATH: &str = "/api/link/exec/answer";
pub(crate) const INTERRUPT_PATH: &str = "/api/link/exec/interrupt";
pub(crate) const SET_PATH: &str = "/api/link/exec/set";
pub(crate) const CLOSE_PATH: &str = "/api/link/exec/close";
pub(crate) const EVENTS_PATH: &str = "/api/link/exec/events";
pub(crate) const WORKTREE_PATH: &str = "/api/link/exec/worktree";
pub(crate) const REMOVE_WORKTREE_PATH: &str = "/api/link/exec/remove-worktree";
pub(crate) const GIT_PATH: &str = "/api/link/exec/git";
pub(crate) const MCP_PATH: &str = "/api/link/exec/mcp";
pub(crate) const FILES_PATH: &str = "/api/link/exec/files";
pub(crate) const DOWNLOAD_PATH: &str = "/api/link/exec/download";
pub(crate) const PTY_OPEN_PATH: &str = "/api/link/exec/pty/open";
pub(crate) const PTY_ATTACH_PATH: &str = "/api/link/exec/pty/attach";
pub(crate) const PTY_WRITE_PATH: &str = "/api/link/exec/pty/write";
/// The WebSocket a ticket from [`PTY_ATTACH_PATH`] opens: `<this>/<ticket>`.
pub(crate) const PTY_WS_PATH: &str = "/api/link/exec/pty/ws";
pub(crate) const ACTIVITY_PATH: &str = "/api/link/exec/activity";
pub(crate) const SECRETS_PATH: &str = "/api/link/exec/secrets";

/// The largest `/link/exec/send` body: the composer's most images at their largest, base64-encoded, plus the text
/// and the rest, which came in a local request of at most axum's default 2 MB.
const MAX_SEND_BODY: usize = {
    use pdt_core::conversation::composer::{MAX_IMAGE_BYTES, MAX_IMAGES};
    MAX_IMAGES * MAX_IMAGE_BYTES.div_ceil(3) * 4 + 2 * 1024 * 1024
};
/// The largest `/link/exec/mcp` body: the largest tool call PDT takes locally, as a JSON string (escaping makes a
/// byte at most six: `\u001f`), plus the token.
const MAX_MCP_BODY: usize = 6 * crate::mcp::MAX_BODY + 64 * 1024;

/// What the executor keeps in memory, on both ends.
#[derive(Default)]
pub struct ExecRuntime {
    owner: owner::OwnerSide,
    remote: remote::RemoteSide,
    /// The remote projects' checkouts here, on the remote end.
    checkouts: checkout::Checkouts,
    runs: runs::RunsSide,
    /// Remote attempts' local CI runs, on the owner.
    ci: ci::CiSide,
    /// Remote worktrees' Changes, kept on the owner.
    changes: review::ChangesCache,
}

impl ExecRuntime {
    /// How long the owner's long poll waits for events, and how long it waits after a failed one (tests shorten
    /// them).
    pub fn set_poll_timing(&self, wait: std::time::Duration, retry: std::time::Duration) {
        self.owner.set_timing(wait, retry);
    }

    /// How many links the owner reads events from now (tests check that one stops).
    pub fn pollers(&self) -> usize {
        self.owner.pollers()
    }

    /// Forgets the remote worktrees' Changes kept here (tests: reading without them).
    pub fn forget_changes(&self) {
        self.changes.forget();
    }
}

/// `/link/exec/open`: start (or attach to) a session's agent on the remote instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenReq {
    pub session_id: String,
    pub agent: AgentKind,
    pub title: String,
    pub ticket_key: Option<String>,
    /// The worktree's branch; None: the project's checkout.
    pub branch: Option<String>,
    /// The project's base branch, fetched when the checkout is used (cloned first when it isn't there).
    #[serde(default)]
    pub base: Option<String>,
    pub external_id: Option<String>,
    /// The conversation has events already (it resumes when the agent saved it).
    pub has_history: bool,
    pub model: Option<String>,
    pub permission_mode: PermissionMode,
    pub credentials: CredentialPolicy,
    pub instructions: Option<WireInstructions>,
    pub mcp: Option<WireMcp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireInstructions {
    pub text: String,
    pub file_name: String,
}

/// pdt-mcp for a remote session: the owner's token and the tools it gets; the remote instance serves the address.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireMcp {
    pub token: String,
    pub tools: Vec<String>,
    pub asks: Vec<String>,
    pub pm: bool,
    pub locked: bool,
    pub only_pdt: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Opened {
    /// The process's id there: its events carry it.
    pub proc: String,
    pub cwd: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SendReq {
    pub session_id: String,
    pub text: String,
    pub images: Vec<WireImage>,
    pub delivery: Delivery,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireImage {
    pub name: String,
    pub media_type: String,
    /// Base64.
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AnswerReq {
    pub session_id: String,
    pub request_id: String,
    pub answer: Answer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionReq {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetReq {
    pub session_id: String,
    /// The model changes (to `model`; None: the agent's default).
    pub set_model: bool,
    pub model: Option<String>,
    pub permission_mode: Option<PermissionMode>,
}

/// `/link/exec/events`: the events after `after` of the remote instance's boot `boot`, waiting up to `wait_ms` for
/// some. Those up to `after` are taken: the remote instance forgets them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PollReq {
    pub boot: Option<String>,
    pub after: i64,
    pub wait_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Batch {
    /// The remote instance's process: a new one numbers its events afresh (and runs none of the old processes).
    pub boot: String,
    pub events: Vec<WireEvent>,
    /// The sessions whose process runs there now.
    pub alive: Vec<String>,
    /// Runs' reports, numbered with the sessions' events.
    #[serde(default)]
    pub runs: Vec<runs::WireRunEvent>,
    /// The runs driven there now.
    #[serde(default)]
    pub runs_alive: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireEvent {
    pub seq: i64,
    pub session_id: String,
    pub proc: String,
    pub out: WireOut,
}

/// An adapter's output on the wire ([`AdapterOutput`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum WireOut {
    Event {
        item_id: Option<String>,
        turn_id: Option<String>,
        event: AgentEvent,
        raw: Option<String>,
    },
    Delta {
        item_id: String,
        field: DeltaField,
        text: String,
    },
    Info {
        model: Option<String>,
        permission_mode: Option<PermissionMode>,
        version: Option<String>,
        api_key_source: Option<String>,
        billing: Option<String>,
    },
    Capabilities {
        caps: AgentCapabilities,
    },
    Exited {
        code: Option<i32>,
        stderr_tail: String,
        expected: bool,
    },
    ExternalId {
        id: String,
    },
    History {
        turns: Vec<Value>,
    },
    BackgroundTasks {
        tasks: Vec<BackgroundTask>,
    },
}

impl From<AdapterOutput> for WireOut {
    fn from(o: AdapterOutput) -> Self {
        match o {
            AdapterOutput::Event { item_id, turn_id, event, raw } => WireOut::Event { item_id, turn_id, event, raw },
            AdapterOutput::Delta { item_id, field, text } => WireOut::Delta { item_id, field, text },
            AdapterOutput::Info(i) => WireOut::Info {
                model: i.model,
                permission_mode: i.permission_mode,
                version: i.version,
                api_key_source: i.api_key_source,
                billing: i.billing,
            },
            AdapterOutput::Capabilities(caps) => WireOut::Capabilities { caps },
            AdapterOutput::Exited { code, stderr_tail, expected } => WireOut::Exited { code, stderr_tail, expected },
            AdapterOutput::ExternalId(id) => WireOut::ExternalId { id },
            AdapterOutput::History(turns) => WireOut::History { turns },
            AdapterOutput::BackgroundTasks(tasks) => WireOut::BackgroundTasks { tasks },
        }
    }
}

impl From<WireOut> for AdapterOutput {
    fn from(o: WireOut) -> Self {
        match o {
            WireOut::Event { item_id, turn_id, event, raw } => AdapterOutput::Event { item_id, turn_id, event, raw },
            WireOut::Delta { item_id, field, text } => AdapterOutput::Delta { item_id, field, text },
            WireOut::Info { model, permission_mode, version, api_key_source, billing } => {
                AdapterOutput::Info(AgentInfo { model, permission_mode, version, api_key_source, billing })
            }
            WireOut::Capabilities { caps } => AdapterOutput::Capabilities(caps),
            WireOut::Exited { code, stderr_tail, expected } => AdapterOutput::Exited { code, stderr_tail, expected },
            WireOut::ExternalId { id } => AdapterOutput::ExternalId(id),
            WireOut::History { turns } => AdapterOutput::History(turns),
            WireOut::BackgroundTasks { tasks } => AdapterOutput::BackgroundTasks(tasks),
        }
    }
}

/// `/link/exec/worktree`: a worktree for `branch` (made from `base`, or checked out when it exists and
/// `existing_branch`), in the remote project's checkout, cloned first if it isn't there.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeReq {
    pub branch: String,
    pub base: String,
    pub existing_branch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeMade {
    pub path: String,
    pub base_commit: String,
    /// Why the worktree's base may not be the newest: getting it failed there (git's error, shortened; PDT-1028).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoveWorktreeReq {
    pub branch: String,
    pub force: bool,
    pub delete_branch: bool,
    /// Missing from an older owner: it asked before the check existed.
    #[serde(default)]
    pub force_branch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Removed {
    /// Why the branch stayed, when it was to be deleted and wasn't.
    pub branch_error: Option<String>,
}

/// `/link/exec/git`: a look at, or an update of, a worktree's branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitReq {
    pub branch: String,
    pub op: GitOp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum GitOp {
    /// Whether the branch has commits of its own or uncommitted changes (`attempt.has_changes`).
    HasChanges { base: String, base_commit: String },
    /// The branch's head there (merge detection): `{head}`, null when it has none.
    Head,
    /// Merges the base in and pushes (`attempt.update_base`): `{port, output}`.
    UpdateBase { base: String, remote_pr: bool },
    /// The worktree's changes for the Changes view: "unchanged" when they stamp as `known`, else all of them with
    /// the sides of their files ([`review::ChangesReply`]).
    Changes { base: String, fallback: String, known: Option<String> },
    /// One changed file's two sides ([`pdt_core::review::FileSides`]).
    Sides { base: String, fallback: String, path: String, old_path: String },
    /// The files the branch changed, for overlaps: `[path]`.
    ChangedFiles { base: String, fallback: String },
    /// What merging the branch into `base` would do ([`review::MergeCheck`]).
    MergeCheck { base: String },
}

/// `/link/exec/mcp`: an agent's call to pdt-mcp, with its session's token.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpReq {
    pub token: String,
    pub accept: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpReply {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: String,
}

/// `/link/exec/pty/open`: start (or attach to) a terminal session there. The session is the owner's row; the remote
/// instance runs it in `branch`'s worktree of its checkout (None: the checkout itself, cloned first when it isn't
/// there), whatever the row's folder says.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyOpenReq {
    pub session: pdt_core::session::Session,
    pub ticket_key: Option<String>,
    pub branch: Option<String>,
    /// The project's base branch, fetched when the checkout is used.
    pub base: String,
    pub cols: u16,
    pub rows: u16,
    /// Made just now: the agent starts afresh (else it resumes its conversation when the remote has it saved).
    pub fresh: bool,
    pub prompt: Option<String>,
    pub model: Option<String>,
    pub credentials: CredentialPolicy,
    pub instructions: Option<WireInstructions>,
    pub mcp: Option<WireMcp>,
}

/// `/link/exec/pty/attach`: a one-time ticket for the session's terminal WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyTicket {
    pub ticket: String,
}

/// `/link/exec/pty/write`: bytes typed into a terminal there (a message PDT types into an agent's TUI).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyWriteReq {
    pub session_id: String,
    /// Base64.
    pub data: String,
}

/// `/link/exec/activity`: a hook report from a terminal agent there, for its session on the owner.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActivityReq {
    pub session_id: String,
    pub report: pdt_core::activity::HookReport,
}

/// The executor's routes (the other end calls them); `link::router` merges them.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::extract::DefaultBodyLimit;
    use axum::routing::post;
    axum::Router::new()
        .route("/link/exec/open", post(remote::open_route))
        .route("/link/exec/send", post(remote::send_route).layer(DefaultBodyLimit::max(MAX_SEND_BODY)))
        .route("/link/exec/answer", post(remote::answer_route))
        .route("/link/exec/interrupt", post(remote::interrupt_route))
        .route("/link/exec/set", post(remote::set_route))
        .route("/link/exec/close", post(remote::close_route))
        .route("/link/exec/events", post(remote::events_route))
        .route("/link/exec/worktree", post(checkout::worktree_route))
        .route("/link/exec/remove-worktree", post(checkout::remove_worktree_route))
        .route("/link/exec/git", post(checkout::git_route))
        .route("/link/exec/mcp", post(owner::mcp_route).layer(DefaultBodyLimit::max(MAX_MCP_BODY)))
        .route("/link/exec/run/start", post(runs::start_route))
        .route("/link/exec/run/stop", post(runs::stop_route))
        .route("/link/exec/run/config", post(runs::config_route))
        .route("/link/exec/files", post(files::files_route).layer(DefaultBodyLimit::max(files::MAX_FILES_BODY)))
        .route("/link/exec/download", post(files::download_route))
        .route("/link/exec/pty/open", post(remote_pty::open_route))
        .route("/link/exec/pty/attach", post(remote_pty::attach_route))
        .route("/link/exec/pty/write", post(remote_pty::write_route))
        .route("/link/exec/pty/ws/{ticket}", axum::routing::get(remote_pty::ws_route))
        .route("/link/exec/activity", post(terminals::activity_route))
        .route("/link/exec/secrets", post(secrets::secrets_route))
        .route("/link/exec/git/base", post(git_sync::base_route))
        .route("/link/exec/git/branch", post(git_sync::branch_route))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_outputs_cross_the_wire_unchanged() {
        let outs = vec![
            AdapterOutput::Event {
                item_id: Some("i".into()),
                turn_id: None,
                event: AgentEvent::Error { text: "x".into(), retryable: true },
                raw: None,
            },
            AdapterOutput::Delta { item_id: "i".into(), field: DeltaField::Markdown, text: "he".into() },
            AdapterOutput::Info(AgentInfo { model: Some("m".into()), ..Default::default() }),
            AdapterOutput::Exited { code: Some(1), stderr_tail: "bye".into(), expected: false },
            AdapterOutput::ExternalId("t".into()),
        ];
        for o in outs {
            let wire: WireOut = o.clone().into();
            let back: WireOut = serde_json::from_str(&serde_json::to_string(&wire).unwrap()).unwrap();
            assert_eq!(AdapterOutput::from(back), o);
        }
    }
}
