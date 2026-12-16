//! Review: a worktree's changes and the two sides of a
//! file, line comments, Send feedback into the coder session, Approve, and Merge (a local merge, or auto-merge of the
//! attempt's pull request on the project's forge).
//!
//! A worktree on a remote instance (PDT-635) is read there: the whole diff, both sides of each file with it, in one
//! call over the project link, kept on the owner until the worktree changes (`exec::changes`).

use crate::error::{ApiError, OrNotFound, codes};
use crate::extract::ApiBytes;
use crate::extract::ApiPath;
use crate::extract::ApiQuery;
use crate::forge::ProjectForge;
use crate::log_err::LogErr;
use crate::routes::{AppState, now_ms};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode};
use pdt_core::brand::SHORT_NAME;
use pdt_core::conversation::SessionMode;
use pdt_core::forge::ForgeKind;
use pdt_core::link::RemoteInstance;
use pdt_core::policy::{MergeBy, Merger, may_merge};
use pdt_core::pr::{CiGate, Mergeable, PrState};
use pdt_core::project::Project;
use pdt_core::review::{
    ChangeStatus, ChangedFile, Changes, FeedbackItem, FeedbackResult, FileSides, MAX_COMMENT_BYTES, MAX_SIDE_BYTES,
    MergeMethod, MergeOutcome, MergePr, MergePreview, MergeProblem, MergeRequest, MergeResult, MergeStyle,
    NewReviewComment, ReviewComment, ReviewCommentPatch, conflict_message, feedback_message, feedback_record,
    merge_message, open_pr_message, squash_message,
};
use pdt_core::session::{Session, SessionKind};
use pdt_core::ticket::{Actor, AttemptState, EventKind, Ticket};
use pdt_core::workflow::events::MergeVia;
use pdt_core::worktree::Worktree;
use pdt_forge::{CiConfig, CiProvider, ForgeError, MergeSettings, MergeStrategy};
use pdt_store::AttemptInfo;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// The worktree, its project, the attempt working in it, and the remote instance it is on (if it is on one); 409
/// `worktree_missing` when its folder here is gone.
async fn load(
    st: &AppState,
    worktree_id: &str,
) -> Result<(Worktree, Project, Option<AttemptInfo>, Option<RemoteInstance>), ApiError> {
    let wt = st.store.get_worktree(worktree_id).await?.or_404("worktree")?;
    let project = st.project(&wt.project_id).await?;
    let remote = crate::exec::worktree_instance(st, &wt).await?;
    if remote.is_none() && !PathBuf::from(&wt.path).is_dir() {
        return Err(missing());
    }
    let attempt = st.store.attempt_for_worktree(worktree_id).await?;
    Ok((wt, project, attempt, remote))
}

pub(crate) fn missing() -> ApiError {
    ApiError::conflict(codes::WORKTREE_MISSING, "this worktree's folder is gone")
}

/// The base branch and the fallback commit the changes are measured from.
fn base_of(wt: &Worktree, project: &Project, attempt: Option<&AttemptInfo>) -> (String, String) {
    match attempt {
        Some(a) => (a.attempt.base_branch.clone(), a.base_commit.clone()),
        None => (project.base_branch.clone(), wt.base_commit.clone()),
    }
}

/// A worktree's changes against `base` (`fallback` when it has no merge base with it): the merge base, the head,
/// whether it is dirty, and the files. Blocking.
pub(crate) fn changes_in(
    path: &std::path::Path,
    base: &str,
    fallback: &str,
) -> Result<(String, String, bool, Vec<ChangedFile>), ApiError> {
    let mb = pdt_git::review_base(path, base, fallback);
    let head = pdt_git::rev_parse(path, "HEAD").unwrap_or_default();
    let dirty = pdt_git::is_dirty(path)?;
    let files = pdt_git::diff_files(path, &mb)?
        .into_iter()
        .map(|f| ChangedFile {
            generated: f.generated || pdt_core::review::is_lockfile(&f.path),
            path: f.path,
            old_path: f.old_path,
            status: to_status(f.status),
            untracked: f.untracked,
            binary: f.binary,
            added: f.added,
            removed: f.removed,
            uncommitted: f.uncommitted,
            version: f.version,
        })
        .collect();
    Ok((mb, head, dirty, files))
}

fn to_status(s: pdt_git::FileStatus) -> ChangeStatus {
    match s {
        pdt_git::FileStatus::Added => ChangeStatus::Added,
        pdt_git::FileStatus::Modified => ChangeStatus::Modified,
        pdt_git::FileStatus::Deleted => ChangeStatus::Deleted,
        pdt_git::FileStatus::Renamed => ChangeStatus::Renamed,
    }
}

/// `GET /api/worktrees/{id}/changes`.
pub(crate) async fn changes(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Changes>, ApiError> {
    let (wt, project, attempt, remote) = load(&st, &id).await?;
    let (base, fallback) = base_of(&wt, &project, attempt.as_ref());
    let (merge_base, head, dirty, files) = match &remote {
        Some(i) => crate::exec::changes(&st, i, &wt, &base, &fallback).await?.summary(),
        None => {
            let (path, base) = (PathBuf::from(&wt.path), base.clone());
            crate::routes::blocking(move || changes_in(&path, &base, &fallback)).await??
        }
    };
    let approved = match &attempt {
        Some(a) => st
            .store
            .latest_event_data(&a.ticket_id, EventKind::Review)
            .await?
            .is_some_and(|d| d["attemptId"] == json!(a.attempt.id) && d["head"] == json!(head) && !head.is_empty()),
        None => false,
    };
    Ok(Json(Changes {
        worktree_id: wt.id,
        branch: wt.branch,
        base,
        merge_base,
        head,
        dirty,
        files,
        attempt_active: attempt.as_ref().is_some_and(|a| a.attempt.state == AttemptState::Active),
        attempt_id: attempt.as_ref().map(|a| a.attempt.id.clone()),
        ticket_id: attempt.map(|a| a.ticket_id),
        approved,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileQuery {
    path: String,
    #[serde(default)]
    old_path: Option<String>,
}

/// A side's bytes as text, or why not: (text, binary, too large).
fn side_text(bytes: Option<Vec<u8>>) -> (Option<String>, bool, bool) {
    match bytes {
        None => (None, false, false),
        Some(b) if b.len() > MAX_SIDE_BYTES => (None, false, true),
        Some(b) if b.iter().take(8000).any(|c| *c == 0) => (None, true, false),
        Some(b) => match String::from_utf8(b) {
            Ok(s) => (Some(s), false, false),
            Err(_) => (None, true, false),
        },
    }
}

/// `GET /api/worktrees/{id}/changes/file?path=&oldPath=`.
pub(crate) async fn file(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<FileQuery>,
) -> Result<Json<FileSides>, ApiError> {
    let (wt, project, attempt, remote) = load(&st, &id).await?;
    let (base, fallback) = base_of(&wt, &project, attempt.as_ref());
    let rel = crate::files::clean_path(&q.path)?;
    let old_rel = match q.old_path.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => crate::files::clean_path(p)?,
        None => rel.clone(),
    };
    if rel.is_empty() || old_rel.is_empty() {
        return Err(ApiError::invalid("name a file"));
    }
    let sides = match &remote {
        Some(i) => crate::exec::file_sides(&st, i, &wt, &base, &fallback, rel, old_rel).await?,
        None => {
            let checkout = PathBuf::from(&wt.path);
            crate::routes::blocking(move || sides_in(&checkout, &base, &fallback, rel, old_rel)).await??
        }
    };
    Ok(Json(sides))
}

/// A changed file's two sides: `old_rel` at the merge base with `base`, `rel` in the working tree. Blocking.
pub(crate) fn sides_in(
    checkout: &std::path::Path,
    base: &str,
    fallback: &str,
    rel: String,
    old_rel: String,
) -> Result<FileSides, ApiError> {
    let mb = pdt_git::review_base(checkout, base, fallback);
    sides_at(checkout, &mb, rel, &old_rel)
}

/// [`sides_in`], with the merge base known. Blocking.
pub(crate) fn sides_at(
    checkout: &std::path::Path,
    mb: &str,
    rel: String,
    old_rel: &str,
) -> Result<FileSides, ApiError> {
    let old = pdt_git::file_at(checkout, mb, old_rel)?;
    crate::files::contained(checkout, &rel)?;
    let dir = crate::files::checkout_dir(checkout)?;
    let (new, new_huge) = match dir.metadata(&rel) {
        Ok(m) if m.is_file() && m.len() > MAX_SIDE_BYTES as u64 => (None, true),
        Ok(m) if m.is_file() => (Some(dir.read(&rel).map_err(crate::files::io_err)?), false),
        _ => (None, false),
    };
    let (old, old_bin, old_big) = side_text(old);
    let (new, new_bin, new_big) = side_text(new);
    let new_big = new_big || new_huge;
    let (binary, too_large) = (old_bin || new_bin, old_big || new_big);
    let (old, new) = if binary || too_large { (None, None) } else { (old, new) };
    Ok(FileSides { path: rel, old, new, binary, too_large })
}

/// `GET /api/worktrees/{id}/comments`.
pub(crate) async fn list_comments(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Vec<ReviewComment>>, ApiError> {
    st.store.get_worktree(&id).await?.or_404("worktree")?;
    Ok(Json(st.store.list_review_comments(&id).await?))
}

fn check_body(body: &str) -> Result<String, ApiError> {
    let body = body.trim();
    if body.is_empty() {
        return Err(ApiError::invalid("a comment needs text"));
    }
    if body.len() > MAX_COMMENT_BYTES {
        return Err(ApiError::invalid("a comment can be at most 16 KB"));
    }
    Ok(body.to_string())
}

/// `POST /api/worktrees/{id}/comments`: a new draft. A reply takes its thread root's anchor.
pub(crate) async fn create_comment(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<NewReviewComment>, JsonRejection>,
) -> Result<(StatusCode, Json<ReviewComment>), ApiError> {
    let Json(input) = payload?;
    Ok((StatusCode::CREATED, Json(add_comment(&st, &id, input, "user", false).await?)))
}

/// A line comment on a worktree's changes by `author` (`user`, or an agent's persona). `sent`: it is not a draft
/// (an agent's comment goes nowhere else).
pub(crate) async fn add_comment(
    st: &AppState,
    worktree_id: &str,
    input: NewReviewComment,
    author: &str,
    sent: bool,
) -> Result<ReviewComment, ApiError> {
    let id = worktree_id.to_string();
    st.store.get_worktree(&id).await?.or_404("worktree")?;
    let body = check_body(&input.body)?;
    let now = now_ms();
    let mut c = ReviewComment {
        id: uuid::Uuid::now_v7().to_string(),
        worktree_id: id.clone(),
        parent_id: None,
        path: String::new(),
        side: input.side,
        line: input.line,
        end_line: input.end_line.unwrap_or(input.line),
        line_text: input.line_text,
        body,
        author: author.into(),
        sent_at: sent.then_some(now),
        session_id: None,
        resolved_at: None,
        created_at: now,
        updated_at: now,
    };
    match input.parent_id.as_deref().filter(|p| !p.is_empty()) {
        Some(pid) => {
            let parent = st.store.get_review_comment(pid).await?.filter(|p| p.worktree_id == id);
            let parent = parent.ok_or_else(|| ApiError::invalid("the comment to reply to does not exist"))?;
            let root = match &parent.parent_id {
                Some(rid) => st.store.get_review_comment(rid).await?.unwrap_or(parent),
                None => parent,
            };
            c.parent_id = Some(root.id.clone());
            c.path = root.path;
            c.side = root.side;
            c.line = root.line;
            c.end_line = root.end_line;
            c.line_text = root.line_text;
        }
        None => {
            c.path = crate::files::clean_path(&input.path)?;
            if c.path.is_empty() {
                return Err(ApiError::invalid("name the file the comment is on"));
            }
            if c.line == 0 || c.end_line < c.line {
                return Err(ApiError::invalid("lines are numbered from 1, and the range must not run backwards"));
            }
        }
    }
    st.store.insert_review_comment(&c).await?;
    Ok(c)
}

async fn get_comment(st: &AppState, id: &str) -> Result<ReviewComment, ApiError> {
    st.store.get_review_comment(id).await?.or_404("comment")
}

fn sent_already() -> ApiError {
    ApiError::conflict(codes::COMMENT_SENT, "this comment was already sent to the agent")
}

/// `PATCH /api/review-comments/{id}`: a draft's text, a thread's resolved state.
pub(crate) async fn update_comment(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<ReviewCommentPatch>, JsonRejection>,
) -> Result<Json<ReviewComment>, ApiError> {
    let Json(patch) = payload?;
    let mut c = get_comment(&st, &id).await?;
    let now = now_ms();
    if let Some(body) = &patch.body {
        if c.sent_at.is_some() {
            return Err(sent_already());
        }
        c.body = check_body(body)?;
    }
    if let Some(resolved) = patch.resolved {
        if c.parent_id.is_some() {
            return Err(ApiError::invalid("only a thread's first comment is resolved"));
        }
        c.resolved_at = if resolved { c.resolved_at.or(Some(now)) } else { None };
    }
    c.updated_at = now;
    st.store.update_review_comment(&c).await?;
    Ok(Json(c))
}

/// `DELETE /api/review-comments/{id}`: drafts only (a root's replies go with it).
pub(crate) async fn delete_comment(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let c = get_comment(&st, &id).await?;
    if c.sent_at.is_some() {
        return Err(sent_already());
    }
    st.store.delete_review_comment(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Where review feedback goes: the newest agent session of the worktree's attempt (else of the worktree itself) that
/// can take a message now (a conversation, or a terminal whose PTY runs). `Err` names why there is none.
async fn coder_session(st: &AppState, wt: &Worktree, attempt: Option<&AttemptInfo>) -> Result<Session, ApiError> {
    let mut agents: Vec<Session> = st
        .store
        .list_sessions(&wt.project_id)
        .await?
        .into_iter()
        .filter(|s| s.kind == SessionKind::AgentTui)
        .filter(|s| match attempt {
            Some(a) if s.attempt_id.is_some() => s.attempt_id.as_deref() == Some(a.attempt.id.as_str()),
            _ => s.worktree_id.as_deref() == Some(wt.id.as_str()),
        })
        .collect();
    if agents.is_empty() {
        return Err(ApiError::conflict(
            codes::NO_AGENT_SESSION,
            "no agent session works on this branch; start one first",
        ));
    }
    agents.sort_by_key(|s| s.created_at);
    agents.into_iter().rev().find(|s| s.mode == SessionMode::Conversation || st.terminal_running(&s.id)).ok_or_else(
        || {
            ApiError::conflict(
                codes::SESSION_NOT_RUNNING,
                "the agent's terminal session isn't running; restart it first",
            )
        },
    )
}

/// Puts `text` into the session: a conversation's next message, or a bracketed paste into a terminal.
async fn deliver(st: &AppState, session: &Session, text: &str) -> Result<(), ApiError> {
    if session.mode == SessionMode::Conversation {
        crate::conversations::send_user_message(st, session, text).await
    } else {
        Ok(crate::activity::type_message(st, &session.id, text).await?)
    }
}

/// `POST /api/worktrees/{id}/feedback`: every draft in one message to the coder session; the drafts become sent.
pub(crate) async fn feedback(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<FeedbackResult>, ApiError> {
    let wt = st.store.get_worktree(&id).await?.or_404("worktree")?;
    let attempt = st.store.attempt_for_worktree(&id).await?;
    let all = st.store.list_review_comments(&id).await?;
    let drafts: Vec<&ReviewComment> = all.iter().filter(|c| c.sent_at.is_none()).collect();
    if drafts.is_empty() {
        return Err(ApiError::conflict(codes::NO_DRAFTS, "there are no draft comments to send"));
    }
    let session = coder_session(&st, &wt, attempt.as_ref()).await?;
    let items: Vec<FeedbackItem> = drafts
        .iter()
        .map(|c| FeedbackItem {
            path: c.path.clone(),
            side: c.side,
            line: c.line,
            end_line: c.end_line,
            line_text: c.line_text.clone(),
            body: c.body.clone(),
            reply_to: c.parent_id.as_ref().and_then(|p| all.iter().find(|r| &r.id == p)).map(|r| r.body.clone()),
        })
        .collect();
    deliver(&st, &session, &feedback_message(&wt.branch, &items)).await?;
    let ids: Vec<String> = drafts.iter().map(|c| c.id.clone()).collect();
    let sent = st.store.mark_review_comments_sent(&ids, &session.id, now_ms()).await? as u32;
    if let Some(a) = &attempt {
        // The comments go with the worktree; the timeline keeps what was sent.
        let record = feedback_record(&items);
        let data = json!({"worktreeId": id, "sessionId": session.id, "count": sent});
        st.store
            .add_ticket_event(&a.ticket_id, EventKind::Feedback, Actor::User, Some(&record), Some(data), now_ms())
            .await?;
    }
    Ok(Json(FeedbackResult { session_id: session.id, sent }))
}

async fn load_attempt(st: &AppState, id: &str) -> Result<AttemptInfo, ApiError> {
    st.store.get_attempt(id).await?.or_404("attempt")
}

/// `POST /api/attempts/{id}/approve`: records the approval at the branch's head.
pub(crate) async fn approve(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Ticket>, ApiError> {
    let info = load_attempt(&st, &id).await?;
    if info.attempt.state != AttemptState::Active {
        return Err(ApiError::conflict(codes::ATTEMPT_INACTIVE, "this attempt has ended"));
    }
    record_approval(&st, &info, json!({})).await?;
    Ok(Json(crate::overlap::load_ticket(&st, &info.ticket_id).await?))
}

/// The branch's head commit, if it has one (on the remote instance the attempt runs on, if it runs on one).
async fn branch_head(st: &AppState, info: &AttemptInfo) -> Result<Option<String>, ApiError> {
    if let Some(i) = crate::exec::attempt_instance(st, info).await? {
        return crate::exec::branch_head(st, &i, &info.attempt.branch)
            .await
            .map_err(|e| ApiError::upstream(codes::LINK_UNREACHABLE, e));
    }
    let repo = PathBuf::from(&info.repo_path);
    let branch = format!("refs/heads/{}", info.attempt.branch);
    crate::routes::blocking(move || pdt_git::rev_parse(&repo, &branch)).await
}

/// Records the user's approval of the attempt at its branch head (Approve, or a gate's `approve` choice; `extra`
/// names the workflow and run).
pub(crate) async fn record_approval(
    st: &AppState,
    info: &AttemptInfo,
    extra: serde_json::Value,
) -> Result<(), ApiError> {
    let head = branch_head(st, info).await?;
    let mut data = json!({"attemptId": info.attempt.id, "verdict": "approved", "head": head});
    if let (Some(d), serde_json::Value::Object(x)) = (data.as_object_mut(), extra) {
        d.extend(x);
    }
    st.store.add_ticket_event(&info.ticket_id, EventKind::Review, Actor::User, None, Some(data), now_ms()).await?;
    Ok(())
}

/// Whether a person approved the attempt at its branch's current head.
async fn approved_at_head(st: &AppState, info: &AttemptInfo) -> Result<bool, ApiError> {
    let Some(head) = branch_head(st, info).await? else { return Ok(false) };
    Ok(st
        .store
        .latest_event_data(&info.ticket_id, EventKind::Review)
        .await?
        .is_some_and(|d| d["attemptId"] == json!(info.attempt.id) && d["head"] == json!(head)))
}

/// The head the attempt's pull request merges at (PDT-882): its head, when that is the branch's (the local branch's,
/// or the pushed one's), else why it doesn't merge. None for the local forge's change requests, which PDT makes from
/// the branch itself.
async fn pr_at_branch_head(
    st: &AppState,
    info: &AttemptInfo,
    local: bool,
) -> Result<Result<Option<String>, String>, ApiError> {
    let Some(pr) = crate::github::watched_pr(st, &info.attempt.id) else { return Ok(Ok(None)) };
    if local {
        return Ok(Ok(None));
    }
    let mut heads = vec![branch_head(st, info).await?];
    if crate::exec::attempt_instance(st, info).await?.is_none() {
        heads.push(crate::github::branch_head(info).await);
    }
    if !pr.head_sha.is_empty() && heads.iter().flatten().any(|h| *h == pr.head_sha) {
        return Ok(Ok(Some(pr.head_sha)));
    }
    let short = |h: &str| h.chars().take(7).collect::<String>();
    let ours = heads.iter().flatten().next().map_or_else(|| "nothing".to_string(), |h| short(h));
    Ok(Err(format!(
        "PR #{}'s head ({}) is not the head of {} ({ours}): push the branch, or check that the pull request is this \
         ticket's",
        pr.number,
        short(&pr.head_sha),
        info.attempt.branch
    )))
}

/// What Merge would do for the attempt now. `confirmed`: the base a person's Merge… confirms, which a pull request
/// retargeted from the attempt's base (PDT-883) may merge into; else the one their earlier Merge… confirmed, while it
/// is still set to merge (a merge PDT holds for CI, a merge again after the queue dropped it).
async fn preview(st: &AppState, info: &AttemptInfo, confirmed: Option<&str>) -> Result<MergePreview, ApiError> {
    let confirmed = confirmed.or(info.merge_base.as_deref().filter(|_| info.merge_requested));
    let (branch, base) = (info.attempt.branch.clone(), info.attempt.base_branch.clone());
    let mut p = MergePreview {
        method: MergeMethod::Local,
        branch: branch.clone(),
        base: base.clone(),
        attempt_base: base.clone(),
        commits: 0,
        problem: None,
        conflicts: vec![],
        base_checkout: None,
        pr: None,
        held: None,
    };
    if info.attempt.state != AttemptState::Active {
        p.problem = Some(MergeProblem::Inactive);
        return Ok(p);
    }
    p.held = crate::workflow::hold::held(st, &[&info.ticket_id]).await.map_err(ApiError::internal)?;
    let pr = crate::github::watched_pr(st, &info.attempt.id).filter(|pr| pr.state == PrState::Open);
    let forge = match &pr {
        Some(_) => crate::forge::project_forge(st, &info.project_id, &info.repo_path).await,
        None => None,
    };
    if let (Some(pr), Some(forge)) = (pr, forge) {
        let settings = crate::github::merge_settings(st, &forge, &pr.base_branch).await;
        let queue = forge.caps().merge_queue && settings.is_some_and(|s| s.queue);
        p.method = MergeMethod::Forge;
        p.base = pr.base_branch.clone();
        p.pr = Some(MergePr {
            number: pr.number,
            url: pr.url.clone(),
            forge: forge.api.name().to_string(),
            queue,
            queue_name: forge.api.queue_name().to_string(),
            local: pr.local,
            auto_merge: settings.is_none_or(|s| s.auto_merge),
        });
        // Reviewed against the attempt's base: one an agent (or anyone) retargeted since merges only once the user
        // confirms the new base (PDT-883), as an outside pull request's approval is pinned to its base (PDT-775). A
        // draft or a conflict says so first: confirming the base wouldn't merge it.
        p.problem = if pr.draft || pr.mergeable == Mergeable::Conflicting {
            Some(MergeProblem::PrNotMergeable)
        } else if pr.base_branch != info.attempt.base_branch && confirmed != Some(pr.base_branch.as_str()) {
            Some(MergeProblem::Retargeted)
        } else if pr.auto_merge || pr.in_merge_queue || pr.merge_held {
            Some(MergeProblem::PrQueued)
        } else {
            None
        };
        return Ok(p);
    }
    // On a remote instance the branch is there: it merges through a pull request, and the conflict check runs there.
    if let Some(i) = crate::exec::attempt_instance(st, info).await? {
        let c = crate::exec::merge_check(st, &i, &branch, &base).await?;
        p.method = MergeMethod::Forge;
        p.commits = c.commits;
        p.conflicts = c.conflicts;
        p.problem = Some(if c.dirty {
            MergeProblem::Dirty
        } else if p.commits == 0 {
            MergeProblem::Nothing
        } else if !p.conflicts.is_empty() {
            MergeProblem::Conflict
        } else {
            MergeProblem::NoPr
        });
        return Ok(p);
    }
    if st.store.get_project_settings(&info.project_id).await?.merge_via_pr {
        p.method = MergeMethod::Forge;
        p.problem = Some(MergeProblem::NoPr);
        return Ok(p);
    }
    let repo = PathBuf::from(&info.repo_path);
    let worktree = info.worktree_path.clone().map(PathBuf::from);
    let (dirty, preview) =
        crate::routes::blocking(move || merge_check_in(&repo, worktree.as_deref(), &branch, &base)).await??;
    p.commits = preview.commits;
    p.conflicts = preview.conflicts;
    p.base_checkout = preview.base_checkout.map(|c| c.to_string_lossy().into_owned());
    p.problem = if dirty {
        Some(MergeProblem::Dirty)
    } else if p.commits == 0 {
        Some(MergeProblem::Nothing)
    } else if !p.conflicts.is_empty() {
        Some(MergeProblem::Conflict)
    } else if preview.base_dirty {
        Some(MergeProblem::BaseDirty)
    } else {
        None
    };
    Ok(p)
}

/// Whether the worktree has uncommitted changes, and what merging `branch` into `base` in `repo` would do. Blocking.
pub(crate) fn merge_check_in(
    repo: &std::path::Path,
    worktree: Option<&std::path::Path>,
    branch: &str,
    base: &str,
) -> Result<(bool, pdt_git::MergePreview), ApiError> {
    let dirty = match worktree {
        Some(w) if w.is_dir() => pdt_git::is_dirty(w)?,
        _ => false,
    };
    Ok((dirty, pdt_git::merge_preview(repo, branch, base)?))
}

/// `GET /api/attempts/{id}/merge`.
pub(crate) async fn merge_preview(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<MergePreview>, ApiError> {
    let info = load_attempt(&st, &id).await?;
    Ok(Json(preview(&st, &info, None).await?))
}

fn why_blocked(problem: MergeProblem) -> &'static str {
    match problem {
        MergeProblem::Inactive => "this attempt has ended",
        MergeProblem::Dirty => "the worktree has uncommitted changes; commit or discard them first",
        MergeProblem::Conflict => "the merge conflicts; merge the base branch into the branch first",
        MergeProblem::BaseDirty => "the checkout that has the base branch has uncommitted changes",
        MergeProblem::Nothing => "the branch has no commits the base branch lacks",
        MergeProblem::PrNotMergeable => "the forge can't merge the pull request (a draft, or it conflicts)",
        MergeProblem::PrQueued => "the pull request is already set to merge",
        MergeProblem::NoPr => "this project merges through pull requests, and the branch has no open one yet",
        MergeProblem::Retargeted => {
            "the pull request now merges into another branch than the one the work started from"
        }
    }
}

/// Why a merge didn't happen: the project's policy, or something in its way. `fixable`: the attempt's agent can clear
/// it with a commit (a ApiError::conflict, uncommitted changes in the worktree), so a workflow can send it back to be fixed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Refusal {
    pub code: &'static str,
    pub reason: String,
    pub fixable: bool,
}

impl Refusal {
    fn blocked(problem: MergeProblem, fixable: bool) -> Self {
        Self { code: "merge_blocked", reason: why_blocked(problem).into(), fixable }
    }

    fn into_error(self) -> ApiError {
        ApiError::conflict(self.code, self.reason)
    }
}

/// `POST /api/attempts/{id}/merge`: merges locally (the attempt ends as merged) or turns on auto-merge for its PR.
pub(crate) async fn merge(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    headers: HeaderMap,
    ApiBytes(body): ApiBytes,
) -> Result<Json<MergeResult>, ApiError> {
    // The body is optional: empty means a merge commit.
    let input: MergeRequest = crate::host_guard::optional_json(&headers, &body)?;
    let merger = match input.by.as_deref() {
        Some("user") => Merger::User,
        None | Some("agent") => Merger::Automated,
        Some(other) => return Err(ApiError::invalid(format!("by is user or agent, not {other}"))),
    };
    let r = merge_attempt(&st, &id, &input, merger).await?.map_err(Refusal::into_error)?;
    // The user's own merge of a ticket an open question holds (PDT-628): the run held at its merge follows.
    if merger == Merger::User
        && let Ok(Some(info)) = st.store.get_attempt(&id).await
        && crate::workflow::hold::held(&st, &[&info.ticket_id]).await.is_ok_and(|h| h.is_some())
    {
        crate::workflow::hold::wake(&st, None);
    }
    Ok(Json(r))
}

/// Records that the attempt's pull request was set to merge, and what to do once it merges (not given, a merge again
/// (PDT-104): what the earlier merge asked stays).
/// `confirmed`: a person's merge, with the base it confirmed when that isn't the attempt's (PDT-883), kept for the
/// merge PDT holds and a merge again; None leaves what an earlier one confirmed.
async fn record_merge(
    st: &AppState,
    info: &AttemptInfo,
    input: &MergeRequest,
    confirmed: Option<Option<&str>>,
) -> Result<(), ApiError> {
    if let Some(base) = confirmed {
        st.store.set_attempt_merge_base(&info.attempt.id, base).await?;
    }
    if let Some(finish) = input.finish_on_merge {
        st.store.set_attempt_finish(&info.attempt.id, finish, input.delete_branch.unwrap_or(false)).await?;
    }
    st.store.set_attempt_merge_requested(&info.attempt.id).await?;
    Ok(())
}

/// A forge's merge that failed, by kind (PDT-656): a forge PDT can't reach is 503, one that failed or refused the
/// merge 502, as the other forge routes say; not a conflict in PDT's state.
fn merge_error(e: ForgeError) -> ApiError {
    match e {
        ForgeError::Unavailable(m) => ApiError::unavailable(codes::FORGE_UNAVAILABLE, m),
        ForgeError::Failed(m) | ForgeError::Refused(m) | ForgeError::NotReady(m) => {
            ApiError::upstream(codes::MERGE_FAILED, m)
        }
        ForgeError::Unsupported(m) => ApiError::bad_request(codes::UNSUPPORTED, m),
    }
}

/// The Merge command (the route, and the `attempt.merge` node as an automated merger): the project's policy, then
/// what would stop the merge, then the merge. A refusal is `Ok(Err(_))`. A refusal never records the request to merge
/// (PDT-124): set to merge, PR notices would turn auto-merge on once CI passes, also for a fix nobody reviewed. (The
/// `attempt.merge` node records a fixable refusal apart, as `merge_refused`: PDT-139.)
pub(crate) async fn merge_attempt(
    st: &AppState,
    id: &str,
    input: &MergeRequest,
    merger: Merger,
) -> Result<Result<MergeResult, Refusal>, ApiError> {
    let st = st.clone();
    // One merge of an attempt at a time (PDT-297): PDT's own merge once CI passes and PR notices' merge again come
    // together, and the second must see what the first did.
    let lock = merge_lock(id);
    let _merging = lock.lock().await;
    let info = load_attempt(&st, id).await?;
    let automated = merger == Merger::Automated;
    // What the forge has now (PDT-181): a PR that merged a moment ago (the auto-merge an earlier merge turned on) must not
    // look like no PR, which would merge the branch locally a second time.
    let read =
        info.attempt.state != AttemptState::Active || !automated || crate::github::refresh_attempt(&st, &info).await;
    if info.attempt.state == AttemptState::Active
        && let Some(pr) = crate::github::watched_pr(&st, &info.attempt.id).filter(|p| p.state == PrState::Merged)
    {
        return Ok(Ok(pr_merged(&st, &info, pr.number, input, merger).await?));
    }
    let policy = st.store.get_project_settings(&info.project_id).await?.policy;
    let ticket = st.store.get_ticket_summary(&info.ticket_id).await?;
    let labels = ticket.as_ref().map(|t| t.labels.as_slice()).unwrap_or_default();
    let approved = merger == Merger::Automated && policy.needs_approval(labels) && approved_at_head(&st, &info).await?;
    // A merge PDT holds (PDT-297) was let through when it was asked for: merging it once CI passes is that merge, as a
    // forge's auto-merge would be, whoever asked.
    let held = crate::github::watched_pr(&st, &info.attempt.id).is_some_and(|p| p.merge_held);
    let standing = automated && held && info.merge_requested && policy.merge_by != MergeBy::External;
    if !standing && let Err(refusal) = may_merge(&policy, merger, approved, labels) {
        let reason = refusal.message(&policy).into();
        return Ok(Err(Refusal { code: refusal.code(), reason, fixable: false }));
    }
    // A workflow or an agent doesn't merge while an agent's question to the user about the ticket is open (PDT-628);
    // the user's own merge is theirs to make.
    if automated
        && let Some(reason) = crate::workflow::hold::held(&st, &[&info.ticket_id]).await.map_err(ApiError::internal)?
    {
        let reason = format!("{reason}. Answer it in the Inbox, or merge it yourself");
        return Ok(Err(Refusal { code: codes::QUESTION_OPEN, reason, fixable: false }));
    }
    let p = preview(&st, &info, input.base.as_deref().filter(|_| merger == Merger::User)).await?;
    match p.problem {
        None => {}
        Some(MergeProblem::Retargeted) => {
            let n = p.pr.as_ref().map_or(0, |pr| pr.number);
            let reason = format!(
                "PR #{n} now merges into {}, not {} (the branch this work started from and was reviewed against): \
                 the user merges it into {} with Merge…, or it is retargeted back to {}",
                p.base, p.attempt_base, p.base, p.attempt_base
            );
            return Ok(Err(Refusal { code: codes::RETARGETED, reason, fixable: false }));
        }
        // Held by PDT (PDT-297): an automated merge is what merges it.
        Some(MergeProblem::PrQueued) if automated && held => {}
        // Already set to merge (a person, or PR notices, got there first): for a workflow that is what it asked.
        Some(MergeProblem::PrQueued) if automated => {
            record_merge(&st, &info, input, None).await?;
            return Ok(Ok(MergeResult { outcome: MergeOutcome::Queued, commit: None }));
        }
        Some(MergeProblem::PrNotMergeable) => {
            let draft = crate::github::watched_pr(&st, &info.attempt.id).is_none_or(|pr| pr.draft);
            if draft {
                let reason = "the pull request is a draft; mark it ready for review first".into();
                return Ok(Err(Refusal { code: codes::MERGE_BLOCKED, reason, fixable: false }));
            }
            let reason = "the pull request conflicts with its base; merge the base branch in, resolve the conflicts \
                          and push"
                .into();
            return Ok(Err(Refusal { code: codes::MERGE_BLOCKED, reason, fixable: true }));
        }
        Some(problem) => {
            let fixable = matches!(problem, MergeProblem::Conflict | MergeProblem::Dirty);
            return Ok(Err(Refusal::blocked(problem, fixable)));
        }
    }
    if let Some(pr) = &p.pr {
        // A person's merge records the base it confirmed (none when the pull request targets the attempt's base);
        // an automated one keeps what the person confirmed.
        let confirmed = (merger == Merger::User).then(|| (p.base != p.attempt_base).then_some(p.base.as_str()));
        let forge = crate::forge::project_forge(&st, &info.project_id, &info.repo_path).await.ok_or_else(|| {
            ApiError::conflict(codes::MERGE_FAILED, "the project no longer has a forge to merge the pull request")
        })?;
        // The pull request merges only at the branch's own head (PDT-882): one whose head is another commit may be
        // someone else's from a branch of the same name. The forge merges it only while its head is still that one.
        let merge_head = match pr_at_branch_head(&st, &info, pr.local).await? {
            Ok(head) => head,
            Err(reason) => return Ok(Err(Refusal { code: codes::MERGE_BLOCKED, reason, fixable: false })),
        };
        // A workflow's or an agent's merge waits for green CI (PDT-151), whatever the repository's branch protection
        // asks: a forge's auto-merge (GitHub's) merges at once where nothing is required. On a forge that doesn't hold merges for
        // required checks, it always waits (PDT-176), for every CI provider (PDT-242).
        let providers = crate::ci::project_ci(&st, &info.project_id, &info.repo_path, Some(&forge)).await;
        let settings = crate::github::merge_settings(&st, &forge, &p.base).await;
        let name = if pr.local { format!("change request #{}", pr.number) } else { format!("PR #{}", pr.number) };
        // Whether the forge can hold a merge until its checks pass (PDT-297): a GitHub repository may not allow
        // auto-merge. Unknown: as it could.
        let can_hold = settings.is_none_or(|s| s.auto_merge);
        // The local forge holds a merge for its own CI only (PDT-242): with other providers PDT waits for them too.
        let holds = forge.caps().required_checks
            && can_hold
            && (forge.kind != ForgeKind::LOCAL || providers.iter().all(|p| p.id() == pdt_core::pr::LOCAL_CI));
        // Where the forge can't hold it, a person's merge waits for CI too: PDT merges it once CI passes.
        let no_ci = if (automated && (policy.require_green_ci || !holds)) || !can_hold {
            match ci_gate(&st, &info, &forge, &providers)
                .await
                .map_err(|m| ApiError::conflict(codes::CI_UNREADABLE, m))?
            {
                CiGate::Passed => false,
                CiGate::NoCi => automated,
                CiGate::Pending(_) | CiGate::Failed(_) if !automated => {
                    let why = format!("{} doesn't allow auto-merge", forge.repo);
                    return Ok(Ok(hold_merge(&st, &info, input, confirmed, &name, &why).await?));
                }
                CiGate::Pending(reason) => return Ok(Err(Refusal { code: codes::CI_PENDING, reason, fixable: false })),
                CiGate::Failed(reason) => return Ok(Err(Refusal { code: codes::CI_FAILED, reason, fixable: true })),
            }
        } else {
            false
        };
        let strategy = match settings {
            Some(s) => MergeSettings { queue: s.queue && forge.caps().merge_queue, ..s }.strategy(),
            // Unknown: squash (with a merge queue the queue's own method applies whatever is asked).
            None => Some(MergeStrategy::Squash),
        };
        let (gh, repo, number) = (forge.api.clone(), forge.repo.clone(), pr.number);
        let head = merge_head.clone();
        match crate::routes::blocking(move || gh.merge_head(&repo, number, strategy, head.as_deref())).await? {
            Ok(()) => {}
            // The forge can't hold it for checks it doesn't require (PDT-297): PDT does.
            Err(ForgeError::NotReady(why)) => {
                return Ok(Ok(hold_merge(&st, &info, input, confirmed, &name, &why).await?));
            }
            Err(e) => return Err(merge_error(e)),
        }
        record_merge(&st, &info, input, confirmed).await?;
        if no_ci {
            let body = if pr.local {
                format!(
                    "Set change request #{} to merge without waiting for CI: the project has no `[ci]` command.",
                    pr.number
                )
            } else {
                format!("Set PR #{} to merge without waiting for CI: {}.", pr.number, no_ci_why(&providers))
            };
            if let Err(e) = st.store.add_comment_by(&info.ticket_id, &body, Actor::System, None, now_ms()).await {
                tracing::warn!(ticket = %info.ticket_key, error = %e, "could not note a merge without CI");
            }
        }
        crate::github::refresh_attempt(&st, &info).await;
        // The local forge merges here, at once when CI already passed (PDT-178).
        if pr.local && crate::start::end_if_merged(&st, &info).await {
            return Ok(Ok(MergeResult { outcome: MergeOutcome::Merged, commit: None }));
        }
        // Merged at once (a forge without auto-merge, or a pull request that could merge now): the attempt ends.
        if let Some(merged) = crate::github::watched_pr(&st, &info.attempt.id).filter(|p| p.state == PrState::Merged) {
            return Ok(Ok(pr_merged(&st, &info, merged.number, input, merger).await?));
        }
        return Ok(Ok(MergeResult { outcome: MergeOutcome::Queued, commit: None }));
    }
    if automated && let Some(refusal) = no_local_merge(&st, &info, read).await? {
        return Ok(Err(refusal));
    }
    let (key, title) = ticket.map(|t| (t.key, t.title)).unwrap_or_default();
    let repo = PathBuf::from(&info.repo_path);
    let (branch, base) = (info.attempt.branch.clone(), info.attempt.base_branch.clone());
    let squash = input.style == Some(MergeStyle::Squash);
    let message = if squash { squash_message(&key, &title, &branch) } else { merge_message(&branch, &title) };
    let outcome = crate::routes::blocking(move || pdt_git::merge_local(&repo, &branch, &base, &message, squash))
        .await?
        .map_err(|e| ApiError::conflict(codes::MERGE_FAILED, ApiError::from(e).to_string()))?;
    let commit = match outcome {
        pdt_git::MergeOutcome::Merged { commit } => commit,
        pdt_git::MergeOutcome::Conflict { .. } => return Ok(Err(Refusal::blocked(MergeProblem::Conflict, true))),
        pdt_git::MergeOutcome::BaseDirty { .. } => return Ok(Err(Refusal::blocked(MergeProblem::BaseDirty, false))),
        pdt_git::MergeOutcome::Nothing => return Ok(Err(Refusal::blocked(MergeProblem::Nothing, false))),
    };
    let repo = PathBuf::from(&info.repo_path);
    let branch_ref = format!("refs/heads/{}", info.attempt.branch);
    if let Ok(Some(head)) = tokio::task::spawn_blocking(move || pdt_git::rev_parse(&repo, &branch_ref)).await {
        st.store.set_attempt_head(&info.attempt.id, &head, true).await.log_warn("record the merged head");
    }
    let pr = crate::github::watched_pr(&st, &info.attempt.id).map(|p| p.number);
    // The user's own Merge… finishes the ticket itself; a workflow's or an agent's leaves it to Finish merged tickets,
    // as asked.
    if let Some(finish) = input.finish_on_merge {
        st.store.set_attempt_finish(&info.attempt.id, finish, input.delete_branch.unwrap_or(false)).await?;
    }
    let (actor, via) = match merger {
        Merger::User => (Actor::User, MergeVia::MergedHere),
        Merger::Automated => (Actor::System, MergeVia::Automated),
    };
    st.store.end_attempt(&info.attempt.id, AttemptState::Merged, actor, Some(via), pr, now_ms()).await?;
    Ok(Ok(MergeResult { outcome: MergeOutcome::Merged, commit: Some(commit) }))
}

/// The lock of attempt `id`'s merges ([`merge_attempt`]).
fn merge_lock(id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        std::sync::LazyLock::new(Default::default);
    let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    // Forget the ones nobody holds or waits for.
    locks.retain(|_, l| Arc::strong_count(l) > 1);
    locks.entry(id.to_string()).or_default().clone()
}

/// Sets the attempt's pull request (`name`) to merge where the forge can't hold it (PDT-297): PDT merges it itself once
/// CI on its head passes ([`merge_held`]). `why`: why the forge can't, for the ticket's comment.
async fn hold_merge(
    st: &AppState,
    info: &AttemptInfo,
    input: &MergeRequest,
    confirmed: Option<Option<&str>>,
    name: &str,
    why: &str,
) -> Result<MergeResult, ApiError> {
    record_merge(st, info, input, confirmed).await?;
    crate::github::hold(st, &info.attempt.id);
    let body = format!("{SHORT_NAME} merges {name} once its CI passes: {why}.");
    if let Err(e) = st.store.add_comment_by(&info.ticket_id, &body, Actor::System, None, now_ms()).await {
        tracing::warn!(ticket = %info.ticket_key, error = %e, "could not note a merge waiting for CI");
    }
    // Read again with the request recorded, so the pull request shows it is set to merge.
    let info = load_attempt(st, &info.attempt.id).await?;
    crate::github::refresh_attempt(st, &info).await;
    Ok(MergeResult { outcome: MergeOutcome::Queued, commit: None })
}

/// PDT's own auto-merge (PDT-297): CI passed on the attempt's pull request, which was set to merge where the forge
/// can't hold it, so PDT merges it now, as [`merge_attempt`] does for a workflow. A refusal other than CI still to
/// come goes on the ticket. Boxed: the PR poller starts it, and it reads the pull request again through the poller.
pub(crate) fn merge_held(st: AppState, attempt_id: String) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move { merge_held_now(&st, &attempt_id).await })
}

async fn merge_held_now(st: &AppState, attempt_id: &str) {
    let req = MergeRequest::default();
    let (ticket, why) = match merge_attempt(st, attempt_id, &req, Merger::Automated).await {
        Ok(Ok(r)) => {
            tracing::info!(attempt = attempt_id, outcome = ?r.outcome, "merged a pull request PDT held until CI passed");
            return;
        }
        // Another provider's CI still to come: its pass tries again.
        Ok(Err(r)) if r.code == codes::CI_PENDING => return,
        Ok(Err(r)) => (st.store.get_attempt(attempt_id).await.ok().flatten(), r.reason),
        Err(e) => (st.store.get_attempt(attempt_id).await.ok().flatten(), e.message().to_string()),
    };
    let Some(info) = ticket else { return };
    let pr = crate::github::watched_pr(st, attempt_id).map_or_else(|| "the pull request".into(), |p| p.name());
    let body = format!("{SHORT_NAME} couldn't merge {pr} once its CI passed: {why}");
    if let Err(e) = st.store.add_comment_by(&info.ticket_id, &body, Actor::System, None, now_ms()).await {
        tracing::warn!(ticket = %info.ticket_key, error = %e, "could not note a held merge that failed");
    }
}

/// The attempt's pull request merged already: the attempt ends as merge detection would end it (`detected`, with the
/// PR's number), so Finish merged tickets finishes the ticket as the merge asked, and nothing merges locally (PDT-181).
async fn pr_merged(
    st: &AppState,
    info: &AttemptInfo,
    pr: u32,
    input: &MergeRequest,
    merger: Merger,
) -> Result<MergeResult, ApiError> {
    if let Some(finish) = input.finish_on_merge {
        st.store.set_attempt_finish(&info.attempt.id, finish, input.delete_branch.unwrap_or(false)).await?;
    }
    let actor = if merger == Merger::User { Actor::User } else { Actor::System };
    let via = Some(MergeVia::Detected);
    st.store.end_attempt(&info.attempt.id, AttemptState::Merged, actor, via, Some(pr), now_ms()).await?;
    tracing::info!(ticket = %info.ticket_key, pr, "a merge found the attempt's pull request merged already");
    Ok(MergeResult { outcome: MergeOutcome::Merged, commit: None })
}

/// Why a workflow's or an agent's merge must not merge the branch locally (PDT-181), if it must not: the forge couldn't be
/// read (`read` false: a PR may be there), the attempt had a pull request (closed without merging), or the project's
/// attempts merge through pull requests (an earlier one merged through one).
async fn no_local_merge(st: &AppState, info: &AttemptInfo, read: bool) -> Result<Option<Refusal>, ApiError> {
    if !read {
        let reason = format!("{SHORT_NAME} couldn't read the branch's pull request, so it won't merge it locally");
        return Ok(Some(Refusal { code: codes::PR_UNREADABLE, reason, fixable: false }));
    }
    if let Some(pr) = crate::github::watched_pr(st, &info.attempt.id) {
        let reason = match pr.state {
            PrState::Closed => {
                format!("{} was closed without merging; reopen it or open a new one, and merge that", pr.name())
            }
            _ => format!("the branch has {}, so it merges through that, not with a local merge", pr.name()),
        };
        return Ok(Some(Refusal { code: codes::MERGE_BLOCKED, reason, fixable: false }));
    }
    if st.store.project_merged_a_pr(&info.project_id).await? {
        let reason = "this project's tickets merge through pull requests, and the branch has none yet".into();
        return Ok(Some(Refusal { code: codes::MERGE_BLOCKED, reason, fixable: false }));
    }
    Ok(None)
}

/// Why a merge didn't wait for CI: none of the project's CI providers (`providers`) has CI set up for it.
fn no_ci_why(providers: &[Arc<dyn CiProvider>]) -> String {
    if providers.is_empty() {
        return "the project has no CI provider".into();
    }
    let names: Vec<&str> = providers.iter().map(|p| p.label()).collect();
    format!("the repository has no CI set up ({})", names.join(", "))
}

/// The CI gate of an automated merge of the attempt's open pull request (PDT-151): its head's CI read now, from every
/// one of the project's CI providers (PDT-242). A provider has CI to come when it is set up for the project (Buildkite's
/// pipelines, the local `[ci]` command) or the head (or the branch) has its configuration (GitHub Actions workflows), so
/// no run of it yet is CI still to come: green from one provider doesn't pass while another hasn't reported on the
/// head. A read that fails (the forge's, or a provider's) is an error (`ci_unreadable`), as a failing merge is: the
/// last look may be older than the head's CI, and no CI event would end a wait once it answers again.
async fn ci_gate(
    st: &AppState,
    info: &AttemptInfo,
    forge: &ProjectForge,
    providers: &[Arc<dyn CiProvider>],
) -> Result<CiGate, String> {
    crate::github::refresh_attempt(st, info).await;
    let name = forge.api.name();
    let Some((pr, errors)) = crate::github::head_ci(st, &info.attempt.id) else {
        return Err(format!("{SHORT_NAME} couldn't read the change request's CI from {name}"));
    };
    // A failed read keeps the last look, which may be older than the head's CI.
    if let Some(e) = &pr.error {
        return Err(format!("{SHORT_NAME} couldn't read the change request's CI from {name}: {e}"));
    }
    if let Some((id, e)) = errors.iter().next() {
        let label = providers.iter().find(|p| p.id() == id).map_or(id.as_str(), |p| p.label());
        return Err(format!("{SHORT_NAME} couldn't read {label}: {e}"));
    }
    let reported: Vec<String> =
        pr.ci.as_ref().map(|c| c.providers().into_iter().map(String::from).collect()).unwrap_or_default();
    let (has_ci, waiting_for) = expected_ci(info, &pr.head_sha, providers, &reported).await;
    Ok(match pdt_core::pr::ci_gate(&pr, pr.ci.as_ref(), has_ci) {
        CiGate::Passed | CiGate::NoCi if let Some(label) = waiting_for => CiGate::Pending(format!(
            "{label} hasn't reported on {} at {} yet",
            pr.name(),
            pdt_core::ci_retry::short_sha(&pr.head_sha)
        )),
        gate => gate,
    })
}

/// Whether the repository has CI from any of `providers`, and the first of those with CI that hasn't `reported` on
/// `head` yet (its label).
async fn expected_ci(
    info: &AttemptInfo,
    head: &str,
    providers: &[Arc<dyn CiProvider>],
    reported: &[String],
) -> (bool, Option<String>) {
    let mut has_ci = false;
    let mut waiting = None;
    for p in providers {
        let has = match p.config_paths() {
            CiConfig::Known(known) => known,
            CiConfig::Paths(dirs) => {
                let repo = PathBuf::from(&info.repo_path);
                let (head, branch) = (head.to_string(), format!("refs/heads/{}", info.attempt.branch));
                tokio::task::spawn_blocking(move || {
                    [head, branch].iter().any(|rev| dirs.iter().any(|d| pdt_git::has_files_under(&repo, rev, d)))
                })
                .await
                .unwrap_or(true)
            }
        };
        has_ci |= has;
        if has && waiting.is_none() && !reported.iter().any(|r| r == p.id()) {
            waiting = Some(p.label().to_string());
        }
    }
    (has_ci, waiting)
}

/// `POST /api/attempts/{id}/ask-agent`: asks the coder session to clear what stops the merge: merge the base in and
/// resolve the conflicts, or open a pull request (a project that merges through them).
pub(crate) async fn ask_agent(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<FeedbackResult>, ApiError> {
    let info = load_attempt(&st, &id).await?;
    let p = preview(&st, &info, None).await?;
    let text = match p.problem {
        Some(MergeProblem::Conflict) => conflict_message(&p.branch, &p.base, &p.conflicts),
        Some(MergeProblem::NoPr) => open_pr_message(&p.branch, &p.base),
        _ => return Err(ApiError::conflict(codes::NOTHING_TO_ASK, "nothing the agent can fix stops this merge")),
    };
    let wid = info
        .attempt
        .worktree_id
        .clone()
        .ok_or_else(|| ApiError::conflict(codes::WORKTREE_MISSING, "the worktree is gone"))?;
    let wt = st
        .store
        .get_worktree(&wid)
        .await?
        .ok_or_else(|| ApiError::conflict(codes::WORKTREE_MISSING, "the worktree is gone"))?;
    let session = coder_session(&st, &wt, Some(&info)).await?;
    deliver(&st, &session, &text).await?;
    Ok(Json(FeedbackResult { session_id: session.id, sent: 0 }))
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{get, patch, post};
    axum::Router::new()
        .route("/worktrees/{id}/changes", get(changes))
        .route("/worktrees/{id}/changes/file", get(file))
        .route("/worktrees/{id}/comments", get(list_comments).post(create_comment))
        .route("/worktrees/{id}/feedback", post(feedback))
        .route("/review-comments/{id}", patch(update_comment).delete(delete_comment))
        .route("/attempts/{id}/approve", post(approve))
        .route("/attempts/{id}/merge", get(merge_preview).post(merge))
        .route("/attempts/{id}/ask-agent", post(ask_agent))
}
