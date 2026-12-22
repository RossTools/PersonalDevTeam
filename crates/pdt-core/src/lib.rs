//! Pure domain types for Personal Dev Team. No I/O lives in this crate.

pub mod acp_agent;
pub mod acp_registry;
pub mod activity;
pub mod agent_context;
pub mod agent_login;
pub mod base_ci;
pub mod board;
pub mod branch_name;
pub mod brand;
pub mod bug_report;
pub mod ci_retry;
pub mod command_trust;
pub mod conversation;
pub mod document;
pub mod document_access;
pub mod document_diff;
pub mod document_ops;
pub mod document_watch;
pub mod fence;
pub mod forge;
pub mod git_url;
pub mod github_issue;
pub mod handoff;
pub mod homebrew;
pub mod host;
pub mod host_path;
pub mod identity;
pub mod inbox;
pub mod inbox_decide;
pub mod instance;
pub mod integration;
pub mod issue_link;
pub mod keymap;
pub mod limits;
pub mod link;
pub mod links;
pub mod liveness;
pub mod local_network;
pub mod mcp;
pub mod mcp_servers;
pub mod merge_update;
pub mod network;
pub mod notification;
pub mod outbound;
pub mod outside_pr;
pub mod overlap;
pub mod parts;
pub mod persona;
pub mod pickup;
pub mod placement;
pub mod pm;
pub mod policy;
pub mod pr;
pub mod pr_section;
pub mod project;
pub mod rank;
pub mod release;
pub mod repo_labels;
pub mod review;
pub mod run;
pub mod runconfig;
pub mod secret;
pub mod session;
pub mod setup;
pub mod start;
pub mod storage;
pub mod text;
pub mod ticket;
pub mod ticket_attachment;
pub mod ticket_proposal;
pub mod todo;
pub mod watch;
pub mod workflow;
pub mod workflow_runs;
pub mod workspace;
pub mod worktree;

/// The version this build reports: `PDT_BUILD_VERSION` at compile time (release builds set it to the checked-in
/// version, e.g. `0.2.0`), otherwise `<crate version>-local`, which never counts as newer than a release.
pub const BUILD_VERSION: &str = match option_env!("PDT_BUILD_VERSION") {
    Some(v) => v,
    None => concat!(env!("CARGO_PKG_VERSION"), "-local"),
};

/// The time now in Unix milliseconds, as PDT stores times.
pub fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}
