//! Whether an agent can start here: switched on, its program on this machine, and not known to be logged out. Checked
//! when any local session is made (`sessions::create_session`), and before Start makes a branch and worktree for it
//! (PDT-718, PDT-788): the agent is refused up front, by name, instead of failing later with its program's path or a
//! login error. A local session started again (Restart, a conversation reopened, the startup auto-resume) is checked
//! for its program and login only (`ensure_ready`, PDT-859): a switched-off agent's sessions carry on.

use crate::error::{ApiError, codes};
use crate::routes::AppState;
use pdt_core::session::AgentKind;

/// 400 `agent_off` when `agent` is switched off, 409 `agent_not_found` when its program (as a session of it would
/// launch here) can't be found, 409 `agent_logged_out` while its login is known to have failed (its Inbox item is
/// open, and checking the login again now doesn't close it).
pub(crate) async fn ensure(st: &AppState, agent: AgentKind) -> Result<(), ApiError> {
    ensure_on(st, agent).await?;
    ensure_ready(st, agent).await
}

/// 409 `agent_not_found` when the agent's program can't be found here, 409 `agent_logged_out` while its login is known
/// to have failed: `ensure` without the switched-off check.
pub(crate) async fn ensure_ready(st: &AppState, agent: AgentKind) -> Result<(), ApiError> {
    let program = match agent {
        AgentKind::Acp(_) => crate::conversations::acp_agent(st, agent).await?.command,
        _ => {
            let p = st.agent_platform().await;
            match agent {
                AgentKind::Codex => p.codex_program,
                AgentKind::Devin => p.devin_program,
                _ => p.claude_program,
            }
        }
    };
    // Searching the PATH touches the disk: on the blocking pool.
    let search = st.platform.login_path.clone();
    let found = tokio::task::spawn_blocking(move || crate::host::found(&program, search.as_deref()).is_some())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    if !found {
        let name = crate::agent_login::label(st, agent).await;
        return Err(ApiError::conflict(codes::AGENT_NOT_FOUND, not_installed(&name)));
    }
    if crate::agent_login::refuses_new_sessions(st, agent).await {
        let name = crate::agent_login::label(st, agent).await;
        let hint = pdt_core::agent_login::login_hint(agent, &name);
        return Err(ApiError::conflict(codes::AGENT_LOGGED_OUT, logged_out(&name, &hint)));
    }
    Ok(())
}

/// 400 `agent_off` when `agent` is switched off: all a remote instance's session is checked for here, its program and
/// login being the instance's own.
pub(crate) async fn ensure_on(st: &AppState, agent: AgentKind) -> Result<(), ApiError> {
    match st.store.get_host_settings().await?.agent_off(agent) {
        Some(why) => Err(ApiError::bad_request(codes::AGENT_OFF, why)),
        None => Ok(()),
    }
}

/// What the user is told about a missing agent: its name and where to fix it, never a program path.
fn not_installed(name: &str) -> String {
    format!(
        "{name} isn't installed on this machine: install it, or set its path, under Agents on this machine in Get started"
    )
}

/// What the user is told about an agent whose login failed: its name, how to sign in, as the Inbox item says, and how
/// to clear the refusal once they have (the item's Check again; a login the check can't see waits for it).
fn logged_out(name: &str, hint: &str) -> String {
    format!("{name} isn't logged in. {hint} Then press Check again on its item in the Inbox.")
}
