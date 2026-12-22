//! Trust in the commands of a run configuration (PDT-405; the rules are `pdt_core::command_trust`). A run, a test, the
//! local forge's CI and a regeneration rule run only commands the user approved; the approval is the user's click in
//! PDT (the UI token, `untrusted::from_ui`), never an agent's call. What waits on one is in the Inbox as a notice. The
//! commands a repository's own git settings name for fetches, pushes and merges are approved here too (PDT-935).

use crate::error::{ApiError, codes};
use crate::extract::ApiPath;
use crate::extract::{ApiJson, ApiQuery};
use crate::routes::{AppState, now_ms};
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use pdt_core::command_trust::{self, ConfigCommand};
use pdt_core::inbox::{InboxGroup, InboxKind, InboxStatus};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use ts_rs::TS;

/// The Inbox notice's key for commands waiting on the user's approval.
const NOTICE_KEY: &str = "untrusted-commands";

/// The fingerprints of the project's approved commands. A project added before approvals were kept trusts its main
/// checkout's commands the first time (the user has been running them).
pub(crate) async fn trusted(st: &AppState, project_id: &str, repo_path: &str) -> Result<HashSet<String>, ApiError> {
    if st.store.has_legacy_trust(project_id).await? {
        // An invalid file runs nothing yet; the mark waits for one that can be read.
        if let Ok(c) = crate::runconfig::load_effective(st, project_id, std::path::Path::new(repo_path)).await {
            let main: Vec<String> = command_trust::of_config(&c).into_iter().map(|c| c.fingerprint).collect();
            st.store.replace_legacy_trust(project_id, &main, now_ms()).await?;
        }
    }
    Ok(st.store.trusted_commands(project_id).await?)
}

/// The commands of `commands` the user has not approved.
pub(crate) async fn untrusted(
    st: &AppState,
    project_id: &str,
    repo_path: &str,
    commands: Vec<ConfigCommand>,
) -> Result<Vec<ConfigCommand>, ApiError> {
    Ok(command_trust::untrusted(commands, &trusted(st, project_id, repo_path).await?))
}

/// Ok when the user approved all of `commands`; else `409 untrusted_commands`, with the commands (`data.commands`) for
/// PDT's web app to show before the user approves them. With `what`, the Inbox also says `what` waits on the user's
/// approval: for a start that doesn't come from PDT's web app (an agent's), whose refusal the user wouldn't see.
pub(crate) async fn check_telling(
    st: &AppState,
    project_id: &str,
    repo_path: &str,
    commands: Vec<ConfigCommand>,
    what: Option<&str>,
) -> Result<(), ApiError> {
    let left = untrusted(st, project_id, repo_path, commands).await?;
    if left.is_empty() {
        return Ok(());
    }
    if let Some(what) = what {
        notify(st, project_id, &left, what).await;
    }
    let message = format!(
        "{} hasn't run {} from this project's run configuration before: {}. Only the user can approve {}, in {}.",
        pdt_core::brand::SHORT_NAME,
        if left.len() == 1 { "this command" } else { "these commands" },
        command_trust::describe(&left),
        if left.len() == 1 { "it" } else { "them" },
        pdt_core::brand::SHORT_NAME,
    );
    Err(ApiError::conflict(codes::UNTRUSTED_COMMANDS, message)
        .with_data(serde_json::json!({ "projectId": project_id, "commands": left })))
}

/// [`check_telling`] for a run's (or a test's) definition, in the project `project_id`.
pub(crate) async fn check_run(
    st: &AppState,
    project_id: &str,
    def: &pdt_core::runconfig::RunDef,
    test: bool,
    what: Option<&str>,
) -> Result<(), ApiError> {
    let project = st.project(project_id).await?;
    check_telling(st, project_id, &project.repo_path, vec![command_trust::of_run(def, test)], what).await
}

/// What a run waits on, for the Inbox: `The test "check" on my-branch`.
pub(crate) fn run_what(name: &str, test: bool, branch: &str) -> String {
    format!("The {} \"{name}\" on {branch}", if test { "test" } else { "run" })
}

/// Tells the user, once per command, that `what` waits on their approval of `commands`.
pub(crate) async fn notify(st: &AppState, project_id: &str, commands: &[ConfigCommand], what: &str) {
    for c in commands {
        let text = format!(
            "{what} waits on a command from the repository's {} that {} hasn't run before: {}. Approve it here, or in \
             the project's settings under Commands, if you trust it.",
            pdt_core::brand::PROJECT_CONFIG_FILE,
            pdt_core::brand::SHORT_NAME,
            command_trust::describe(std::slice::from_ref(c)),
        );
        let body = serde_json::json!({
            "notice": null, "key": NOTICE_KEY, "text": text, "fingerprint": c.fingerprint, "command": c,
        });
        let item =
            crate::inbox::new_item(InboxKind::Notice, InboxGroup::Notice, "A command waits on your approval", body)
                .project(project_id.to_string());
        let dedupe = format!("{NOTICE_KEY}:{project_id}:{}", c.fingerprint);
        match st.store.add_inbox_item_once(&item, &dedupe).await {
            Ok(_) => crate::notifications::kick(st),
            Err(e) => tracing::warn!(project_id, error = %e, "could not put a notice in the Inbox"),
        }
    }
}

/// The commands the repository's own git settings name for PDT's fetches, pushes and merges (PDT-935), each with the
/// setting it comes from.
async fn git_settings(repo_path: &str) -> Result<Vec<(pdt_git::RepoCommand, ConfigCommand)>, ApiError> {
    let repo = std::path::PathBuf::from(repo_path);
    let found = crate::routes::blocking(move || pdt_git::repo_commands(&repo)).await?;
    Ok(found
        .into_iter()
        .map(|r| {
            let c = command_trust::of_git_setting(&r.key, &r.value);
            (r, c)
        })
        .collect())
}

/// Hands git the project's approved git settings, so its fetches, pushes and merges run those and leave the others
/// out, and tells the user about each one waiting on their approval. When a project is added, when one is approved,
/// and every few minutes (a setting can change at any time; until then git leaves it out).
pub(crate) async fn sync_git_settings(st: &AppState, project: &pdt_core::project::Project) -> Result<(), ApiError> {
    if !project.has_repo() || !std::path::Path::new(&project.repo_path).is_dir() {
        return Ok(());
    }
    let settings = git_settings(&project.repo_path).await?;
    let trusted = trusted(st, &project.id, &project.repo_path).await?;
    let (allowed, waiting): (Vec<_>, Vec<_>) =
        settings.into_iter().partition(|(_, c)| trusted.contains(&c.fingerprint));
    let repo = std::path::PathBuf::from(&project.repo_path);
    let allowed: Vec<pdt_git::RepoCommand> = allowed.into_iter().map(|(r, _)| r).collect();
    crate::routes::blocking(move || pdt_git::allow_repo_commands(&repo, allowed)).await?;
    let waiting: Vec<ConfigCommand> = waiting.into_iter().map(|(_, c)| c).collect();
    notify_git_settings(st, &project.id, &waiting).await;
    Ok(())
}

/// Whether any of the repository's own git settings wait on the user's approval: PDT's fetches leave them out until
/// then, which may be why one failed (PDT-972).
pub(crate) async fn git_settings_waiting(st: &AppState, project: &pdt_core::project::Project) -> bool {
    let Ok(settings) = git_settings(&project.repo_path).await else { return false };
    let Ok(trusted) = trusted(st, &project.id, &project.repo_path).await else { return false };
    settings.iter().any(|(_, c)| !trusted.contains(&c.fingerprint))
}

/// [`sync_git_settings`] for every project.
pub(crate) async fn sync_all_git_settings(st: &AppState) {
    let Ok(projects) = st.store.list_projects().await else { return };
    for p in projects {
        if let Err(e) = sync_git_settings(st, &p).await {
            tracing::warn!(project_id = p.id, error = %e.message(), "could not read the repository's git settings");
        }
    }
}

/// Tells the user, once per command, that the repository's git settings name `commands` PDT leaves out until they
/// approve them.
async fn notify_git_settings(st: &AppState, project_id: &str, commands: &[ConfigCommand]) {
    for c in commands {
        let text = format!(
            "The repository's own git settings name a command: {}. {} leaves it out when it fetches, pushes or \
             merges until you approve it here, or in the project's settings under Commands, if you trust it.",
            command_trust::describe(std::slice::from_ref(c)),
            pdt_core::brand::SHORT_NAME,
        );
        let body = serde_json::json!({
            "notice": null, "key": NOTICE_KEY, "text": text, "fingerprint": c.fingerprint, "command": c,
        });
        let item =
            crate::inbox::new_item(InboxKind::Notice, InboxGroup::Notice, "A git setting waits on your approval", body)
                .project(project_id.to_string());
        let dedupe = format!("{NOTICE_KEY}:{project_id}:{}", c.fingerprint);
        match st.store.add_inbox_item_once(&item, &dedupe).await {
            Ok(_) => crate::notifications::kick(st),
            Err(e) => tracing::warn!(project_id, error = %e, "could not put a notice in the Inbox"),
        }
    }
}

/// Closes the project's notices about commands the user has now approved.
async fn settle(st: &AppState, project_id: &str, approved: &HashSet<String>) {
    let Ok(items) = st.store.open_inbox_items_of(InboxKind::Notice).await else { return };
    for i in items.iter().filter(|i| {
        i.project_id.as_deref() == Some(project_id)
            && i.body["key"] == NOTICE_KEY
            && i.body["fingerprint"].as_str().is_some_and(|f| approved.contains(f))
    }) {
        let _ =
            st.store.end_inbox_item(&i.id, InboxStatus::Closed, &serde_json::json!({"approved": true}), now_ms()).await;
    }
    crate::notifications::kick(st);
}

/// `GET /api/projects/{id}/commands`: the commands of a checkout's run configuration and which wait on approval.
#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectCommands {
    pub commands: Vec<ConfigCommand>,
    /// The fingerprints of those the user has not approved.
    pub untrusted: Vec<String>,
    /// Why there are none when the configuration is invalid.
    pub error: Option<String>,
    /// For the main checkout: the project's worktrees whose configurations have commands waiting on approval that
    /// the main checkout's doesn't (an agent's new or changed `.pdt/project.toml`). Empty for a worktree's listing.
    pub worktrees: Vec<WorktreeCommands>,
}

/// A worktree's commands waiting on the user's approval.
#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorktreeCommands {
    pub worktree_id: String,
    pub branch: String,
    /// The ticket working in it (`PDT-42`), if any.
    pub ticket_key: Option<String>,
    pub commands: Vec<ConfigCommand>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Where {
    worktree_id: Option<String>,
}

pub(crate) async fn list(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(w): ApiQuery<Where>,
) -> Result<Json<ProjectCommands>, ApiError> {
    let project = st.project(&id).await?;
    crate::projects::needs_repo(&project, "commands")?;
    let (dir, _) = crate::runconfig::checkout_dir(&st, &project, w.worktree_id.as_deref()).await?;
    let trusted = trusted(&st, &id, &project.repo_path).await?;
    let config = match crate::runconfig::remote_file(&st, w.worktree_id.as_deref()).await? {
        Some(remote) => crate::runconfig::effective_for_file(&st, &id, remote.file.as_deref()).await,
        None => crate::runconfig::load_effective(&st, &id, &dir).await,
    };
    let (mut commands, error) = match config {
        Ok(c) => (command_trust::of_config(&c), None),
        Err(e) => (vec![], Some(e.message().to_string())),
    };
    if w.worktree_id.is_none() {
        for (_, c) in git_settings(&project.repo_path).await? {
            match commands.iter_mut().find(|o| o.fingerprint == c.fingerprint) {
                Some(o) => o.uses.extend(c.uses),
                None => commands.push(c),
            }
        }
    }
    let untrusted: Vec<String> =
        commands.iter().filter(|c| !trusted.contains(&c.fingerprint)).map(|c| c.fingerprint.clone()).collect();
    let worktrees = match w.worktree_id {
        Some(_) => vec![],
        None => {
            let shown: HashSet<&str> = untrusted.iter().map(String::as_str).collect();
            waiting_in_worktrees(&st, &id, &trusted, &shown).await?
        }
    };
    Ok(Json(ProjectCommands { commands, untrusted, error, worktrees }))
}

/// The project's worktrees with commands waiting on approval, less those already `shown` (PDT-611). A worktree whose
/// configuration can't be read has nothing to approve yet.
async fn waiting_in_worktrees(
    st: &AppState,
    project_id: &str,
    trusted: &HashSet<String>,
    shown: &HashSet<&str>,
) -> Result<Vec<WorktreeCommands>, ApiError> {
    let tickets: Vec<_> =
        st.store.list_active_attempts().await?.into_iter().filter(|a| a.project_id == project_id).collect();
    let mut out = Vec::new();
    for wt in st.store.list_worktrees(project_id).await? {
        // A remote worktree's path is that instance's, not a folder here (PDT-941).
        let Some(dir) = wt.local_path().filter(|d| d.is_dir()) else {
            continue;
        };
        let Ok(config) = crate::runconfig::load_effective(st, project_id, &dir).await else { continue };
        let commands: Vec<ConfigCommand> = command_trust::untrusted(command_trust::of_config(&config), trusted)
            .into_iter()
            .filter(|c| !shown.contains(c.fingerprint.as_str()))
            .collect();
        if commands.is_empty() {
            continue;
        }
        let ticket_key = tickets
            .iter()
            .find(|a| a.attempt.worktree_id.as_deref() == Some(wt.id.as_str()))
            .map(|a| a.ticket_key.clone());
        out.push(WorktreeCommands { worktree_id: wt.id, branch: wt.branch, ticket_key, commands });
    }
    Ok(out)
}

#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrustCommands {
    pub fingerprints: Vec<String>,
}

/// `POST /api/projects/{id}/commands/trust`: the user approves these commands (only from PDT's web app).
pub(crate) async fn trust(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(input): ApiJson<TrustCommands>,
) -> Result<StatusCode, ApiError> {
    st.project(&id).await?;
    if !crate::untrusted::from_ui(&st, &headers)? {
        return Err(ApiError::forbidden(
            codes::NOT_THE_USER,
            "only the user can approve a command, in PDT; ask them to",
        ));
    }
    st.store.trust_commands(&id, &input.fingerprints, now_ms()).await?;
    settle(&st, &id, &input.fingerprints.into_iter().collect()).await;
    sync_git_settings(&st, &st.project(&id).await?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::{get, post};
    axum::Router::new().route("/projects/{id}/commands", get(list)).route("/projects/{id}/commands/trust", post(trust))
}
