mod activity;
mod agent_installed;
mod agent_login;
mod agent_mcp;
mod attachments;
mod background;
mod board;
mod branch_names;
mod bug_reports;
pub mod builtin_settings;
mod checks;
mod ci;
mod command_trust;
mod connection_health;
mod connections;
mod conversations;
pub mod documents;
mod error;
pub mod exec;
mod extract;
mod files;
mod files_download;
mod files_find;
mod files_search;
mod finish;
mod folders;
mod forge;
pub mod forge_login;
mod forge_releases;
mod github;
mod github_issues;
mod github_pulls;
mod github_workflow_runs;
pub mod guides;
mod hooks;
mod host;
mod host_guard;
pub mod host_service;
mod identity_guard;
mod inbox;
mod inbox_ci;
pub mod install_updates;
mod integrations;
mod issue_links;
mod issues;
mod keyed_locks;
mod keymap;
pub mod link;
mod local_forge;
mod local_network;
mod log_err;
mod lookup;
pub mod loops;
mod mcp;
mod mcp_client;
mod mcp_oauth;
mod mcp_servers;
pub mod notification_rules;
mod notifications;
mod offline_instances;
mod overlap;
mod parts;
mod personas;
pub mod pickup_pause;
mod placement;
mod pm;
mod pm_checkpoint;
mod project_clones;
mod project_settings;
mod projects;
mod pty_ws;
pub mod remote;
mod remote_instances;
mod remote_projects;
mod remote_proxy;
mod retired_connections;
mod review;
mod routes;
mod run_manager;
mod runconfig;
mod runs;
mod scheduler;
pub mod sdk;
pub mod secrets;
mod security_headers;
mod sessions;
mod setup;
mod slow;
mod start;
mod stop;
pub mod storage;
pub mod stuck_agents;
mod ticket_attachments;
mod tickets;
mod todos;
pub mod toolchains;
mod untrusted;
pub mod update;
mod update_instances;
pub mod vault;
mod watches;
mod workflow;
mod workspaces;
mod worktrees;

pub use activity::run_activity_ticker;
pub use background::start_background;
pub use checks::{HostChecks, run_host_checks};
pub use conversations::{
    IDLE_PARK, conversation_live, expire_pending_messages, park_idle_conversations, recover_conversations,
    run_conversation_ticker, shutdown_conversations,
};
pub use error::ApiErrorBody;
pub use forge_releases::refresh_releases;
pub use github::refresh_prs;
pub use github_issues::refresh_issues;
pub use github_pulls::refresh_pulls;
pub use github_workflow_runs::refresh_workflow_runs;
pub use local_forge::{prune_local_ci_logs, run_local_ci_watch};
pub use pdt_agents::launch::isolated_platform;
pub use project_clones::{remove_unfinished_clones, shutdown_clones};

/// Stops the MCP servers workflows use (pdtd is stopping).
pub async fn shutdown_mcp(st: &AppState) {
    st.mcp.shutdown().await;
}
/// A session's pdt-mcp bearer token, for tests that make a terminal agent's tool calls themselves.
#[doc(hidden)]
pub fn mcp_token(st: &AppState, session_id: &str) -> std::io::Result<String> {
    mcp::token(st, session_id)
}
pub use agent_login::{run_login_watch, watch_logins};
pub use host::HostEnv;
pub use host_guard::{AllowedHosts, with_host_guard};
pub use integrations::{
    Integration, Integrations, Registry, load_enabled as load_enabled_integrations, plugin_infos, start_services,
};
pub use local_network::prompt as prompt_local_network;
pub use loops::poll_pass;
pub use notifications::{Notifier, run_notifier, sync as sync_notifications};
pub use overlap::refresh_overlaps;
pub use remote::{RemoteStatus, RemoteWatch, apply_remote_access, run_remote_watch};
pub use remote_proxy::with_run_routes;
pub use retired_connections::forget_retired_connections;
pub use routes::{AppState, Health, HomeDir, router};
pub use run_manager::{log_path as run_log_path, resume_runs, sweep_gone_runs};
pub use scheduler::{run_pickup_watch, watch_pickup};
pub use sessions::{ResumePlan, plan_resume_interrupted, resume_interrupted};
pub use start::check_merges;
pub use storage::{auto_cleanup, auto_cleanup_at, run_storage};
pub use update::{UpdateService, run_update_loop};
pub use watches::{follow as follow_watches, tick as tick_watches, tick_at as tick_watches_at};
pub use workflow::{
    engine::{install_builtins, run_workflows},
    idle::{check as check_idle, check_at as check_idle_at},
    maintain_workflows,
};
