//! `inbox.notice` (PDT-139): a notice nobody could be told goes to the user's Inbox, once per attempt and notice key.
//! The item closes by itself once its cause is gone (`crate::inbox::settle_notices`).

use crate::error::{ApiError, codes};
use crate::routes::{AppState, now_ms};
use crate::workflow::catalog::{BoxFut, Category, KindSpec, NodeKind, Outcome, StepCx, parse, spec};
use pdt_core::conversation::SessionMode;
use pdt_core::inbox::{self, InboxChoice, InboxGroup, InboxItem, InboxKind, InboxStatus};
use pdt_core::pr::NoticeKind;
use pdt_core::session::{SessionKind, SessionStatus};
use pdt_core::start::AttemptAgent;
use pdt_store::SessionMessage;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

pub const KIND: &str = "inbox.notice";
/// The persona Hand to the Coder looks for among the attempt's sessions (a session with none is the user's agent).
const CODER: &str = "Coder";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct InboxNoticeConfig {
    /// The attempt (`{{trigger.attemptId}}`); without one the notice is the workflow's (once per key), in the run's
    /// project.
    #[serde(default)]
    pub attempt: Option<String>,
    /// What happened (`{{trigger.notice.text}}`). With an attempt it is also what Hand to the Coder sends its agent.
    #[schemars(extend("x-format" = "markdown"))]
    pub text: String,
    /// What happened, for you (`{{trigger.notice.summary}}`): the Inbox shows it instead of `text` when it is set.
    #[serde(default)]
    #[ts(optional)]
    #[schemars(extend("x-format" = "markdown"))]
    pub summary: Option<String>,
    /// One item per attempt and key (`{{trigger.notice.key}}`).
    pub key: String,
    /// The item's title; by default it says what the trigger's notice is about.
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
}

/// The default title: the notice, and that nobody heard it.
fn title_of(kind: Option<NoticeKind>, pr: Option<u64>) -> String {
    let pr = pr.map_or("the pull request".to_string(), |n| format!("PR #{n}"));
    let what = match kind {
        Some(NoticeKind::CiFailed) => format!("CI failed on {pr}"),
        Some(NoticeKind::Conflict) => format!("{pr} conflicts with its base"),
        Some(NoticeKind::QueueLeft) => format!("{pr} left the merge queue"),
        Some(NoticeKind::Behind) => format!("{pr} is behind its base"),
        _ => format!("News on {pr}"),
    };
    let mut chars = what.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    format!("{first}{} and no agent session is open", chars.as_str())
}

pub struct InboxNotice;

impl NodeKind for InboxNotice {
    fn spec(&self) -> KindSpec {
        spec::<InboxNoticeConfig, Value>(
            KIND,
            1,
            Category::Action,
            "Put it in my Inbox",
            "Puts a notice in your Inbox (Unheard notices), linked to the attempt's ticket: once per attempt and key \
             (`skipped` after that, also once it closed). It closes by itself when its cause is gone (the pull \
             request mergeable again, CI passed, back in the queue, merged or closed, or the attempt ended).",
            &[("added", "In the Inbox"), ("skipped", "Already there")],
            false,
        )
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: InboxNoticeConfig = parse(config)?;
        if c.text.trim().is_empty() {
            return Err("text is empty".into());
        }
        if c.key.trim().is_empty() {
            return Err("key is empty".into());
        }
        Ok(())
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: InboxNoticeConfig = parse(&input)?;
            let notice = cx.ctx.pointer("/trigger/notice").cloned().unwrap_or(Value::Null);
            let kind: Option<NoticeKind> = notice.get("kind").cloned().and_then(|k| serde_json::from_value(k).ok());
            let pr = notice.get("pr").and_then(Value::as_u64).or_else(|| cx.ctx.pointer("/trigger/pr")?.as_u64());
            let attempt = c.attempt.as_deref().map(str::trim).filter(|a| !a.is_empty());
            let title = c.title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| match attempt {
                Some(_) => title_of(kind, pr),
                None => c.text.lines().next().unwrap_or_default().chars().take(120).collect(),
            });
            if cx.dry_run {
                return Ok(Outcome::would("added", format!("put in the Inbox: {title}")));
            }
            let store = &cx.st.store;
            let info = match attempt {
                Some(a) => Some(store.get_attempt(a).await.map_err(crate::workflow::err)?.ok_or("no such attempt")?),
                None => None,
            };
            let summary = c.summary.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let body = json!({
                "notice": kind, "key": c.key, "text": c.text, "summary": summary, "pr": pr, "url": notice.get("url"),
                "workflow": cx.workflow.name,
            });
            // An attempt's notice can go to its agent after all (PDT-1017): the user's press sends `text`.
            let choices = match &info {
                Some(_) => vec![InboxChoice::new(inbox::HAND_TO_CODER, "Hand to the Coder", true)],
                None => vec![],
            };
            let item = cx
                .inbox_item(InboxKind::Notice, InboxGroup::Notice, title, body)
                .choices(choices)
                .project(info.as_ref().map(|i| i.project_id.clone()).or_else(|| cx.run.project_id.clone()))
                .ticket(info.as_ref().map(|i| i.ticket_id.clone()).or_else(|| cx.run.ticket_id.clone()))
                .attempt(info.as_ref().map(|i| i.attempt.id.clone()))
                // Not the step's: the item outlives the run.
                .step(None);
            let key = match &info {
                Some(i) => format!("notice:{}:{}", i.attempt.id, c.key),
                None => format!("notice:workflow:{}:{}", cx.workflow.id, c.key),
            };
            match store.add_inbox_item_once(&item, &key).await.map_err(crate::workflow::err)? {
                Some(i) => {
                    crate::notifications::kick(cx.st);
                    Ok(Outcome::next("added", json!({"itemId": i.id})))
                }
                None => Ok(Outcome::next("skipped", json!({"quiet": true, "reason": "already in the Inbox"}))),
            }
        })
    }
}

/// Hand to the Coder on an unheard notice (PDT-1017): the notice's agent text goes to the attempt's Coder session as
/// the user's message, which reopens a stopped conversation; with no session to reopen, a new agent starts on the
/// attempt with the ticket and the notice as its first prompt. The item closes either way.
pub(crate) async fn hand_to_coder(st: &AppState, item: &InboxItem) -> Result<Value, ApiError> {
    let refuse = |m: &str| ApiError::conflict(codes::CANNOT_ANSWER, m.to_string());
    let attempt = item.attempt_id.as_deref().ok_or_else(|| refuse("this notice has no attempt to hand it to"))?;
    let text = item.body.get("text").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
    let text = text.ok_or_else(|| refuse("this notice has no message for the agent"))?;
    let key = item.body.get("key").and_then(Value::as_str).map(String::from);
    let sessions = st.store.list_attempt_sessions(attempt).await?;
    // The newest agent session that can take it: a conversation (reopened when it stopped, as typing into it would), or
    // a terminal still running. Another persona's (a Reviewer's) is not the Coder.
    let coder = sessions.into_iter().rev().find(|s| {
        s.kind == SessionKind::AgentTui
            && s.persona.as_ref().is_none_or(|p| p.name.eq_ignore_ascii_case(CODER))
            && match s.mode {
                SessionMode::Conversation => true,
                _ => s.status == SessionStatus::Running && st.terminal_running(&s.id),
            }
    });
    let (session_id, started) = match coder {
        Some(s) => {
            let m = SessionMessage {
                id: uuid::Uuid::now_v7().to_string(),
                attempt_id: Some(attempt.to_string()),
                session_id: Some(s.id.clone()),
                ticket_id: item.ticket_id.clone(),
                dedupe: key,
                text: text.to_string(),
                timeline: Value::Null,
                run_id: None,
                step_id: None,
                status: "waiting".into(),
                told_session: None,
                created_at: now_ms(),
                resolved_at: None,
                by_user: true,
                pending_id: None,
                reopens: true,
            };
            st.store.queue_session_message(&m).await?;
            (s.id, false)
        }
        None => {
            let host = st.store.get_host_settings().await?;
            let v = AttemptAgent {
                agent: host.default_agent,
                session_mode: Some(host.default_session_mode),
                permission_mode: Some(host.ticket_permission_mode),
                cols: None,
                rows: None,
            }
            .validate()?;
            let s = crate::start::start_on_attempt(st, attempt, &v, Some(text)).await?;
            (s.id, true)
        }
    };
    let resolution = json!({"choice": inbox::HAND_TO_CODER, "sessionId": session_id, "started": started});
    if !st.store.end_inbox_item(&item.id, InboxStatus::Resolved, &resolution, now_ms()).await? {
        return Err(refuse("this item was already answered"));
    }
    Ok(json!({"sessionId": session_id, "started": started}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_say_what_nobody_heard() {
        assert_eq!(
            title_of(Some(NoticeKind::Conflict), Some(12)),
            "PR #12 conflicts with its base and no agent session is open"
        );
        assert_eq!(title_of(None, None), "News on the pull request and no agent session is open");
        assert_eq!(
            title_of(Some(NoticeKind::Behind), None),
            "The pull request is behind its base and no agent session is open"
        );
        assert_eq!(
            title_of(Some(NoticeKind::CiFailed), None),
            "CI failed on the pull request and no agent session is open"
        );
    }
}
