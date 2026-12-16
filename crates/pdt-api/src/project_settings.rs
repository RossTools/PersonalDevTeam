use crate::error::{ApiError, codes};
use crate::extract::ApiPath;
use crate::routes::AppState;
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use pdt_core::host::{CredentialPolicy, effective_credentials};
use pdt_core::integration::IntegrationSettings;
use pdt_core::policy::{AgentDocuments, AutoStart, AutoStartOrder, MergeBy, ProjectPolicy, TriageApproval};
use pdt_store::ProjectSettings;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectSettingsView {
    /// The project's own choice; null means it follows the host setting.
    pub agent_credentials: Option<CredentialPolicy>,
    pub effective_credentials: CredentialPolicy,
    /// Host overrides of the repo's `.pdt/project.toml`, as TOML text.
    pub run_overrides: Option<String>,
    /// Given to every agent session in the project, after PDT's own context (kept on this host, not in the repo).
    pub agent_instructions: Option<String>,
    /// Merge… goes through the attempt's pull request only (no local merge into the base branch).
    pub merge_via_pr: bool,
    /// The permission mode of every persona's session here, over the persona's own (null: the persona's, else the
    /// host default).
    pub agent_permission_mode: Option<pdt_core::conversation::PermissionMode>,
    /// Who may merge, approvals, the running-attempt cap and auto-start.
    pub policy: ProjectPolicy,
    /// Its settings for each enabled integration it is linked to, by the integration's id (PDT-174): `connection` and
    /// the fields `GET /api/integrations/project-settings` declares. A turned-off integration's are kept but not shown
    /// (PDT-173).
    #[ts(type = "Record<string, Record<string, unknown>>")]
    pub integrations: BTreeMap<String, IntegrationSettings>,
}

/// Replaces `agentCredentials` and `runOverrides`. `agentInstructions` ("" clears it), `mergeViaPr`,
/// `agentPermissionMode` ("" clears it), the policies (`maxRunningAttempts` 0 clears it) and each integration named in
/// `integrations` are replaced when present,
/// so a client that does not know them keeps them.
#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectSettingsInput {
    pub agent_credentials: Option<CredentialPolicy>,
    pub run_overrides: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub agent_instructions: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub merge_via_pr: Option<bool>,
    /// `ask`, `accept_edits`, `plan`, `bypass`, or "" for none.
    #[serde(default)]
    #[ts(optional)]
    pub agent_permission_mode: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub merge_by: Option<MergeBy>,
    #[serde(default)]
    #[ts(optional)]
    pub require_approval: Option<bool>,
    /// 0 clears it (no cap).
    #[serde(default)]
    #[ts(optional)]
    pub max_running_attempts: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub auto_start: Option<AutoStart>,
    /// `priority` (most urgent first, then rank) or `rank` (PDT-218).
    #[serde(default)]
    #[ts(optional)]
    pub auto_start_order: Option<AutoStartOrder>,
    /// Tickets with any of these labels skip `requireApproval` ([] clears them).
    #[serde(default)]
    #[ts(optional)]
    pub approval_exempt_labels: Option<Vec<String>>,
    /// The PM may create and edit tickets and message sessions here without asking (PDT-81).
    #[serde(default)]
    #[ts(optional)]
    pub pm_acts: Option<bool>,
    /// What other agents may do to the project's documents without asking: `off`, `own_ticket` or `project`
    /// (PDT-618). Only the user changes it, from PDT's web app.
    #[serde(default)]
    #[ts(optional)]
    pub agent_documents: Option<AgentDocuments>,
    /// Auto-start takes a ticket only once it has gone this many seconds unchanged (PDT-146); 0: at once.
    #[serde(default)]
    #[ts(optional)]
    pub start_delay_seconds: Option<u32>,
    /// An automated merge waits for green CI on the pull request's head (PDT-151).
    #[serde(default)]
    #[ts(optional)]
    pub require_green_ci: Option<bool>,
    /// Tickets triage drafts wait for Approve or Reject in the Inbox (`inbox`), or not (`off`) (PDT-225).
    #[serde(default)]
    #[ts(optional)]
    pub triage_approval: Option<TriageApproval>,
    /// When conflicts with the base are resolved: `merge_time` (once, when the ticket is next to merge) or
    /// `immediately` (its agent is told at once) (PDT-328).
    #[serde(default)]
    #[ts(optional)]
    pub resolve_conflicts: Option<pdt_core::policy::ResolveConflicts>,
    /// The areas "Pick up tickets" keeps to one ticket in flight at a time (replaces the list; PDT-329).
    #[serde(default)]
    #[ts(optional)]
    pub hot_areas: Option<Vec<String>>,
    /// A ticket without areas may start alongside a hot area's ticket in flight (and the other way round).
    #[serde(default)]
    #[ts(optional)]
    pub untagged_alongside_hot: Option<bool>,
    /// Integration settings by integration id: each one named is set (keys left out keep their values), null or a
    /// `connection` of "" unlinks it, and integrations not named are kept.
    #[serde(default)]
    #[ts(optional, type = "Record<string, Record<string, unknown> | null>")]
    pub integrations: Option<BTreeMap<String, Option<IntegrationSettings>>>,
}

/// The highest running-attempt cap a project can set.
const MAX_RUNNING_ATTEMPTS: u32 = 100;
/// The longest start delay a project can set: a day.
const MAX_START_DELAY_SECONDS: u32 = 24 * 60 * 60;

pub(crate) async fn view(st: &AppState, project_id: &str) -> Result<ProjectSettingsView, ApiError> {
    st.project(project_id).await?;
    let p = st.store.get_project_settings(project_id).await?;
    let host = st.store.get_host_settings().await?.agent_credentials;
    let reg = st.registry();
    let mut integrations = p.integrations;
    integrations.retain(|id, _| reg.project_settings().any(|s| s.integration == *id));
    Ok(ProjectSettingsView {
        agent_credentials: p.agent_credentials,
        effective_credentials: effective_credentials(host, p.agent_credentials),
        run_overrides: p.run_overrides,
        agent_instructions: p.agent_instructions,
        merge_via_pr: p.merge_via_pr,
        agent_permission_mode: p.agent_permission_mode,
        policy: p.policy,
        integrations,
    })
}

/// A connection name, checked to be a connection of `kind`; None for "" (unlink).
async fn linked_connection(st: &AppState, name: &str, kind: &str) -> Result<Option<String>, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    match st.store.connection_by_name(name).await? {
        Some(c) if c.kind == kind => Ok(Some(c.name)),
        Some(c) => Err(ApiError::invalid(format!("{} is a {} connection, not {kind}", c.name, c.kind))),
        None => Err(ApiError::invalid(format!("no connection is called {name}"))),
    }
}

/// The fingerprints of the commands the overrides alone configure (none when they are absent or ApiError::invalid alone).
fn override_commands(text: Option<&str>) -> std::collections::HashSet<String> {
    text.and_then(crate::runconfig::overrides_only)
        .map(|c| pdt_core::command_trust::of_config(&c).into_iter().map(|c| c.fingerprint).collect())
        .unwrap_or_default()
}

pub(crate) async fn get_settings(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<ProjectSettingsView>, ApiError> {
    Ok(Json(view(&st, &id).await?))
}

pub(crate) async fn put_settings(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    headers: axum::http::HeaderMap,
    payload: Result<Json<ProjectSettingsInput>, JsonRejection>,
) -> Result<Json<ProjectSettingsView>, ApiError> {
    let Json(input) = payload?;
    let from_ui = crate::untrusted::from_ui(&st, &headers)?;
    st.project(&id).await?;
    let run_overrides = input.run_overrides.filter(|t| !t.trim().is_empty());
    if let Some(t) = &run_overrides {
        crate::runconfig::validate_overrides(t)?;
    }
    let current = st.store.get_project_settings(&id).await?;
    // Letting agents change documents unasked is the user's to decide (PDT-618): an agent can't give itself that.
    if input.agent_documents.is_some_and(|d| d != current.policy.agent_documents) && !from_ui {
        return Err(ApiError::forbidden(
            codes::NOT_THE_USER,
            "only the user can change what agents may do to documents without asking, in PDT's project settings",
        ));
    }
    // The overrides' commands before this write: an agent may have put them there, and resending them (every section's
    // save sends the stored overrides back) is no approval of them.
    let stored: std::collections::HashSet<String> = override_commands(current.run_overrides.as_deref());
    let agent_instructions = match input.agent_instructions.as_deref() {
        Some(text) => pdt_core::agent_context::clean_project_instructions(Some(text)).map_err(ApiError::invalid)?,
        None => current.agent_instructions,
    };
    let agent_permission_mode = match input.agent_permission_mode.as_deref().map(str::trim) {
        None => current.agent_permission_mode,
        Some("") => None,
        Some(m) => Some(
            pdt_core::conversation::PermissionMode::parse(m)
                .ok_or_else(|| ApiError::invalid(format!("{m} is not a permission mode")))?,
        ),
    };
    let max_running_attempts = match input.max_running_attempts {
        None => current.policy.max_running_attempts,
        Some(0) => None,
        Some(n) if n > MAX_RUNNING_ATTEMPTS => {
            return Err(ApiError::invalid(format!(
                "the running-attempt cap is at most {MAX_RUNNING_ATTEMPTS} (0: no cap)"
            )));
        }
        Some(n) => Some(n),
    };
    if input.start_delay_seconds.is_some_and(|d| d > MAX_START_DELAY_SECONDS) {
        return Err(ApiError::invalid(format!("the start delay is at most {MAX_START_DELAY_SECONDS} seconds")));
    }
    let approval_exempt_labels = match &input.approval_exempt_labels {
        None => current.policy.approval_exempt_labels,
        Some(l) => pdt_core::ticket::normalize_labels(l).map_err(|e| ApiError::invalid(e.to_string()))?,
    };
    let hot_areas = match &input.hot_areas {
        None => current.policy.hot_areas,
        Some(a) => pdt_core::ticket::normalize_areas(a).map_err(|e| ApiError::invalid(e.to_string()))?,
    };
    let policy = ProjectPolicy {
        merge_by: input.merge_by.unwrap_or(current.policy.merge_by),
        require_approval: input.require_approval.unwrap_or(current.policy.require_approval),
        max_running_attempts,
        auto_start: input.auto_start.unwrap_or(current.policy.auto_start),
        auto_start_order: input.auto_start_order.unwrap_or(current.policy.auto_start_order),
        approval_exempt_labels,
        pm_acts: input.pm_acts.unwrap_or(current.policy.pm_acts),
        agent_documents: input.agent_documents.unwrap_or(current.policy.agent_documents),
        start_delay_seconds: input.start_delay_seconds.unwrap_or(current.policy.start_delay_seconds),
        require_green_ci: input.require_green_ci.unwrap_or(current.policy.require_green_ci),
        triage_approval: input.triage_approval.unwrap_or(current.policy.triage_approval),
        resolve_conflicts: input.resolve_conflicts.unwrap_or(current.policy.resolve_conflicts),
        hot_areas,
        untagged_alongside_hot: input.untagged_alongside_hot.unwrap_or(current.policy.untagged_alongside_hot),
    };
    let mut integrations = current.integrations;
    let reg = st.registry();
    for (id, given) in input.integrations.unwrap_or_default() {
        let applied = match given {
            None => None,
            Some(given) => reg.apply_project_settings(&id, &given, integrations.get(&id)).map_err(ApiError::invalid)?,
        };
        match applied {
            None => {
                integrations.remove(&id);
            }
            Some((schema, mut settings)) => {
                let name = settings.get("connection").and_then(|c| c.as_str()).unwrap_or_default().to_string();
                let Some(name) = linked_connection(&st, &name, &schema.connection_kind).await? else {
                    integrations.remove(&id);
                    continue;
                };
                settings.insert("connection".into(), name.into());
                integrations.insert(id, settings);
            }
        }
    }
    let settings = ProjectSettings {
        run_overrides,
        agent_credentials: input.agent_credentials,
        agent_instructions,
        merge_via_pr: input.merge_via_pr.unwrap_or(current.merge_via_pr),
        agent_permission_mode,
        policy,
        integrations,
    };
    // The commands the user wrote in PDT's settings are theirs: approved (PDT-405). An API caller's are not.
    // The commands the user writes in PDT's settings are theirs: those new in this write are approved (PDT-405). The
    // ones already stored keep their state, and an API caller's are never approved.
    let approved: Vec<String> = if from_ui {
        override_commands(settings.run_overrides.as_deref()).into_iter().filter(|f| !stored.contains(f)).collect()
    } else {
        vec![]
    };
    st.store.put_project_settings(&id, &settings).await?;
    if !approved.is_empty() {
        st.store.trust_commands(&id, &approved, crate::routes::now_ms()).await?;
    }
    Ok(Json(view(&st, &id).await?))
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::get;
    axum::Router::new().route("/projects/{id}/settings", get(get_settings).put(put_settings))
}
