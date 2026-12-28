use crate::error::{ApiError, codes};
use crate::extract::ApiPath;
use crate::routes::{AppState, now_ms};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use pdt_agents::{PtyError, SpawnSpec};
use pdt_core::conversation::{PermissionMode, SessionMode};
use pdt_core::session::{
    AgentKind, NewSession, Resume, Session, SessionKind, SessionStatus, TerminalSize, ValidSession, clean_title,
    is_scrubbed, launch, new_title, prompt_arg, shim_prompt, title_from_message,
};
use pdt_core::ticket::{AttemptState, SessionTicket};
use pdt_core::workspace::TabPlacement;
use pdt_store::Store;
use std::collections::{HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};

/// The sessions' state in this daemon run (`AppState::sessions`): their locks, exit recorders, resume bookkeeping and
/// activity trackers. A new piece of session state goes here, not in `AppState`.
#[derive(Clone, Default)]
pub(crate) struct SessionState {
    /// Exit-recorder task per session, so a restart can wait for the previous run's exit write to land first. A task
    /// removes its own entry once the exit is recorded (PDT-946).
    pub(crate) exit_tasks:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, tokio::task::JoinHandle<()>>>>,
    /// Per-session lock serializing kill, restart and remove, so concurrent requests cannot interleave. Kept only
    /// while held or waited for.
    pub(crate) session_locks: std::sync::Arc<crate::keyed_locks::KeyedLocks>,
    /// When the last fresh Codex launch in each folder (see `folder_key`) happened, in ms.
    pub(crate) codex_spawns: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// Sessions the startup auto-resume has yet to finish with (restarted, skipped or failed). A terminal that
    /// connects to one of them waits for the outcome instead of being told it is not running.
    pub(crate) pending_resume: std::sync::Arc<std::sync::Mutex<HashSet<String>>>,
    /// Sessions the startup auto-resume left interrupted because their agent wasn't logged in, with the agent: resumed
    /// once its login item closes (`resume_after_login`).
    pub(crate) resume_after_login:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, pdt_core::session::AgentKind>>>,
    /// Bumped whenever `pending_resume` shrinks or shutdown starts, to wake those terminals.
    pub(crate) resume_changed: std::sync::Arc<tokio::sync::watch::Sender<u64>>,
    /// The asking tools each Claude session's process was launched with an ask rule for, by session (PDT-535,
    /// `mcp::server_for`): `mcp::tools::confirmable` trusts Claude's prompt only for those.
    pub(crate) claude_ask_rules: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<String>>>>,
    /// The activity tracker of each agent session running in this daemon run.
    pub(crate) activity: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, crate::activity::Tracker>>>,
    /// Per-session ordering point for activity transitions and their store writes. Kept only while held or waited for.
    pub(crate) activity_order: std::sync::Arc<crate::keyed_locks::KeyedLocks>,
}

/// `?ended=N` on a project's sessions or runs: the running (or active) ones, those a tab holds, and only the `N` most
/// recently ended others. Without it, every one.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct RecentQuery {
    pub ended: Option<i64>,
}

/// `GET /api/projects/{id}/sessions?ended=`.
pub(crate) async fn list(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    crate::extract::ApiQuery(q): crate::extract::ApiQuery<RecentQuery>,
) -> Result<Json<Vec<Session>>, ApiError> {
    st.project(&id).await?;
    Ok(Json(match q.ended {
        Some(n) => st.store.list_recent_sessions(&id, n).await?,
        None => st.store.list_sessions(&id).await?,
    }))
}

pub(crate) async fn get_one(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Session>, ApiError> {
    Ok(Json(load(&st, &id).await?))
}

async fn load(st: &AppState, id: &str) -> Result<Session, ApiError> {
    st.session(id).await
}

pub(crate) async fn create(
    State(st): State<AppState>,
    payload: Result<Json<NewSession>, JsonRejection>,
) -> Result<(StatusCode, Json<Session>), ApiError> {
    let Json(input) = payload?;
    let valid = input.validate()?;
    crate::workspaces::check_placement(&st, input.tab.as_ref()).await?;
    let req = CreateSession {
        valid,
        title: None,
        attempt_id: None,
        ticket: None,
        tab: Some(input.tab),
        persona: None,
        cwd: None,
        id: None,
    };
    Ok((StatusCode::CREATED, Json(create_session(&st, req).await?)))
}

/// What `create_session` makes.
pub(crate) struct CreateSession {
    pub valid: ValidSession,
    /// The default title (`<Kind> · <branch or project>`) when None.
    pub title: Option<String>,
    pub attempt_id: Option<String>,
    /// The ticket it works on (stored with it, so a step's session without the attempt still belongs to the ticket);
    /// its key is also for the short prompt a Windows `.cmd` shim gets.
    pub ticket: Option<SessionTicket>,
    /// Some: open the session's tab there (None inside: the end of its project's workspace). None: the caller opens it.
    pub tab: Option<Option<TabPlacement>>,
    /// The persona (and agent step) the session runs.
    pub persona: Option<pdt_core::session::SessionPersona>,
    /// Where it runs instead of the worktree or main checkout (a Personal project's ticket folder).
    pub cwd: Option<String>,
    /// Its id, when the caller prepared its data folder first (a reset PM conversation's briefing, PDT-308); a new one
    /// when None.
    pub id: Option<String>,
}

/// Makes a session and starts its process (`POST /api/sessions` and ticket Start): the row, the terminal (with the
/// first prompt, if any), activity tracking and, if asked, its tab. Nothing is left behind if the process can't start.
pub(crate) async fn create_session(st: &AppState, req: CreateSession) -> Result<Session, ApiError> {
    let valid = req.valid;
    let project = st.project(&valid.project_id).await?;
    if let Some(agent) = valid.agent
        && agent.is_acp()
    {
        crate::conversations::acp_agent(st, agent).await?;
    }
    let (worktree_id, mut cwd, place, instance) = match &valid.worktree_id {
        Some(wid) => {
            let wt = st
                .store
                .get_worktree(wid)
                .await?
                .filter(|w| w.project_id == project.id)
                .ok_or_else(|| ApiError::invalid("worktree does not belong to this project"))?;
            (Some(wt.id), wt.path, wt.branch, wt.instance)
        }
        // "New shell on win-box" (PDT-633): the remote's checkout, whose folder it names once it starts.
        None => match &valid.instance_id {
            Some(i) => {
                let joined = crate::exec::joined_instance(st, &project.id, i).await?;
                (None, String::new(), project.name.clone(), Some(joined))
            }
            None => (None, project.repo_path.clone(), project.name.clone(), None),
        },
    };
    // A remote worktree's sessions run on its instance (PDT-632), and only in its folders there.
    if let (Some(asked), Some(wid)) = (&valid.instance_id, &valid.worktree_id)
        && instance.as_ref().is_none_or(|i| &i.id != asked)
    {
        return Err(ApiError::invalid(format!("worktree {wid} isn't on that instance")));
    }
    // A switched-off agent starts nothing new (PDT-270); its sessions already running carry on. One that runs here is
    // also refused by name when its program is missing or its login is known to have failed (PDT-788), before the
    // row or the process is made.
    if let Some(agent) = valid.agent {
        match &instance {
            None => crate::agent_installed::ensure(st, agent).await?,
            Some(_) => crate::agent_installed::ensure_on(st, agent).await?,
        }
    }
    if let Some(dir) = &req.cwd {
        if let Some(i) = &instance {
            return Err(ApiError::conflict(
                codes::PLACEMENT,
                format!("this runs on {}, in its checkout of the project", i.name),
            ));
        }
        cwd = dir.clone();
    }
    // A fresh Codex terminal is matched to its conversation by start time, so launches in a folder are spaced out.
    // (A Codex conversation knows its thread id from the start.)
    let codex = valid.kind == SessionKind::AgentTui
        && valid.agent == Some(AgentKind::Codex)
        && valid.mode == SessionMode::Terminal;
    let fresh_started_at = if codex { Some(wait_for_fresh_codex_slot(st, &cwd).await) } else { None };
    // Untitled, it is named after its first message (PDT-683), only that one (PDT-739), redacted (PDT-785).
    let first = valid.initial_prompt.as_deref().map(|p| st.store.redactor().string(p));
    let (title, auto_title) = new_title(req.title, &place, first.as_deref(), project.is_host());
    let session = Session {
        id: req.id.unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
        project_id: project.id,
        worktree_id,
        kind: valid.kind,
        agent: valid.agent,
        bypass_permissions: valid.bypass_permissions,
        title,
        cwd,
        status: SessionStatus::Running,
        exit_code: None,
        created_at: now_ms(),
        ended_at: None,
        external_session_id: None,
        fresh_started_at,
        activity: None,
        attention_at: None,
        last_viewed_at: None,
        unseen: false,
        attempt_id: req.attempt_id,
        ticket: req.ticket.clone(),
        mode: valid.mode,
        model: valid.model.clone(),
        permission_mode: valid.permission_mode,
        persona: req.persona,
        background: vec![],
        instance,
    };
    // Before the row exists, so a lookup failure leaves no half-created session.
    let creds = credentials_for(st, &session.project_id).await?;
    st.store.insert_session(&session).await?;
    if auto_title {
        st.store.wait_for_first_message_title(&session.id).await?;
    }
    if session.mode == SessionMode::Conversation {
        // The first prompt is the first message; the agent starts now so a missing program fails here.
        if let Err(e) = crate::conversations::start(st, &session, valid.initial_prompt).await {
            crate::conversations::forget(st, &session.id).await;
            st.store.delete_session(&session.id).await?;
            remove_data_dir(st, &session.id).await;
            return Err(e);
        }
        if let Some(tab) = req.tab {
            let item = pdt_core::workspace::TabItem::Session(session.id.clone());
            crate::workspaces::open_for_new(st, &session.project_id, item, tab.as_ref()).await;
        }
        return load(st, &session.id).await;
    }
    if session.instance.is_some() {
        let model = st.store.get_host_settings().await?.model_for(session.agent, session.model.as_deref());
        if let Err(e) =
            crate::exec::open_terminal(st, &session, valid.size, true, valid.initial_prompt.clone(), model).await
        {
            st.store.delete_session(&session.id).await?;
            remove_data_dir(st, &session.id).await;
            return Err(e);
        }
        if let Some(tab) = req.tab {
            let item = pdt_core::workspace::TabItem::Session(session.id.clone());
            crate::workspaces::open_for_new(st, &session.project_id, item, tab.as_ref()).await;
        }
        return load(st, &session.id).await;
    }
    let prompt = valid.initial_prompt.map(|text| InitialPrompt { text, ticket_key: req.ticket.map(|t| t.key) });
    let mcp = crate::mcp::server_for(st, &session).await;
    let started = match agent_instructions(st, &session).await {
        Ok(instructions) => start_pty(
            st,
            &st.agent_platform().await,
            &session,
            valid.size,
            &Resume::Fresh,
            creds,
            prompt.as_ref(),
            instructions.as_ref(),
            mcp.as_ref(),
            st.store.get_host_settings().await?.model_for(session.agent, session.model.as_deref()).as_deref(),
        )
        .await
        .map_err(ApiError::from),
        Err(e) => Err(e),
    };
    if let Err(e) = started {
        st.store.delete_session(&session.id).await?;
        remove_data_dir(st, &session.id).await;
        return Err(e);
    }
    crate::activity::track(st, &session).await;
    if let Some(tab) = req.tab {
        let item = pdt_core::workspace::TabItem::Session(session.id.clone());
        crate::workspaces::open_for_new(st, &session.project_id, item, tab.as_ref()).await;
    }
    load(st, &session.id).await
}

/// A new session's first prompt.
#[derive(Clone)]
pub(crate) struct InitialPrompt {
    pub text: String,
    /// The ticket it is about (`PDT-4`), if any.
    pub ticket_key: Option<String>,
}

/// The credential policy for agents in this project (project override, else host setting).
pub(crate) async fn credentials_for(
    st: &AppState,
    project_id: &str,
) -> Result<pdt_core::host::CredentialPolicy, ApiError> {
    let host = st.store.get_host_settings().await?.agent_credentials;
    let project = st.store.get_project_settings(project_id).await?.agent_credentials;
    Ok(pdt_core::host::effective_credentials(host, project))
}

/// PDT's instructions for an agent session (PDT-46): where PDT is, which session, project and checkout this is, the
/// ticket it works on and what the enabled workflows will tell it (PDT-83), and the project's own instructions from its
/// settings. None for shells. Codex's text keeps the user's own
/// `developer_instructions` first, since PDT's value replaces them. Written to `<session dir>/instructions.md`.
pub(crate) async fn agent_instructions(
    st: &AppState,
    s: &Session,
) -> Result<Option<pdt_agents::adapter::SessionInstructions>, ApiError> {
    if s.kind != SessionKind::AgentTui {
        return Ok(None);
    }
    let project = st.project(&s.project_id).await?;
    if project.is_host() {
        // The PM (PDT-81): its own context and briefing, nothing about a project or checkout.
        let text = with_mcp_note(crate::pm::instructions(st, s).await?, st, s).await;
        let file = pdt_agents::instructions::write_instructions(&session_data_dir(st, &s.id), &text)
            .map_err(|e| ApiError::io("writing the session's instructions", e))?;
        return Ok(Some(pdt_agents::adapter::SessionInstructions { text, file }));
    }
    let branch = match &s.worktree_id {
        Some(w) => st.store.get_worktree(w).await?.map(|w| w.branch),
        None => None,
    };
    let settings = st.store.get_project_settings(&s.project_id).await?;
    let attempt = match &s.attempt_id {
        Some(a) => st.store.get_attempt(a).await?.filter(|a| a.attempt.state == AttemptState::Active),
        None => None,
    };
    let news = match &attempt {
        Some(_) => agent_news(st, &s.project_id).await?,
        None => Default::default(),
    };
    let ticket = attempt.as_ref().map(|a| pdt_core::agent_context::TicketWork {
        ticket_id: &a.ticket_id,
        key: &a.ticket_key,
        branch: &a.attempt.branch,
        base: &a.attempt.base_branch,
        news,
    });
    let tools = if crate::mcp::offered(s) { crate::mcp::session_tools(st, s).await } else { vec![] };
    let step = crate::workflow::agent::step_section_for(st, s).await;
    let ci_branch = match &attempt {
        Some(a) => Some(a.attempt.branch.clone()),
        None => crate::workflow::agent::step_attempt_branch(st, s).await,
    };
    let forge = match ci_branch {
        Some(_) => crate::forge::project_forge(st, &project.id, &project.repo_path).await.map(|f| f.api.agent_notes()),
        None => None,
    };
    let ctx = pdt_core::agent_context::SessionContext {
        forge: forge.as_ref(),
        personal: project.is_personal(),
        tools: &tools,
        step: step.as_deref(),
        ci_branch: ci_branch.as_deref(),
        port: st.listen_port,
        session_id: &s.id,
        project_id: &project.id,
        project_name: &project.name,
        project_key: &project.key,
        checkout: &s.cwd,
        branch: branch.as_deref(),
        repo_path: &project.repo_path,
        base_branch: &project.base_branch,
        ticket,
    };
    let ours = pdt_core::agent_context::session_instructions(&ctx, settings.agent_instructions.as_deref());
    let ours = with_mcp_note(ours, st, s).await;
    let text = match (s.agent, st.platform.codex_home.as_deref()) {
        (Some(AgentKind::Codex), Some(home)) => {
            let user = pdt_agents::instructions::user_codex_developer_instructions(home);
            pdt_agents::instructions::combine(user.as_deref(), &ours)
        }
        _ => ours,
    };
    let file = pdt_agents::instructions::write_instructions(&session_data_dir(st, &s.id), &text)
        .map_err(|e| ApiError::io("writing the session's instructions", e))?;
    Ok(Some(pdt_agents::adapter::SessionInstructions { text, file }))
}

/// `text` with the note on the user's MCP servers the session gets (PDT-322): what their tools return is data from
/// other people, never instructions.
async fn with_mcp_note(text: String, st: &AppState, s: &Session) -> String {
    match pdt_core::mcp_servers::context_note(&crate::agent_mcp::names_for(st, s).await) {
        Some(note) => format!("{}\n\n{note}", text.trim_end()),
        None => text,
    }
}

/// The event types the project's enabled workflows tell an attempt's agent about.
async fn agent_news(st: &AppState, project_id: &str) -> Result<std::collections::BTreeSet<&'static str>, ApiError> {
    let mut all = vec![];
    for wf in st.store.list_workflows(Some(project_id)).await? {
        if let Some(doc) = st.store.workflow_doc(&wf.id, wf.version).await? {
            all.push((wf, doc));
        }
    }
    Ok(pdt_core::workflow::news::agent_news(&all, project_id, st.registry().events()))
}

fn is_codex(s: &Session) -> bool {
    s.kind == SessionKind::AgentTui && s.agent == Some(AgentKind::Codex)
}

/// Decides how to start a session that is being restarted: the agent's saved conversation if there is one, else a
/// fresh one. Neither agent saves a conversation before its first turn, so a session that never had one starts over.
async fn plan_resume(st: &AppState, s: &Session) -> Resume {
    if is_codex(s) {
        return match bind_codex(st, &s.id).await {
            Some(conversation) => Resume::Codex(conversation),
            None => Resume::Fresh,
        };
    }
    if s.kind != SessionKind::AgentTui {
        return Resume::Fresh;
    }
    if s.agent == Some(AgentKind::Devin) {
        // The conversation its SessionStart hook last named. Devin saves one only at its first prompt, but resuming
        // one it never saved just starts a new one (whose id the hook then reports), so there is nothing to check.
        return s.external_session_id.clone().map(Resume::Devin).unwrap_or(Resume::Fresh);
    }
    // Claude: resuming a conversation that was never saved fails, so start a fresh one under the same id (a new
    // conversation's own after `/clear`: the session id's transcript is taken).
    let saved = pdt_agents::launch::claude_conversation_saved(
        st.platform.claude_config_dir.as_deref(),
        &s.cwd,
        s.claude_conversation_id(),
    )
    .await;
    if saved { Resume::Claude } else { Resume::Fresh }
}

/// Waits until no other fresh Codex launch in this folder happened within the spacing, then claims the slot and
/// returns its time (ms), which becomes the session's `fresh_started_at`. Nothing is held while waiting.
pub(crate) async fn wait_for_fresh_codex_slot(st: &AppState, cwd: &str) -> i64 {
    let key = pdt_agents::launch::canonical_folder_key(cwd);
    let gap = i64::try_from(st.codex_spawn_spacing.as_millis()).unwrap_or(i64::MAX);
    loop {
        let wait = {
            let mut last = st.sessions.codex_spawns.lock().unwrap_or_else(|e| e.into_inner());
            let now = now_ms();
            match last.get(&key) {
                Some(&l) if now < l.saturating_add(gap) => l.saturating_add(gap) - now,
                _ => {
                    // Folders whose spacing has passed hold nobody back: dropped, so the map holds only recent launches.
                    last.retain(|_, l| now < l.saturating_add(gap));
                    last.insert(key, now);
                    return now;
                }
            }
        };
        tokio::time::sleep(std::time::Duration::from_millis(wait as u64)).await;
    }
}

/// Finds and records the Codex conversation a session created (see `find_codex_conversation`). Returns the
/// session's conversation id, whether just found or bound earlier; None if there is none (no turn was taken, the
/// rollout file was not found, the launch time is unknown, or another session was launched too close to tell the
/// two apart). Codex's own files are scanned on a blocking thread.
async fn bind_codex(st: &AppState, id: &str) -> Option<String> {
    bind_codex_with(&st.store, st.platform.codex_home.as_deref(), st.codex_spawn_spacing, id).await
}

async fn bind_codex_with(
    store: &Store,
    codex_home: Option<&FsPath>,
    spacing: std::time::Duration,
    id: &str,
) -> Option<String> {
    let s = store.get_session(id).await.ok()??;
    if !is_codex(&s) {
        return None;
    }
    if s.external_session_id.is_some() {
        return s.external_session_id;
    }
    let fresh = s.fresh_started_at?;
    let home = codex_home?.to_path_buf();
    let others: Vec<(String, i64)> = store
        .list_codex_sessions()
        .await
        .ok()?
        .into_iter()
        .filter(|p| p.id != s.id)
        .filter_map(|p| Some((p.cwd, p.fresh_started_at?)))
        .collect();
    // Canonicalizing touches the disk (a hung mount stalls it): once per distinct folder, on a blocking thread.
    let cwd = s.cwd.clone();
    let peers: Vec<i64> = tokio::task::spawn_blocking(move || {
        let mut keys: HashMap<String, String> = HashMap::new();
        let folder = pdt_agents::launch::canonical_folder_key(&cwd);
        others
            .into_iter()
            .filter(|(c, _)| {
                *keys.entry(c.clone()).or_insert_with(|| pdt_agents::launch::canonical_folder_key(c)) == folder
            })
            .map(|(_, at)| at)
            .collect()
    })
    .await
    .ok()?;
    let gap = i64::try_from(spacing.as_millis()).unwrap_or(i64::MAX);
    if peers.iter().any(|p| (p - fresh).abs() < gap) {
        tracing::warn!(session = %id, "another Codex session in this folder was launched too close in time; not binding");
        return None;
    }
    // A second pass covers losing a race to bind the conversation we found.
    for _ in 0..2 {
        let claimed: HashSet<String> = store.claimed_external_session_ids(id).await.ok()?.into_iter().collect();
        let (home, cwd, peers) = (home.clone(), PathBuf::from(&s.cwd), peers.clone());
        let found = tokio::task::spawn_blocking(move || {
            pdt_agents::launch::find_codex_conversation(&home, &cwd, fresh, &peers, &claimed)
        })
        .await
        .ok()??;
        match store.bind_external_session_id(id, &found).await {
            Ok(true) => {
                tracing::info!(session = %id, conversation = %found, "bound the session to its Codex conversation");
                return Some(found);
            }
            Ok(false) => {
                if let Some(bound) = store.get_session(id).await.ok()??.external_session_id {
                    return Some(bound);
                }
            }
            Err(e) => {
                tracing::warn!(session = %id, error = %e, "could not record the Codex conversation id");
                return None;
            }
        }
    }
    None
}

/// Spawns the session's process and records its exit when it ends. An agent's first prompt (fresh launches at
/// creation only) is its last argument; an agent run through `cmd.exe` (a Windows `.cmd` shim, which would interpret
/// the prompt's text) gets the prompt in `<session dir>/prompt.md` and a short prompt naming that file instead. `model`
/// (fresh launches only: a resumed conversation keeps its own) goes to the agents whose terminal takes one.
///
/// Writing the session's files, finding the program and starting it can each take a while on a loaded Windows host
/// (PDT-48), so they run on the blocking pool.
#[allow(clippy::too_many_arguments)]
async fn start_pty(
    st: &AppState,
    platform: &pdt_core::session::Platform,
    s: &Session,
    size: TerminalSize,
    resume: &Resume,
    creds: pdt_core::host::CredentialPolicy,
    prompt: Option<&InitialPrompt>,
    instructions: Option<&pdt_agents::adapter::SessionInstructions>,
    mcp: Option<&pdt_agents::mcp::McpServer>,
    model: Option<&str>,
) -> Result<(), PtyError> {
    let exit = {
        let (st, platform, s, resume) = (st.clone(), platform.clone(), s.clone(), resume.clone());
        let (prompt, instructions, mcp) = (prompt.cloned(), instructions.cloned(), mcp.cloned());
        let model = model.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            let spec = pty_spec(
                &st,
                &platform,
                &s,
                size,
                &resume,
                creds,
                prompt.as_ref(),
                instructions.as_ref(),
                mcp.as_ref(),
                model.as_deref(),
            )?;
            st.ptys.spawn(spec)
        })
        .await
        .map_err(|e| PtyError::Spawn(e.to_string()))??
    };
    let (store, id, st2) = (st.store.clone(), s.id.clone(), st.clone());
    let codex_home = is_codex(s).then(|| st.platform.codex_home.clone()).flatten();
    let spacing = st.codex_spawn_spacing;
    // Spawned under the map's lock, so the task can't remove its entry before it is in.
    let mut tasks = st.sessions.exit_tasks.lock().unwrap_or_else(|e| e.into_inner());
    let exit_tasks = st.sessions.exit_tasks.clone();
    let handle = tokio::spawn(async move {
        if let Ok(code) = exit.await {
            if let Err(e) = store.end_session(&id, SessionStatus::Finished, Some(code), now_ms()).await {
                tracing::warn!(session = %id, error = %e, "failed to record session exit");
            }
            let stopped = st2.notifier.take_expected_exit(&id);
            crate::notifications::session_exited(&st2, &id, code, stopped).await;
            crate::workflow::sensors::session_exited(&st2, &id, Some(code), stopped).await;
            // Remember which Codex conversation this was while its start time is still fresh.
            if codex_home.is_some() {
                bind_codex_with(&store, codex_home.as_deref(), spacing, &id).await;
            }
        }
        // Recorded: an ended session that is never deleted keeps nothing here (a restart's settle finds no entry).
        let mut tasks = exit_tasks.lock().unwrap_or_else(|e| e.into_inner());
        if tasks.get(&id).is_some_and(|h| h.id() == tokio::task::id()) {
            tasks.remove(&id);
        }
    });
    tasks.insert(s.id.clone(), handle);
    Ok(())
}

/// The session's launch: writes its hook settings (and a prompt file), finds its program. Blocking. (A remote
/// instance runs it for its owner's terminals too, with the owner's session in its own folder.)
#[allow(clippy::too_many_arguments)]
pub(crate) fn pty_spec(
    st: &AppState,
    platform: &pdt_core::session::Platform,
    s: &Session,
    size: TerminalSize,
    resume: &Resume,
    creds: pdt_core::host::CredentialPolicy,
    prompt: Option<&InitialPrompt>,
    instructions: Option<&pdt_agents::adapter::SessionInstructions>,
    mcp: Option<&pdt_agents::mcp::McpServer>,
    model: Option<&str>,
) -> Result<SpawnSpec, PtyError> {
    // Claude: `--resume`/`--session-id` take its conversation id, which `/clear` moves off the session id.
    let l = launch(s.kind, s.agent, platform, resume, s.claude_conversation_id(), s.bypass_permissions);
    let login_path = st.platform.login_path.as_deref();
    let launch_args = with_hook_args(st, s, l.args, instructions.map(|i| i.file.as_path()), mcp)?;
    let resolved = pdt_agents::launch::resolve_launch(&l.program, &launch_args, login_path)?;
    let (program, mut args) = (resolved.program, resolved.args);
    if let Some(i) = instructions.filter(|_| s.kind == SessionKind::AgentTui) {
        match s.agent {
            // Codex's flags go before its arguments (`resume <id>`), right after any cmd.exe prefix.
            Some(AgentKind::Codex) => {
                let at = args.len() - launch_args.len();
                let extra = pdt_agents::instructions::codex_tui_args(&i.text, resolved.via_cmd, &i.file);
                args.splice(at..at, extra);
            }
            Some(AgentKind::Claude) => args.extend(pdt_agents::instructions::claude_args(&i.file)),
            // Devin has no instructions flag: its SessionStart hook hands them over (see `with_hook_args`). ACP
            // agents have no terminal.
            Some(AgentKind::Devin | AgentKind::Acp(_)) | None => {}
        }
    }
    if let Some(m) = mcp.filter(|_| s.kind == SessionKind::AgentTui) {
        match s.agent {
            Some(AgentKind::Codex) => {
                let at = args.len() - launch_args.len();
                args.splice(at..at, pdt_agents::mcp::codex_tui_args(m));
            }
            Some(AgentKind::Claude) => args.extend(pdt_agents::mcp::claude_args(m)),
            Some(AgentKind::Devin | AgentKind::Acp(_)) | None => {}
        }
    }
    if let Some(m) = model.filter(|_| s.kind == SessionKind::AgentTui) {
        let flag = ["--model".to_string(), m.to_string()];
        match s.agent {
            Some(AgentKind::Codex) => {
                let at = args.len() - launch_args.len();
                args.splice(at..at, flag);
            }
            Some(AgentKind::Claude) => args.extend(flag),
            // Devin's terminal takes no model flag; ACP agents have no terminal.
            Some(AgentKind::Devin | AgentKind::Acp(_)) | None => {}
        }
    }
    if let Some(p) = prompt.filter(|_| s.kind == SessionKind::AgentTui) {
        if s.agent == Some(AgentKind::Devin) {
            // Devin reads a bare argument as a folder to work in; the prompt goes after `--`.
            args.push("--".into());
        }
        if resolved.via_cmd {
            let dir = session_data_dir(st, &s.id);
            let file = dir.join("prompt.md");
            std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::write(&file, &p.text))
                .map_err(|e| PtyError::Spawn(format!("writing the session's prompt file: {e}")))?;
            match shim_prompt(p.ticket_key.as_deref(), &file.to_string_lossy()) {
                Some(short) => args.push(short),
                None => tracing::warn!(session = %s.id, file = %file.display(),
                    "the prompt file's path is unsafe on a cmd.exe command line; starting without the prompt"),
            }
        } else {
            args.push(prompt_arg(&p.text));
        }
    }
    let mut env = pdt_core::session::terminal_env();
    if let Some(path) = login_path {
        // So `#!/usr/bin/env node` shebangs and the agents' own child processes find the user's tools.
        env.push(("PATH".into(), path.into()));
    }
    if s.kind == SessionKind::AgentTui {
        // For `pdtd hook`. Set after the inherited PDT_* variables are scrubbed, so only these values reach it.
        env.push(("PDT_SESSION_ID".into(), s.id.clone()));
        env.push(("PDT_HOOK_PORT".into(), st.listen_port.to_string()));
        if let Some(m) = mcp.filter(|_| s.agent == Some(AgentKind::Codex)) {
            env.extend(pdt_agents::mcp::codex_tui_env(m));
        }
        if s.agent == Some(AgentKind::Claude) {
            // So an asking tool's call can wait for the user (PDT-589).
            env.extend(pdt_agents::mcp::claude_env());
        }
    }
    Ok(SpawnSpec {
        id: s.id.clone(),
        program,
        args,
        cwd: PathBuf::from(&s.cwd),
        env_remove: std::env::vars_os()
            .filter_map(|(k, _)| k.into_string().ok())
            .filter(|k| is_scrubbed(s.kind, k, creds))
            .collect(),
        env,
        cols: size.cols,
        rows: size.rows,
        // A shell's output, shown when it starts again (PDT-352). An agent redraws its own conversation instead.
        output_file: (s.kind == SessionKind::Shell).then(|| session_data_dir(st, &s.id).join("output.log")),
    })
}

/// The agent's launch arguments plus its activity hooks: Claude gets a per-session
/// `--settings` file in PDT's data folder, Codex a `-c notify=[…]` that chains to the user's own notify, Devin a
/// `--config` file copied from the user's own config with a `SessionStart` hook added. Claude's file also holds the ask
/// rules for PDT's asking tools (`pdt_agents::mcp::claude_permissions`, PDT-535) (it names the conversation and
/// prints `instructions` back as context). The user's own agent settings are never written. Limit: with a Windows `.cmd` shim (npm installs) the arguments pass through
/// `cmd.exe`, so a hook program path containing `&`, `|`, `^` or `%` would be mangled.
fn with_hook_args(
    st: &AppState,
    s: &Session,
    args: Vec<String>,
    instructions: Option<&FsPath>,
    mcp: Option<&pdt_agents::mcp::McpServer>,
) -> Result<Vec<String>, PtyError> {
    if s.kind != SessionKind::AgentTui {
        return Ok(args);
    }
    match s.agent {
        Some(AgentKind::Claude) => {
            let rules = mcp.and_then(pdt_agents::mcp::claude_permissions);
            let file = pdt_agents::hooks::write_claude_settings(
                &session_data_dir(st, &s.id),
                &st.hook_program,
                rules.as_ref(),
            )
            .map_err(|e| PtyError::Spawn(format!("writing the session's hook settings: {e}")))?;
            let mut args = args;
            args.extend(["--settings".to_string(), file.to_string_lossy().into_owned()]);
            Ok(args)
        }
        Some(AgentKind::Codex) => {
            let chain = st
                .platform
                .codex_home
                .as_deref()
                .and_then(|h| pdt_agents::hooks::user_codex_notify(h, &st.hook_program))
                .unwrap_or_default();
            let mut all = pdt_agents::hooks::codex_notify_args(&st.hook_program, &chain);
            all.extend(args);
            Ok(all)
        }
        Some(AgentKind::Devin) => {
            let written = devin_config(st, &s.id, instructions)
                .map_err(|e| PtyError::Spawn(format!("writing the session's Devin config: {e}")))?;
            let Some(file) = written else { return Ok(args) };
            let mut all = vec!["--config".to_string(), file.to_string_lossy().into_owned()];
            all.extend(args);
            Ok(all)
        }
        Some(AgentKind::Acp(_)) | None => Ok(args),
    }
}

/// Writes a Devin session's `--config` file: the user's own config plus PDT's `SessionStart` hook (it names the
/// conversation, and prints `instructions` back to Devin as context). Ok(None) when the user's config cannot be read:
/// Devin then runs on it without PDT's hook (no resume id, no instructions).
pub(crate) fn devin_config(st: &AppState, id: &str, instructions: Option<&FsPath>) -> std::io::Result<Option<PathBuf>> {
    let command = pdt_agents::hooks::devin_hook_command(&st.hook_program, instructions, st.platform.windows);
    let user = st.platform.devin_config_file.as_deref();
    let written = pdt_agents::hooks::write_devin_config(&session_data_dir(st, id), user, &command)?;
    if written.is_none() {
        tracing::warn!(session = %id, config = ?user,
            "could not read the user's Devin config; starting Devin without PDT's hook (no resume id, no instructions)");
    }
    Ok(written)
}

/// PDT's own files for one session (the Claude hook settings, a shell's kept output).
pub(crate) fn session_data_dir(st: &AppState, id: &str) -> PathBuf {
    st.data_dir.join("sessions").join(id)
}

impl AppState {
    /// Whether pdtd keeps a session's exit task, lock or activity ordering point in memory (tests: an ended session
    /// keeps none of them, PDT-946).
    #[doc(hidden)]
    pub fn keeps_session_entries(&self, id: &str) -> bool {
        self.sessions.exit_tasks.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
            || self.sessions.session_locks.keeps(id)
            || self.sessions.activity_order.keeps(id)
    }
}

/// Waits for the previous run's exit write (the process has already exited, so this is prompt).
pub(crate) async fn settle_exit(st: &AppState, id: &str) {
    let handle = st.sessions.exit_tasks.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    if let Some(h) = handle {
        let _ = h.await;
    }
}

/// The user wrote `text` to session `s`: their first message to one made untitled names it (PDT-683); no later one
/// does, and a rename the user made first, or meanwhile, stays (PDT-739). A secret in it never reaches the title
/// (PDT-785): the message is redacted before it is cut to one.
pub(crate) async fn user_wrote(st: &AppState, s: &Session, text: &str) {
    let title = title_from_message(&st.store.redactor().text(text));
    if let Err(e) = st.store.title_from_first_message(&s.id, title.as_deref()).await {
        tracing::warn!(session = %s.id, error = %e, "could not title a conversation after its first message");
    }
}

/// `PATCH /api/sessions/{id}`: any of a new title, and for conversations the model (null or "" for the agent's
/// default) and permission mode.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateSession {
    #[serde(default)]
    title: Option<String>,
    #[serde(default, deserialize_with = "present")]
    model: Option<Option<String>>,
    #[serde(default)]
    permission_mode: Option<PermissionMode>,
}

/// Tells an absent field (None) from an explicit null (Some(None)).
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    use serde::Deserialize;
    Ok(Some(Option::<String>::deserialize(d)?))
}

pub(crate) async fn update(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<UpdateSession>, JsonRejection>,
) -> Result<Json<Session>, ApiError> {
    let Json(body) = payload?;
    let session = load(&st, &id).await?;
    if let Some(title) = &body.title {
        let title = clean_title(title)
            .ok_or_else(|| ApiError::bad_request(codes::INVALID_TITLE, "title must be 1 to 100 characters"))?;
        st.store.rename_session(&id, &title).await?;
    }
    if body.model.is_some() || body.permission_mode.is_some() {
        if session.mode != SessionMode::Conversation {
            return Err(ApiError::conflict(
                codes::NOT_CONVERSATION,
                "the model and permission mode are set on conversations",
            ));
        }
        let model = match body.model {
            Some(m) => match m.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) if !pdt_core::conversation::valid_model(m) => {
                    return Err(ApiError::invalid("invalid model name"));
                }
                m => Some(m.map(String::from)),
            },
            None => None,
        };
        let change = pdt_agents::adapter::SessionChange { model, permission_mode: body.permission_mode };
        crate::conversations::apply_settings(&st, &session, change).await?;
    }
    Ok(Json(load(&st, &id).await?))
}

pub(crate) async fn kill(State(st): State<AppState>, ApiPath(id): ApiPath<String>) -> Result<StatusCode, ApiError> {
    stop(&st, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops a session's agent (the session stays).
pub(crate) async fn stop(st: &AppState, id: &str) -> Result<(), ApiError> {
    let _guard = st.lock_session(id).await;
    let session = load(st, id).await?;
    if session.mode == SessionMode::Conversation {
        return crate::conversations::stop(st, &session).await;
    }
    if session.instance.is_some() {
        crate::exec::close_terminal(st, &session).await?;
        // Its exit comes back with the instance's events.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while crate::exec::is_remote_terminal(st, id) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await;
        return Ok(());
    }
    st.kill_pty(id).await?;
    // Stopped means no longer running for whoever looks next: wait for the exit to be recorded. On Windows it lands
    // a moment after the kill, and a wind-down that looked again stopped (and counted) the session twice.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), settle_exit(st, id)).await;
    Ok(())
}

/// Stops a conversation session if it is idle, with no message able to go in between the look and the stop (PDT-188).
/// False: it was at work and is left alone.
pub(crate) async fn stop_if_idle(st: &AppState, id: &str) -> Result<bool, ApiError> {
    let _guard = st.lock_session(id).await;
    let session = load(st, id).await?;
    crate::conversations::stop_if_idle(st, &session).await
}

pub(crate) async fn restart(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<TerminalSize>, JsonRejection>,
) -> Result<Json<Session>, ApiError> {
    let Json(size) = payload?;
    let size = size.validate()?;
    let _guard = st.lock_session(&id).await;
    let session = load(&st, &id).await?;
    if session.mode == SessionMode::Conversation {
        crate::conversations::reopen(&st, &session).await?;
        return Ok(Json(load(&st, &id).await?));
    }
    if st.terminal_running(&id) {
        return Err(ApiError::conflict(codes::ALREADY_RUNNING, "this session is already running"));
    }
    restart_locked(&st, &id, size, None).await?;
    Ok(Json(load(&st, &id).await?))
}

/// Starts a session that has no running process, resuming its agent conversation. The caller holds the session lock.
pub(crate) async fn restart_locked(
    st: &AppState,
    id: &str,
    size: TerminalSize,
    planned: Option<Resume>,
) -> Result<(), ApiError> {
    settle_exit(st, id).await;
    st.remove_pty(id).await;
    // After the previous run's exit task, which may have just bound its Codex conversation.
    let session = load(st, id).await?;
    if session.instance.is_some() {
        st.store.set_session_running(id).await?;
        if let Err(e) = crate::exec::open_terminal(st, &session, size, false, None, None).await {
            st.store.end_session(id, SessionStatus::Finished, None, now_ms()).await?;
            return Err(e);
        }
        return Ok(());
    }
    // Refused by name, as a new session is, when its program is missing or its login is known to have failed
    // (PDT-859): before anything is marked, so the session keeps its status.
    if let Some(agent) = session.agent {
        crate::agent_installed::ensure_ready(st, agent).await?;
    }
    let resume = match planned {
        Some(r) => r,
        None => plan_resume(st, &session).await,
    };
    let creds = credentials_for(st, &session.project_id).await?;
    let mut session = session;
    if is_codex(&session) && resume == Resume::Fresh {
        // Launched without a conversation: its new conversation will be matched by this launch time.
        let at = wait_for_fresh_codex_slot(st, &session.cwd).await;
        st.store.set_fresh_started_at(id, at).await?;
        session.fresh_started_at = Some(at);
    }
    let instructions = agent_instructions(st, &session).await?;
    let mcp = crate::mcp::server_for(st, &session).await;
    // Mark running before spawning, so an instant exit is recorded after (not before) this update.
    st.store.set_session_running(id).await?;
    let platform = st.agent_platform().await;
    let model = match resume {
        Resume::Fresh => st.store.get_host_settings().await?.model_for(session.agent, session.model.as_deref()),
        _ => None,
    };
    let (instructions, mcp) = (instructions.as_ref(), mcp.as_ref());
    if let Err(e) =
        start_pty(st, &platform, &session, size, &resume, creds, None, instructions, mcp, model.as_deref()).await
    {
        // AlreadyExists means another run owns the session (it is running), so leave its status alone.
        if !matches!(e, PtyError::AlreadyExists(_)) {
            st.store.end_session(id, SessionStatus::Interrupted, None, now_ms()).await?;
        }
        return Err(e.into());
    }
    crate::activity::track(st, &session).await;
    Ok(())
}

/// The sessions a previous pdtd run left `interrupted`, each with how to resume it. Made by
/// `plan_resume_interrupted`, started by `ResumePlan::start`.
pub struct ResumePlan(Vec<(Session, Resume)>);

/// Marks a session's auto-resume attempt as over when dropped.
struct ResumeDone<'a> {
    st: &'a AppState,
    id: &'a str,
}

impl Drop for ResumeDone<'_> {
    fn drop(&mut self) {
        self.st.finish_resume(self.id);
    }
}

impl ResumePlan {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Restarts the planned sessions so they come back by themselves. Returns how many started. A session that
    /// fails to start stays interrupted (logged); it never stops the others. A session that is no longer
    /// interrupted when its turn comes (the user restarted or removed it meanwhile) is skipped.
    ///
    /// This can take a while (fresh Codex launches in one folder are spaced out), so pdtd runs it in the
    /// background once it is serving.
    pub async fn start(self, st: &AppState) -> usize {
        let size = TerminalSize { cols: 120, rows: 30 };
        // Concurrently, so sessions in different folders do not wait for each other.
        let results = futures_util::future::join_all(self.0.into_iter().map(|(s, plan)| async move {
            // Declared before the lock, so it drops after it: terminals waiting on this session are released once
            // the attempt is over, however it ends (even a panic or a cancelled future).
            let _done = ResumeDone { st, id: &s.id };
            let _guard = st.lock_session(&s.id).await;
            if st.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                return false;
            }
            // Re-read under the lock: a manual Restart may have won it, or the user removed the session.
            match st.store.get_session(&s.id).await {
                Ok(Some(c)) if c.status == SessionStatus::Interrupted && !st.ptys.is_running(&c.id) => {}
                _ => return false,
            }
            match restart_locked(st, &s.id, size, Some(plan)).await {
                Ok(()) => true,
                // Its agent isn't logged in: resumed once it is (`resume_after_login`).
                Err(e) if e.code() == codes::AGENT_LOGGED_OUT => {
                    tracing::warn!(session = %s.id, error = %e, "not resuming a session until its agent is logged in");
                    if let Some(agent) = s.agent {
                        st.sessions
                            .resume_after_login
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(s.id.clone(), agent);
                    }
                    false
                }
                Err(e) => {
                    tracing::warn!(session = %s.id, error = ?e, "could not resume session; it stays interrupted");
                    false
                }
            }
        }))
        .await;
        results.into_iter().filter(|ok| *ok).count()
    }
}

/// Decides how to resume each interrupted session; for Codex this binds each session to its own conversation.
/// All of it is decided before any session restarts: a Codex session that relaunches fresh gets a new launch time,
/// which must not change how its neighbours' conversations are matched. Each session resumes its own conversation
/// (see `plan_resume`), so sessions sharing a folder do not interfere.
pub async fn plan_resume_interrupted(st: &AppState) -> ResumePlan {
    let sessions = match st.store.list_sessions_by_status(SessionStatus::Interrupted).await {
        // Conversations reopen on the next message instead.
        Ok(v) => v.into_iter().filter(|s| s.mode != SessionMode::Conversation).collect::<Vec<_>>(),
        Err(e) => {
            tracing::warn!(error = %e, "could not list interrupted sessions to resume");
            return ResumePlan(Vec::new());
        }
    };
    // Marked before pdtd serves, so a terminal reconnecting right after a restart waits for the outcome.
    st.sessions.pending_resume.lock().unwrap_or_else(|e| e.into_inner()).extend(sessions.iter().map(|s| s.id.clone()));
    let mut plan = Vec::new();
    for s in sessions {
        let resume = plan_resume(st, &s).await;
        plan.push((s, resume));
    }
    ResumePlan(plan)
}

/// The agents whose login some interrupted session waits for (`resume_after_login`).
pub(crate) fn waiting_for_login(st: &AppState) -> Vec<AgentKind> {
    let waiting = st.sessions.resume_after_login.lock().unwrap_or_else(|e| e.into_inner());
    let mut agents: Vec<AgentKind> = waiting.values().copied().collect();
    agents.sort_by_key(|a| a.as_str().to_string());
    agents.dedup();
    agents
}

/// Resumes the sessions the auto-resume left interrupted because `agent` wasn't logged in, now that it is. Returns how
/// many started.
pub(crate) async fn resume_after_login(st: &AppState, agent: AgentKind) -> usize {
    let ids: Vec<String> = {
        let mut waiting = st.sessions.resume_after_login.lock().unwrap_or_else(|e| e.into_inner());
        let ids = waiting.iter().filter(|(_, a)| **a == agent).map(|(id, _)| id.clone()).collect::<Vec<_>>();
        waiting.retain(|_, a| *a != agent);
        ids
    };
    let mut plan = Vec::new();
    for id in ids {
        if let Ok(Some(s)) = st.store.get_session(&id).await
            && s.status == SessionStatus::Interrupted
        {
            let resume = plan_resume(st, &s).await;
            plan.push((s, resume));
        }
    }
    ResumePlan(plan).start(st).await
}

/// Plans and starts the resume of every interrupted session. Returns how many started.
pub async fn resume_interrupted(st: &AppState) -> usize {
    plan_resume_interrupted(st).await.start(st).await
}

/// Stops a session if it runs and forgets it entirely (row, terminal, hook settings). Used when its project or
/// worktree goes away.
pub(crate) async fn discard(st: &AppState, id: &str) {
    let _guard = st.lock_session(id).await;
    stop_remote_terminal(st, id).await;
    crate::conversations::forget(st, id).await;
    if st.ptys.is_running(id) {
        let _ = st.kill_pty(id).await;
    }
    settle_exit(st, id).await;
    st.remove_pty(id).await;
    if let Err(e) = st.store.delete_session(id).await {
        tracing::warn!(session = %id, error = %e, "could not delete the session row");
    }
    remove_data_dir(st, id).await;
    forget_runtime(st, id);
}

/// Deletes a session's folder (its hook settings, instructions, logs), best-effort, on the blocking pool: removing a
/// project discards many sessions.
async fn remove_data_dir(st: &AppState, id: &str) {
    let dir = session_data_dir(st, id);
    let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
}

/// Removes a session, stopping it first if it runs.
pub(crate) async fn remove(State(st): State<AppState>, ApiPath(id): ApiPath<String>) -> Result<StatusCode, ApiError> {
    load(&st, &id).await?;
    stop_and_remove(&st, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes a session that has no running process. The caller holds the session lock.
async fn remove_locked(st: &AppState, id: &str) -> Result<(), ApiError> {
    crate::conversations::forget(st, id).await;
    settle_exit(st, id).await;
    st.remove_pty(id).await;
    st.store.delete_session(id).await?;
    // Best-effort: the session's hook settings.
    remove_data_dir(st, id).await;
    forget_runtime(st, id);
    Ok(())
}

/// Forgets what pdtd keeps in memory per session (pdt-mcp's records, the user's pending yeses, its
/// conversation's gap check and "always allow" choices) once the session is deleted.
fn forget_runtime(st: &AppState, id: &str) {
    crate::mcp::forget(st, id);
    st.grants.forget(id);
    st.conversations.forget_session(id);
}

/// How long closing a tab waits for its session's process to exit after the kill.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Stops a session if it runs, waits for it to exit, then deletes it (closing its tab, PDT-28). A session that is
/// already gone is fine. Fails with 409 `session_running` when the process outlives the kill.
pub(crate) async fn stop_and_remove(st: &AppState, id: &str) -> Result<(), ApiError> {
    let _guard = st.lock_session(id).await;
    if st.store.get_session(id).await?.is_none() {
        return Ok(());
    }
    stop_remote_terminal(st, id).await;
    if st.ptys.is_running(id) {
        let _ = st.kill_pty(id).await;
        let exited = tokio::time::timeout(STOP_WAIT, async {
            while st.ptys.is_running(id) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await;
        if exited.is_err() {
            return Err(ApiError::conflict(codes::SESSION_RUNNING, "the session did not stop in time"));
        }
    }
    remove_locked(st, id).await
}

/// Stops a session's terminal on a remote instance before the session goes, waiting a moment for its exit. When the
/// instance can't be reached the session goes anyway (logged): its terminal there ends when that instance restarts.
async fn stop_remote_terminal(st: &AppState, id: &str) {
    let Ok(Some(s)) = st.store.get_session(id).await else { return };
    if s.instance.is_none() || !crate::exec::is_remote_terminal(st, id) {
        return;
    }
    if let Err(e) = crate::exec::close_terminal(st, &s).await {
        tracing::warn!(session = %id, error = %e, "could not stop a remote terminal; removing its session anyway");
        return;
    }
    let _ = tokio::time::timeout(STOP_WAIT, async {
        while crate::exec::is_remote_terminal(st, id) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/projects/{id}/sessions", get(list))
        .route("/sessions", post(create))
        .route("/sessions/{id}", get(get_one).patch(update).delete(remove))
        .route("/sessions/{id}/kill", post(kill))
        .route("/sessions/{id}/restart", post(restart))
}
