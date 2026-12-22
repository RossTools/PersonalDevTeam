//! A gate's pull request CI as it is now (PDT-822): a gate with `ci` keeps the pull request in its Inbox item's body,
//! and the Inbox reads its CI when the user looks, not as it was when the question was asked. Reads are kept for a
//! short while, since the Inbox polls.

use crate::error::{ApiError, OrNotFound};
use crate::extract::ApiPath;
use crate::routes::AppState;
use crate::workflow::nodes::github_change_request::read_with_ci;
use crate::workflow::nodes::repo_of::repo_for;
use axum::Json;
use axum::extract::State;
use pdt_core::pr::CiState;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use ts_rs::TS;

/// How long a read is shown before the pull request is read again.
const KEEP: Duration = Duration::from_secs(30);

/// A pull request's CI on its head, now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InboxCi {
    /// `open`, `merged` or `closed`; None when it couldn't be read or is gone.
    pub state: Option<String>,
    /// Its CI on its head (`passed`, `running`, `failed`, …), when it has any.
    pub ci: Option<CiState>,
    /// The pull request's checks.
    pub url: Option<String>,
    /// When failed: the failed run, and its failed jobs as a Markdown list.
    pub ci_url: Option<String>,
    pub failed_jobs: Option<String>,
    /// When open: how it stands to merge, in a sentence.
    pub merge_note: Option<String>,
    /// Why it couldn't be read.
    pub error: Option<String>,
    /// When it was read (ms).
    #[ts(type = "number")]
    pub read_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GateCi {
    repo: String,
    number: u32,
    branch: String,
    project_id: Option<String>,
}

/// A kept read: when, the branch it is of, and what it said.
type Kept = (Instant, String, InboxCi);

fn kept() -> &'static Mutex<HashMap<String, Kept>> {
    static KEPT: std::sync::OnceLock<Mutex<HashMap<String, Kept>>> = std::sync::OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// Drops the kept reads of `branch`'s CI (PDT-949): after the user stops or re-runs it, the Inbox reads it again at
/// once rather than showing the old state for up to [`KEEP`].
pub(crate) fn forget(branch: &str) {
    kept().lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (_, b, _)| b != branch);
}

async fn read(st: &AppState, g: &GateCi) -> InboxCi {
    let now = crate::routes::now_ms();
    let read = async {
        let of = repo_for(st, g.project_id.as_deref(), &Some(g.repo.clone())).await?;
        read_with_ci(&of, &g.branch, Some(g.number)).await
    };
    match read.await {
        Ok(Some((_, pr))) => InboxCi {
            state: Some(pr.state),
            ci: pr.ci,
            url: Some(format!("{}/checks", pr.url)),
            ci_url: pr.ci_url,
            failed_jobs: pr.failed_jobs.filter(|j| !j.trim().is_empty()),
            merge_note: pr.merge_note,
            error: None,
            read_at: now,
        },
        Ok(None) => InboxCi { read_at: now, ..Default::default() },
        Err(e) => InboxCi { error: Some(e), read_at: now, ..Default::default() },
    }
}

/// `GET /api/inbox/{id}/ci`: the CI of the pull request the item's gate asks about, read at most every 30 s.
async fn ci(State(st): State<AppState>, ApiPath(id): ApiPath<String>) -> Result<Json<InboxCi>, ApiError> {
    let item = st.store.get_inbox_item(&id).await?.or_404("inbox item")?;
    let g: GateCi = item
        .body
        .get("ci")
        .and_then(|c| serde_json::from_value(c.clone()).ok())
        .ok_or_else(|| ApiError::invalid("this item shows no pull request's CI"))?;
    let fresh = |(at, ..): &Kept| at.elapsed() < KEEP;
    if let Some((_, _, c)) = kept().lock().unwrap_or_else(|e| e.into_inner()).get(&id).filter(|k| fresh(k)) {
        return Ok(Json(c.clone()));
    }
    let c = read(&st, &g).await;
    let mut k = kept().lock().unwrap_or_else(|e| e.into_inner());
    k.retain(|_, v| fresh(v));
    k.insert(id, (Instant::now(), g.branch, c.clone()));
    Ok(Json(c))
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    axum::Router::new().route("/inbox/{id}/ci", axum::routing::get(ci))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgetting_a_branch_drops_only_its_reads() {
        let mut k = kept().lock().unwrap();
        k.insert("pdt-949-a".into(), (Instant::now(), "pdt-949/one".into(), InboxCi::default()));
        k.insert("pdt-949-b".into(), (Instant::now(), "pdt-949/two".into(), InboxCi::default()));
        drop(k);
        forget("pdt-949/one");
        let k = kept().lock().unwrap();
        assert!(!k.contains_key("pdt-949-a"));
        assert!(k.contains_key("pdt-949-b"));
    }
}
