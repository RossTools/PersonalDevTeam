//! Workflows: the node catalog, the durable
//! engine, `session.send`'s outbox, the built-ins (and the templates with their own module: the Pipeline, outside pull requests), workflows kept in a repo, and the API.

pub(crate) mod after_release;
pub(crate) mod agent;
pub(crate) mod builtins;
pub(crate) mod catalog;
pub(crate) mod doc_build;
pub(crate) mod engine;
pub(crate) mod hold;
pub(crate) mod idle;
pub(crate) mod nodes;
pub(crate) mod outbox;
pub(crate) mod outside_prs;
pub(crate) mod pipeline;
pub(crate) mod repo;
pub(crate) mod routes;
pub(crate) mod sensors;
pub(crate) mod stuck;
pub(crate) mod templates;
pub(crate) mod transfer;

use crate::error::ApiError;
use crate::routes::{AppState, now_ms};

/// A step's or a run's error text for `e` (it shows in the run view and stuck Inbox items): what its [`ApiError`]
/// says, as the API would, the full text (a database's, git's) logged.
pub fn err(e: impl Into<ApiError>) -> String {
    e.into().message().to_string()
}

/// How often `maintain_workflows` empties SQLite's WAL.
const CHECKPOINT_EVERY_MS: i64 = 10 * 60 * 1000;

static LAST_CHECKPOINT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Housekeeping pdtd runs every minute: reads `.pdt/workflows/` in each project's repo, stops idle MCP servers and
/// lists stale ones' tools again, prunes old events, finished runs, told messages, ended Inbox items and watches,
/// and old conversation frames and local CI logs, and every ten minutes empties the database's WAL.
pub async fn maintain_workflows(st: &AppState) {
    repo::sync_all(st).await;
    crate::mcp_client::maintain(st).await;
    {
        // Refreshing sign-ins waits on the services: never on the rest of the housekeeping.
        let st = st.clone();
        tokio::spawn(async move { crate::mcp_oauth::upkeep(&st).await });
    }
    let now = now_ms();
    if let Err(e) = st.store.prune_events(now - pdt_store::EVENT_RETENTION_MS).await {
        tracing::warn!(error = %e, "could not prune old events");
    }
    if let Err(e) =
        st.store.prune_workflow_runs(now - pdt_store::RUN_RETENTION_MS, now - pdt_store::QUIET_RUN_RETENTION_MS).await
    {
        tracing::warn!(error = %e, "could not prune old workflow runs");
    }
    if let Err(e) = st.store.prune_session_messages(now - pdt_store::EVENT_RETENTION_MS).await {
        tracing::warn!(error = %e, "could not prune old session messages");
    }
    if let Err(e) = st.store.prune_inbox_items(now - pdt_store::EVENT_RETENTION_MS).await {
        tracing::warn!(error = %e, "could not prune old Inbox items");
    }
    if let Err(e) = st.store.prune_watches(now - pdt_store::EVENT_RETENTION_MS).await {
        tracing::warn!(error = %e, "could not prune ended watches");
    }
    if let Err(e) = st.store.prune_session_event_raw(now - pdt_store::RAW_RETENTION_MS).await {
        tracing::warn!(error = %e, "could not prune old conversation frames");
    }
    crate::local_forge::prune_local_ci_logs(st).await;
    let last = LAST_CHECKPOINT.load(std::sync::atomic::Ordering::Relaxed);
    if now - last >= CHECKPOINT_EVERY_MS {
        LAST_CHECKPOINT.store(now, std::sync::atomic::Ordering::Relaxed);
        match st.store.checkpoint().await {
            Ok(true) => {}
            Ok(false) => tracing::debug!("the WAL checkpoint was blocked; the next one tries again"),
            Err(e) => tracing::warn!(error = %e, "could not checkpoint the database"),
        }
    }
}
