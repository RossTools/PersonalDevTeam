//! The conversation API routes and their handlers.

use super::live::conv;
use super::terminal::{close_terminal, open_terminal, switch_mode};
use super::{
    Conv, PAGE, Sender, acp_agent, adapter_error, adapter_for, conversation_session, login_path_env, scrubbed,
    send_message,
};
use crate::error::{ApiError, OrNotFound, codes};
use crate::extract::ApiPath;
use crate::extract::ApiQuery;
use crate::routes::AppState;
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use pdt_agents::adapter::{AdapterError, OpenSpec};
use pdt_core::conversation::draft::{DRAFT_PROMPT, TicketDraft, draft_schema};
use pdt_core::conversation::{
    AgentCapabilities, AgentEvent, AnswerRequest, ConversationServerMessage, OUTPUT_PREVIEW, PendingMessage,
    PermissionMode, SendMessage, TAIL,
};
use pdt_core::session::AcpAgentId;
use pdt_core::session::{AgentKind, Session};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tokio::sync::broadcast;

#[derive(serde::Deserialize)]
pub(crate) struct EventsQuery {
    #[serde(default)]
    after: Option<i64>,
    #[serde(default)]
    limit: Option<i64>,
    /// The newest `last` events instead (oldest first); `after` and `limit` are ignored.
    #[serde(default)]
    last: Option<i64>,
    /// The `limit` events just before this `pos` instead (oldest first), long tool output cut to a preview: a viewer
    /// paging back from the latest.
    #[serde(default)]
    before: Option<i64>,
    /// One item's event as it is now, whole (`[]` when there is none): a tool call's output a page cut.
    #[serde(default)]
    item: Option<String>,
}

/// `GET /api/sessions/{id}/events`: the stored events (JSON), or the live stream (WebSocket upgrade).
pub(crate) async fn events(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<EventsQuery>,
    revoke: crate::identity_guard::Revoke,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let session = conversation_session(&st, &id).await?;
    let after = q.after.unwrap_or(0).max(0);
    match ws {
        Ok(ws) => {
            let c = conv(&st, &session).await?;
            Ok(ws.on_upgrade(move |socket| revoke.guard(stream(st, c, socket, after))).into_response())
        }
        Err(_) if let Some(item) = q.item => {
            Ok(Json(st.store.session_event_of_item(&id, &item).await?.into_iter().collect::<Vec<_>>()).into_response())
        }
        Err(_) if let Some(before) = q.before => {
            let page = st.store.session_events_before(&id, before, q.limit.unwrap_or(TAIL).clamp(1, PAGE)).await?;
            Ok(Json(page.into_iter().map(|e| e.preview(OUTPUT_PREVIEW)).collect::<Vec<_>>()).into_response())
        }
        Err(_) if let Some(last) = q.last => {
            Ok(Json(st.store.recent_session_events(&id, last.clamp(1, PAGE)).await?).into_response())
        }
        Err(_) => {
            let limit = q.limit.unwrap_or(PAGE).clamp(1, PAGE * 2);
            Ok(Json(st.store.list_session_events(&id, after, limit).await?).into_response())
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct LastEventsQuery {
    /// Session ids, comma-separated.
    ids: String,
    #[serde(default)]
    last: Option<i64>,
}

/// How many sessions one `GET /api/sessions/last-events` reads at most.
const LAST_EVENTS_SESSIONS: usize = 100;

/// `GET /api/sessions/last-events?ids=a,b&last=n`: each session's newest `last` stored events (oldest first), by id,
/// in one request (the phone's tab overview has a card per conversation). Sessions without events are left out.
pub(crate) async fn last_events(
    State(st): State<AppState>,
    ApiQuery(q): ApiQuery<LastEventsQuery>,
) -> Result<Json<std::collections::BTreeMap<String, Vec<pdt_core::conversation::ConversationEvent>>>, ApiError> {
    let last = q.last.unwrap_or(TAIL).clamp(1, PAGE);
    let mut out = std::collections::BTreeMap::new();
    for id in q.ids.split(',').map(str::trim).filter(|i| !i.is_empty()).take(LAST_EVENTS_SESSIONS) {
        let events = st.store.recent_session_events(id, last).await?;
        if !events.is_empty() {
            out.insert(id.to_string(), events);
        }
    }
    Ok(Json(out))
}

/// A tool call whose output is sent as a preview.
fn long_output(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::ToolCall { output: Some(o), .. } if o.len() > OUTPUT_PREVIEW)
}

/// Sends a frame; an event's long tool output goes as a preview (`OUTPUT_PREVIEW`), the rest fetched when wanted.
async fn send_frame(socket: &mut WebSocket, m: &ConversationServerMessage) -> bool {
    let text = match m {
        ConversationServerMessage::Event { event } if long_output(&event.event) => {
            serde_json::to_string(&ConversationServerMessage::Event { event: event.clone().preview(OUTPUT_PREVIEW) })
        }
        _ => serde_json::to_string(m),
    };
    match text {
        Ok(text) => socket.send(Message::Text(text.into())).await.is_ok(),
        Err(_) => true,
    }
}

/// Replays stored events after `after` (only the latest `TAIL` when there are more, or `after` is 0), then the state
/// and any streaming text, then live frames.
async fn stream(st: AppState, c: Arc<Conv>, mut socket: WebSocket, after: i64) {
    // Subscribed before the replay, so nothing that happens during it is missed (duplicates are skipped by seq).
    let mut rx = c.tx.subscribe();
    let mut shutdown = st.sessions.resume_changed.subscribe();
    let mut last = after;
    if !replay(&st, &c.id, &mut socket, &mut last).await {
        return;
    }
    let (state, partial) = {
        let s = c.state();
        let r = st.store.redactor();
        (s.snapshot(), s.partial.iter().map(|(k, (f, t))| (k.clone(), *f, r.string(t))).collect::<Vec<_>>())
    };
    if !send_frame(&mut socket, &ConversationServerMessage::State { state }).await {
        return;
    }
    for (item_id, field, text) in partial {
        if !send_frame(&mut socket, &ConversationServerMessage::Delta { item_id, field, text }).await {
            return;
        }
    }
    if !send_frame(&mut socket, &ConversationServerMessage::Ready {}).await {
        return;
    }
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Ok(ConversationServerMessage::Event { event }) if event.seq <= last => {}
                Ok(m) => {
                    if let ConversationServerMessage::Event { event } = &m {
                        last = event.seq;
                    }
                    if !send_frame(&mut socket, &m).await {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Too slow to keep up: catch up from the store.
                    if !replay(&st, &c.id, &mut socket, &mut last).await {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
            _ = shutdown.changed() => {
                if st.shutting_down.load(Ordering::SeqCst) {
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
            }
        }
    }
}

/// Sends the events after `last`, or, when there are more than `TAIL` of them or `last` is 0, a `tail` frame and the
/// latest `TAIL` events by place (PDT-630: a long conversation opens on its latest messages, not its whole history).
async fn replay(st: &AppState, id: &str, socket: &mut WebSocket, last: &mut i64) -> bool {
    let read = async {
        if *last > 0 {
            let page = st.store.list_session_events(id, *last, TAIL + 1).await?;
            if page.len() as i64 <= TAIL {
                return Ok((None, page));
            }
        }
        let mut page = st.store.recent_session_events(id, TAIL + 1).await?;
        let earlier = page.len() as i64 > TAIL;
        if earlier {
            page.remove(0);
        }
        let from = page.first().map_or(0, |e| e.pos);
        // Sent in seq order, like any replay: a connection that drops part way asks again for what came after the
        // highest seq it got, and gets the rest.
        page.sort_by_key(|e| e.seq);
        Ok::<_, pdt_store::StoreError>((Some(ConversationServerMessage::Tail { from, earlier }), page))
    };
    let (tail, page) = match read.await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(session = %id, error = %e, "could not read conversation events");
            return false;
        }
    };
    if let Some(tail) = tail
        && !send_frame(socket, &tail).await
    {
        return false;
    }
    for event in page {
        *last = (*last).max(event.seq);
        if !send_frame(socket, &ConversationServerMessage::Event { event }).await {
            return false;
        }
    }
    true
}

/// `POST /api/sessions/{id}/messages`.
pub(crate) async fn post_message(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<SendMessage>, JsonRejection>,
) -> Result<(StatusCode, Json<PendingMessage>), ApiError> {
    let Json(body) = payload?;
    let session = conversation_session(&st, &id).await?;
    let images = body.images.unwrap_or_default();
    let pending =
        send_message(&st, &session, &body.text, &images, body.delivery.unwrap_or_default(), Sender::User, None).await?;
    crate::pm::user_wrote(&st, &session, &body.text).await;
    crate::sessions::user_wrote(&st, &session, &body.text).await;
    Ok((StatusCode::ACCEPTED, Json(pending)))
}

/// `POST /api/sessions/{id}/requests/{requestId}`.
pub(crate) async fn post_answer(
    State(st): State<AppState>,
    ApiPath((id, request_id)): ApiPath<(String, String)>,
    headers: axum::http::HeaderMap,
    payload: Result<Json<AnswerRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(body) = payload?;
    let from_ui = crate::untrusted::from_ui(&st, &headers)?;
    let session = conversation_session(&st, &id).await?;
    // Its Inbox item, for `inbox.answered` (PDT-364).
    let item_id = format!("approval:{}:{request_id}", session.id);
    let item = crate::inbox::approvals(&st, Some(&session.project_id)).await?.into_iter().find(|i| i.id == item_id);
    answer_request(&st, &session, &request_id, &body.answer, body.rows.as_deref(), from_ui).await?;
    // The user's own answer: a yes to a call PDT held for them is good for that call (PDT-201), when it came from PDT's
    // web client and not an agent's curl (PDT-204).
    let approved = from_ui && matches!(body.answer, pdt_core::conversation::Answer::Approve { .. });
    st.grants.answered(&session.id, &request_id, approved);
    // Told after the grant: the agent's call may already be checking it.
    if let Some(item) = item {
        use pdt_core::conversation::Answer;
        let (choice, text) = match &body.answer {
            Answer::Approve { always: true } => ("allow_always", None),
            Answer::Approve { .. } => ("allow", None),
            Answer::Deny { message } => ("deny", message.clone()),
            Answer::Question { answers } => {
                ("answer", Some(answers.values().map(|a| a.join(", ")).collect::<Vec<_>>().join("\n")))
            }
            Answer::Plan { approve, feedback, .. } => {
                (if *approve { "approve" } else { "keep_planning" }, feedback.clone())
            }
            #[allow(unreachable_patterns)]
            _ => ("answer", None),
        };
        let by = if from_ui { "user" } else { "agent" };
        crate::workflow::sensors::inbox_answered(
            &st,
            &item,
            Some(choice),
            text.as_deref(),
            by,
            crate::inbox::answer_source(&headers),
        )
        .await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Answers one of a live conversation's open requests (or one of PDT's own, [`super::held`]). `rows`: the rows an
/// Allow of one of PDT's cards with rows keeps. `by_user`: the user gave the answer.
pub(crate) async fn answer_request(
    st: &AppState,
    session: &Session,
    request_id: &str,
    answer: &pdt_core::conversation::Answer,
    rows: Option<&[u32]>,
    by_user: bool,
) -> Result<(), ApiError> {
    if super::held::is_held(request_id) {
        return super::held::answer(st, &session.id, request_id, answer, by_user, rows);
    }
    if rows.is_some() {
        return Err(ApiError::invalid("only one of PDT's requests with rows keeps rows"));
    }
    let c = conv(st, session).await?;
    let live = c.current_live().await.ok_or_else(|| adapter_error(AdapterError::RequestClosed))?;
    live.answer(request_id, answer).await.map_err(adapter_error)?;
    c.state().last_active = Instant::now();
    Ok(())
}

/// `POST /api/sessions/{id}/ticket-draft`: Make ticket's draft. A hidden one-turn side request forks the
/// saved conversation (Claude: `--fork-session --no-session-persistence`; Codex: an ephemeral `thread/fork`), asks
/// for a title and description with no tools, and saves nothing; the conversation and its process are untouched.
/// Only the user's click sends it, and nothing retries.
pub(crate) async fn ticket_draft(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<TicketDraft>, ApiError> {
    let session = conversation_session(&st, &id).await?;
    if let Some(agent @ (AgentKind::Devin | AgentKind::Acp(_))) = session.agent {
        // ACP has no fork: a side request would land in the conversation itself.
        let name = match agent {
            AgentKind::Acp(_) => acp_agent(&st, agent).await.map(|d| d.label).unwrap_or_else(|_| "ACP".into()),
            _ => agent.label().to_string(),
        };
        return Err(ApiError::conflict(
            codes::DRAFT_UNSUPPORTED,
            format!("Make ticket is not available for {name} conversations yet"),
        ));
    }
    let adapter = adapter_for(&st, session.agent).await?;
    let creds = crate::sessions::credentials_for(&st, &session.project_id).await?;
    let (program, saved) = match session.agent {
        Some(AgentKind::Codex) => (st.agent_platform().await.codex_program, session.external_session_id.is_some()),
        _ => {
            let on_disk = pdt_agents::launch::claude_conversation_saved(
                st.platform.claude_config_dir.as_deref(),
                &session.cwd,
                session.claude_conversation_id(),
            )
            .await;
            (
                st.agent_platform().await.claude_program,
                on_disk && st.store.last_session_event_seq(&session.id).await? > 0,
            )
        }
    };
    if !saved {
        return Err(ApiError::conflict(
            codes::NOTHING_TO_DRAFT,
            "the agent has no conversation to draft a ticket from yet",
        ));
    }
    let spec = OpenSpec {
        session_id: session.id.clone(),
        external_id: session.external_session_id.clone(),
        resume: true,
        cwd: PathBuf::from(&session.cwd),
        program,
        search_path: st.platform.login_path.clone(),
        model: st.store.get_host_settings().await?.model_for(session.agent, session.model.as_deref()),
        permission_mode: PermissionMode::Ask,
        env: login_path_env(&st),
        env_remove: scrubbed(creds),
        // The fork carries the conversation as it is; the side request adds nothing to it.
        instructions: None,
        config_file: None,
        import_after: None,
        mcp: None,
    };
    let answer = adapter.draft(spec, DRAFT_PROMPT, &draft_schema()).await.map_err(|e| match e {
        AdapterError::Timeout => ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            codes::DRAFT_TIMEOUT,
            "the agent took too long to draft a ticket",
        ),
        e => adapter_error(e),
    })?;
    TicketDraft::from_value(&answer)
        .map(Json)
        .ok_or_else(|| ApiError::upstream(codes::AGENT_ERROR, "the agent's answer was not a ticket draft"))
}

/// `POST /api/sessions/{id}/interrupt`: stops the running turn (nothing to do when none runs).
pub(crate) async fn post_interrupt(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let session = conversation_session(&st, &id).await?;
    let c = conv(&st, &session).await?;
    let running = {
        let s = c.state();
        s.turn_running || !s.pending.is_empty()
    };
    if running && let Some(live) = c.current_live().await {
        match live.interrupt().await {
            Ok(()) | Err(AdapterError::NotRunning) => {}
            Err(e) => return Err(adapter_error(e)),
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/agents/{agent}/capabilities`.
pub(crate) async fn capabilities(
    State(st): State<AppState>,
    ApiPath(agent): ApiPath<String>,
) -> Result<Json<AgentCapabilities>, ApiError> {
    // An ACP agent only when the host has it: the path is outside input, and parsing interns the id.
    let mut acp_modes = None;
    if let Some(id) = agent.strip_prefix(AcpAgentId::PREFIX) {
        let host = st.store.get_host_settings().await?;
        let Some(def) = pdt_core::acp_agent::find(&host.acp_agents, id) else {
            return Err(ApiError::not_found("agent"));
        };
        acp_modes = Some(def.offered_modes());
    }
    let agent = AgentKind::parse(&agent).or_404("agent")?;
    let known = st.conversations.caps.lock().unwrap_or_else(|e| e.into_inner()).get(&agent).cloned();
    let known = known.or_else(|| match agent {
        AgentKind::Codex => st.conversations.codex.get().and_then(|s| s.capabilities()),
        AgentKind::Claude | AgentKind::Devin | AgentKind::Acp(_) => None,
    });
    Ok(Json(known.unwrap_or_else(|| AgentCapabilities {
        conversation: true,
        permission_modes: match agent {
            AgentKind::Devin => pdt_core::conversation::devin::DEVIN_MODES.to_vec(),
            _ => acp_modes.unwrap_or_else(|| PermissionMode::ALL.to_vec()),
        },
        ..Default::default()
    })))
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/sessions/last-events", get(last_events))
        .route("/sessions/{id}/events", get(events))
        .route("/sessions/{id}/messages", post(post_message))
        .route("/sessions/{id}/requests/{request_id}", post(post_answer))
        .route("/sessions/{id}/interrupt", post(post_interrupt))
        .route("/sessions/{id}/ticket-draft", post(ticket_draft))
        .route("/sessions/{id}/mode", post(switch_mode))
        .route("/sessions/{id}/terminal", post(open_terminal).delete(close_terminal))
        .route("/agents/{agent}/capabilities", get(capabilities))
}
