//! Secrets agents and workflows use by name, never pasted into the chat (PDT-158). The user keeps them in Settings → Secrets or types one into the
//! Inbox when an agent asks (`request_secret`); the values live in the OS keychain (account `secret:<id>`) and in the
//! store's [`Redactor`](pdt_core::secret::Redactor), which replaces them with `[secret:<name>]` in everything PDT
//! stores, shows or logs. Agents use them through `run_with_secrets` and `write_secret_file`, workflows through
//! `{{secret.<name>}}` and `{"$secret": "<name>"}`, filled in at the moment of the call; every use is recorded.

use crate::error::{ApiError, OrNotFound, codes};
use crate::extract::ApiPath;
use crate::routes::{AppState, now_ms};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use pdt_core::inbox::{InboxAnswer, InboxItem, InboxKind};
use pdt_core::limits::OUTPUT_CAP;
use pdt_core::secret::{self, NewSecret, Secret, SecretPatch, SecretUse, User};
use pdt_core::session::Session;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// The keychain account of a secret's value.
fn account(id: &str) -> String {
    format!("secret:{id}")
}

async fn keychain_get(st: &AppState, s: &Secret) -> Result<Option<String>, String> {
    let (secrets, acct, what) = (st.secrets.clone(), account(&s.id), format!("the secret {}", s.name));
    tokio::task::spawn_blocking(move || secrets.get(&acct).map_err(|e| e.naming(&acct, &what)))
        .await
        .map_err(crate::workflow::err)?
        .map_err(|e| ApiError::keychain(e).message().to_string())
}

async fn keychain_set(st: &AppState, id: &str, value: &str) -> Result<(), ApiError> {
    let (secrets, acct, value) = (st.secrets.clone(), account(id), value.to_string());
    crate::routes::blocking(move || secrets.set(&acct, &value)).await?.map_err(ApiError::keychain)
}

async fn keychain_delete(st: &AppState, id: &str) -> Result<(), ApiError> {
    let (secrets, acct) = (st.secrets.clone(), account(id));
    crate::routes::blocking(move || secrets.delete(&acct)).await?.map_err(ApiError::keychain)
}

/// Reads every secret's value into the redactor, so they are redacted from the start. pdtd runs it in the background
/// as it starts (the keychain may be slow or ask); a value it can't read now is read when first used.
pub async fn load_known(st: &AppState) {
    let list = match st.store.list_secrets().await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, "could not list the secrets");
            return;
        }
    };
    for s in list {
        match keychain_get(st, &s).await {
            Ok(Some(v)) => know(st, &s, &v),
            Ok(None) => tracing::warn!(secret = %s.name, "a secret has no value in the keychain"),
            Err(e) => tracing::warn!(secret = %s.name, error = %e, "could not read a secret from the keychain"),
        }
    }
}

/// Gives the redactor `s`'s value, shown as `[secret:<name>]`. It is keyed by the keychain account (`secret:<id>`),
/// never the name: PDT keeps its own values there too, under keys a user's secret could otherwise be named
/// (`update-token`), and [`Redacting`](crate::secrets::Redacting) leaves `secret:` accounts to the vault (PDT-644).
/// A value it replaces stays redacted ([`forget`]).
fn know(st: &AppState, s: &Secret, v: &str) {
    let (r, acct) = (st.store.redactor(), account(&s.id));
    if r.value(&acct).is_some_and(|old| old != v) {
        r.retire(&acct);
    }
    r.set_labelled(&acct, v, &s.name);
}

/// No longer `s`'s value, but still redacted for the daemon's life (PDT-888): the old value can still be in a file
/// `write_secret_file` wrote or in a transcript, for an agent to read back.
fn forget(st: &AppState, s: &Secret) {
    st.store.redactor().retire(&account(&s.id));
}

/// A secret's value: known already, else from the keychain (and known from then on).
pub(crate) async fn value(st: &AppState, s: &Secret) -> Result<String, String> {
    if let Some(v) = st.store.redactor().value(&account(&s.id)) {
        return Ok(v);
    }
    let v = keychain_get(st, s)
        .await?
        .ok_or_else(|| format!("the secret {} has no value: set it in Settings → Secrets", s.name))?;
    know(st, s, &v);
    Ok(v)
}

async fn put_value(st: &AppState, s: &Secret, value: &str) -> Result<(), ApiError> {
    keychain_set(st, &s.id, value).await?;
    know(st, s, value);
    Ok(())
}

/// Who used a secret and how, for the audit list.
pub(crate) struct Usage {
    pub by: String,
    pub how: String,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
}

/// The values of the secrets `names` (as written), for `who`; each use is recorded. Err names the first secret that
/// is missing or that `who` may not use.
pub(crate) async fn values_for(
    st: &AppState,
    names: &[String],
    who: User<'_>,
    usage: &Usage,
) -> Result<HashMap<String, String>, String> {
    values_checked(st, names, Some(who), usage).await
}

/// [`values_for`] for the user's own use (Settings → MCP servers → Test): no project or persona limit applies.
pub(crate) async fn values_for_user(
    st: &AppState,
    names: &[String],
    usage: &Usage,
) -> Result<HashMap<String, String>, String> {
    values_checked(st, names, None, usage).await
}

async fn values_checked(
    st: &AppState,
    names: &[String],
    who: Option<User<'_>>,
    usage: &Usage,
) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for n in names {
        if out.contains_key(n) {
            continue;
        }
        let (s, v) = lookup(st, n, who).await?;
        record_use(st, &s, usage, None).await;
        out.insert(n.clone(), v);
    }
    Ok(out)
}

/// The secret called `n` and its value, when `who` (None: the user) may use it; Err says why not.
pub(crate) async fn lookup(st: &AppState, n: &str, who: Option<User<'_>>) -> Result<(Secret, String), String> {
    let s = st.store.secret_by_name(n).await.map_err(crate::workflow::err)?.ok_or_else(|| {
        format!("no secret is called {n}: the user adds it in Settings → Secrets (agents ask with request_secret)")
    })?;
    if who.is_some_and(|w| !s.allows(w)) {
        return Err(format!("the secret {} may not be used here: the user can allow it in Settings → Secrets", s.name));
    }
    let v = value(st, &s).await?;
    Ok((s, v))
}

/// Records a use of `s` (on `instance`, a remote instance it was forwarded to; None: here).
pub(crate) async fn record_use(st: &AppState, s: &Secret, usage: &Usage, instance: Option<&str>) {
    let u = SecretUse {
        id: 0,
        secret_id: s.id.clone(),
        at: now_ms(),
        by: usage.by.clone(),
        how: usage.how.clone(),
        session_id: usage.session_id.clone(),
        run_id: usage.run_id.clone(),
        instance: instance.map(String::from),
    };
    if let Err(e) = st.store.record_secret_use(&u).await {
        tracing::warn!(secret = %s.name, error = %e, "could not record a secret's use");
    }
}

pub(crate) fn session_user(s: &Session) -> User<'_> {
    User::Agent { project: &s.project_id, persona: s.persona.as_ref().map(|p| p.id.as_str()) }
}

pub(crate) fn session_usage(s: &Session, how: &str) -> Usage {
    Usage { by: s.title.clone(), how: how.into(), session_id: Some(s.id.clone()), run_id: None }
}

// ---- the Settings page ----

async fn load(st: &AppState, id: &str) -> Result<Secret, ApiError> {
    st.store.get_secret(id).await?.or_404("secret")
}

/// Project and persona ids, each checked to exist.
async fn access(
    st: &AppState,
    projects: Vec<String>,
    personas: Vec<String>,
) -> Result<(Vec<String>, Vec<String>), ApiError> {
    let clean = |l: Vec<String>| {
        let mut l: Vec<String> = l.into_iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
        l.sort();
        l.dedup();
        l
    };
    let (projects, personas) = (clean(projects), clean(personas));
    for p in &projects {
        // A remote project's own secrets are kept here for its owner's sessions (PDT-637).
        if st.store.get_project(p).await?.is_none() && st.store.get_remote_project(p).await?.is_none() {
            return Err(ApiError::invalid(format!("no project has the id {p}")));
        }
    }
    for p in &personas {
        if st.store.get_persona(p).await?.is_none() {
            return Err(ApiError::invalid(format!("no persona has the id {p}")));
        }
    }
    Ok((projects, personas))
}

/// `GET /api/secrets`: names, access and last use, never values.
pub(crate) async fn list(State(st): State<AppState>) -> Result<Json<Vec<Secret>>, ApiError> {
    Ok(Json(st.store.list_secrets().await?))
}

/// `GET /api/secrets/store`: where values are kept (the keychain, or the data folder's file on Linux without one).
pub(crate) async fn store_info(State(st): State<AppState>) -> Json<crate::secrets::SecretStoreInfo> {
    Json(st.secret_store.clone())
}

/// `POST /api/secrets`.
pub(crate) async fn create(
    State(st): State<AppState>,
    payload: Result<Json<NewSecret>, JsonRejection>,
) -> Result<(StatusCode, Json<Secret>), ApiError> {
    let Json(n) = payload?;
    let s = new_secret(&st, n).await?;
    Ok((StatusCode::CREATED, Json(s)))
}

async fn new_secret(st: &AppState, n: NewSecret) -> Result<Secret, ApiError> {
    let name = secret::valid_name(&n.name).map_err(ApiError::invalid)?;
    secret::valid_value(&n.value).map_err(ApiError::invalid)?;
    let description =
        secret::valid_description(n.description.as_deref().unwrap_or_default()).map_err(ApiError::invalid)?;
    let (projects, personas) = access(st, n.projects.unwrap_or_default(), n.personas.unwrap_or_default()).await?;
    if st.store.secret_by_name(&name).await?.is_some() {
        return Err(exists(&name));
    }
    let now = now_ms();
    let s = Secret {
        id: uuid::Uuid::now_v7().to_string(),
        name,
        description,
        projects,
        personas,
        created_at: now,
        updated_at: now,
        last_used_at: None,
        last_used_by: None,
    };
    // The value first: a row is never there without one.
    put_value(st, &s, &n.value).await?;
    if let Err(e) = st.store.insert_secret(&s).await {
        // The value goes too, or the keychain keeps a secret no row names: tried twice (a busy keychain), then logged.
        if keychain_delete(st, &s.id).await.is_err()
            && let Err(e) = keychain_delete(st, &s.id).await
        {
            tracing::warn!(secret = %s.name, error = %e, "could not remove a secret's value after its row failed; the keychain keeps it");
        }
        forget(st, &s);
        return Err(match e {
            pdt_store::StoreError::Conflict(_) => exists(&s.name),
            other => other.into(),
        });
    }
    Ok(s)
}

fn exists(name: &str) -> ApiError {
    ApiError::conflict(codes::SECRET_EXISTS, format!("a secret is already called {name}"))
}

/// `PATCH /api/secrets/{id}`: its description, who may use it, or a new value.
pub(crate) async fn patch(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<SecretPatch>, JsonRejection>,
) -> Result<Json<Secret>, ApiError> {
    let Json(p) = payload?;
    let mut s = load(&st, &id).await?;
    if let Some(d) = &p.description {
        s.description = secret::valid_description(d).map_err(ApiError::invalid)?;
    }
    if p.projects.is_some() || p.personas.is_some() {
        let projects = p.projects.unwrap_or_else(|| s.projects.clone());
        let personas = p.personas.unwrap_or_else(|| s.personas.clone());
        (s.projects, s.personas) = access(&st, projects, personas).await?;
    }
    if let Some(v) = &p.value {
        secret::valid_value(v).map_err(ApiError::invalid)?;
        put_value(&st, &s, v).await?;
    }
    s.updated_at = now_ms();
    st.store.update_secret(&s).await?;
    Ok(Json(s))
}

/// `DELETE /api/secrets/{id}`: the value leaves the keychain, the row and its uses go.
pub(crate) async fn delete(State(st): State<AppState>, ApiPath(id): ApiPath<String>) -> Result<StatusCode, ApiError> {
    let s = load(&st, &id).await?;
    keychain_delete(&st, &s.id).await?;
    st.store.delete_secret(&s.id).await?;
    forget(&st, &s);
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/secrets/{id}/uses`: the newest 200 uses.
pub(crate) async fn uses(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Vec<SecretUse>>, ApiError> {
    let s = load(&st, &id).await?;
    Ok(Json(st.store.secret_uses(&s.id, 200).await?))
}

pub(crate) fn router() -> axum::Router<AppState> {
    use axum::routing::get;
    axum::Router::new()
        .route("/secrets", get(list).post(create))
        .route("/secrets/store", get(store_info))
        .route("/secrets/remote", get(crate::exec::remote_secrets))
        .route("/secrets/{id}", axum::routing::patch(patch).delete(delete))
        .route("/secrets/{id}/uses", get(uses))
}

// ---- pdt-mcp's tools ----

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RequestSecret {
    /// The secret's name: letters, digits, `_` and `-` (`NPM_TOKEN`).
    pub name: String,
    /// What it is for, for the user: one sentence.
    pub purpose: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunWithSecrets {
    /// A command line, run by the shell (`sh -c` on macOS and Linux, `cmd /C` on Windows). Secrets go in `env`,
    /// never in the command.
    pub command: String,
    /// Environment variables for it: `"secret:<name>"` is that secret's value, any other value is used as it is.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The folder it runs in: the session's when left out; a relative path is under the session's.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Seconds before it is stopped (default 120, at most 1800).
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WriteSecretFile {
    /// The file to write (made or replaced): a relative path is under the session's folder.
    pub path: String,
    /// Its content, with `{{secret.<name>}}` where a secret's value goes (`NPM_TOKEN={{secret.NPM_TOKEN}}`).
    pub template: String,
}

/// `list_secrets`: the secrets this session may use.
pub(crate) async fn list_tool(st: &AppState, s: &Session) -> Result<Value, String> {
    let all = st.store.list_secrets().await.map_err(crate::workflow::err)?;
    let mut mine: Vec<Value> = all
        .iter()
        .filter(|x| x.allows(session_user(s)))
        .map(|x| json!({"name": x.name, "description": x.description}))
        .collect();
    // On a remote instance, the secrets it keeps for the project too (they win on a name clash).
    if let Some(i) = &s.instance
        && let Ok(joined) = crate::exec::remote_instance(st, &s.project_id, &i.id).await
    {
        mine.retain(|x| !joined.secrets.iter().any(|n| x["name"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(n))));
        mine.extend(
            joined.secrets.iter().map(|n| json!({"name": n, "description": format!("kept on {}", joined.name)})),
        );
    }
    Ok(json!({"secrets": mine,
              "use": "run_with_secrets (env: {\"VAR\": \"secret:<name>\"}) or write_secret_file ({{secret.<name>}}); \
                      request_secret asks the user for one that is missing."}))
}

/// `request_secret`: one the session may use already is `stored`; otherwise the user is asked for it in the Inbox.
pub(crate) async fn request_tool(st: &AppState, s: &Session, a: RequestSecret) -> Result<Value, String> {
    let name = secret::valid_name(&a.name)?;
    let purpose = a.purpose.trim();
    if purpose.is_empty() {
        return Err("say what the secret is for (purpose): the user reads it".into());
    }
    if let Some(x) = st.store.secret_by_name(&name).await.map_err(crate::workflow::err)? {
        if x.allows(session_user(s)) {
            return Ok(json!({"name": x.name, "stored": true}));
        }
        return Err(format!(
            "the secret {} exists but this session may not use it: the user can allow it in Settings → Secrets",
            x.name
        ));
    }
    let title = format!("Secret {name}: {purpose}");
    let body = json!({"name": name, "purpose": purpose, "sessionTitle": s.title});
    let item = crate::workflow::agent::ask(st, s, InboxKind::Secret, title, body).await?;
    Ok(json!({"name": name, "requested": true, "inboxItemId": item.id,
              "message": "The user enters the value in PDT's Inbox, never in this chat. You will get a message once it \
                          is stored (never the value); end your turn now."}))
}

/// The Inbox's answer to a `request_secret`: the value goes to the keychain, the agent hears only that it is stored.
pub(crate) async fn answer_request(st: &AppState, item: &InboxItem, answer: &InboxAnswer) -> Result<Value, String> {
    let v = answer.secret.as_deref().ok_or("enter the secret's value")?;
    secret::valid_value(v)?;
    let name = item.body.get("name").and_then(Value::as_str).ok_or("the request names no secret")?.to_string();
    let purpose = item.body.get("purpose").and_then(Value::as_str).unwrap_or_default();
    // Its session must still be there to tell.
    crate::workflow::agent::asker(st, item).await?;
    let api = |e: ApiError| e.message().to_string();
    let s = match st.store.secret_by_name(&name).await.map_err(crate::workflow::err)? {
        // Added meanwhile: the user's entry replaces its value.
        Some(s) => {
            put_value(st, &s, v).await.map_err(api)?;
            s
        }
        None => {
            let n = NewSecret {
                name: name.clone(),
                description: Some(purpose.chars().take(500).collect()),
                // The asking project's agents and workflows; the user widens it in Settings → Secrets.
                projects: Some(item.project_id.iter().cloned().collect()),
                personas: None,
                value: v.to_string(),
            };
            new_secret(st, n).await.map_err(api)?
        }
    };
    let text = format!(
        "The secret {0} is stored. Use it with run_with_secrets (env: {{\"VAR\": \"secret:{0}\"}}) or write_secret_file \
         ({{{{secret.{0}}}}}); its value is never shown to you.",
        s.name
    );
    crate::workflow::agent::reply(st, item, &text, json!({"name": s.name, "stored": true})).await?;
    Ok(json!({"name": s.name, "stored": true}))
}

/// A folder or file a secret tool uses (PDT-404): inside the session's folder ([`secret::checkout_path`]), and what of
/// it is already on disk resolves inside it too and into no `.git` folder, so a symlink can't lead it elsewhere.
fn session_path(cwd: &str, given: Option<&str>) -> Result<PathBuf, String> {
    let base = PathBuf::from(cwd);
    let path = secret::checkout_path(&base, given)?;
    let root = std::fs::canonicalize(&base).map_err(|e| format!("this session's folder {}: {e}", base.display()))?;
    let mut on_disk = path.as_path();
    while std::fs::symlink_metadata(on_disk).is_err() {
        on_disk = on_disk.parent().ok_or_else(|| format!("{} is not in this session's folder", path.display()))?;
    }
    inside(&root, on_disk, &path)?;
    Ok(path)
}

/// `on_disk` (`path` or a folder it is in) resolves inside `root` and into no `.git` folder.
fn inside(root: &std::path::Path, on_disk: &std::path::Path, path: &std::path::Path) -> Result<(), String> {
    let real = std::fs::canonicalize(on_disk).map_err(|e| format!("{}: {e}", on_disk.display()))?;
    let rel = real.strip_prefix(root).map_err(|_| format!("{} leads outside this session's folder", path.display()))?;
    if rel.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
        return Err(format!("{} leads into a .git folder: secret tools never write there", path.display()));
    }
    Ok(())
}

const DEFAULT_TIMEOUT_SECS: u64 = 120;
const MAX_TIMEOUT_SECS: u64 = 1800;

/// What `run_with_secrets` refuses before it asks the user: the secrets it names and (for a session on this
/// instance) the folder it runs in; a remote instance checks its own folder.
pub(crate) fn check_run(s: &Session, a: &RunWithSecrets) -> Result<Vec<String>, String> {
    let names = run_names(a)?;
    if s.instance.is_none() {
        run_dir(&s.cwd, a)?;
    }
    Ok(names)
}

/// The secrets a `run_with_secrets` names: at least one, all in `env`.
pub(crate) fn run_names(a: &RunWithSecrets) -> Result<Vec<String>, String> {
    if a.command.trim().is_empty() {
        return Err("the command is empty".into());
    }
    if !secret::template_names(&a.command).is_empty() {
        return Err("secrets go in env (\"VAR\": \"secret:<name>\"), never in the command line".into());
    }
    let names: Vec<String> = a.env.values().filter_map(|v| secret::env_ref(v)).map(String::from).collect();
    // It is for using secrets, not a way round the agent's own shell and its sandbox (PDT-404).
    if names.is_empty() {
        return Err("name a secret in env (\"VAR\": \"secret:<name>\"): run_with_secrets runs only commands that use \
                    one; run anything else with your own shell"
            .into());
    }
    Ok(names)
}

/// The folder a `run_with_secrets` runs in, under the session's folder `cwd`.
fn run_dir(cwd: &str, a: &RunWithSecrets) -> Result<PathBuf, String> {
    let dir = session_path(cwd, a.cwd.as_deref())?;
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    Ok(dir)
}

/// `run_with_secrets`: the command with the secrets in its environment; what it printed comes back redacted. A session
/// on a remote instance runs it there, with the owner's values forwarded for the call (`exec::use_secrets`).
pub(crate) async fn run_tool(st: &AppState, s: &Session, a: RunWithSecrets) -> Result<Value, String> {
    let names = check_run(s, &a)?;
    if s.instance.is_some() {
        return crate::exec::use_secrets(st, s, crate::exec::SecretOp::Run(a), names).await;
    }
    let values = values_for(st, &names, session_user(s), &session_usage(s, "run_with_secrets")).await?;
    let r = st.store.redactor();
    run_in(&s.cwd, &a, &values, &|text, cut| r.string_cut(text, cut)).await
}

/// Runs a `run_with_secrets` in the session's folder `cwd` with `values` (by name as written), its output passed
/// through `redact` (the text, and whether it was cut).
pub(crate) async fn run_in(
    cwd: &str,
    a: &RunWithSecrets,
    values: &HashMap<String, String>,
    redact: &(dyn Fn(&str, bool) -> String + Sync),
) -> Result<Value, String> {
    let dir = run_dir(cwd, a)?;
    let env: BTreeMap<String, String> = a
        .env
        .iter()
        .map(|(k, v)| (k.clone(), secret::env_ref(v).and_then(|n| values.get(n)).cloned().unwrap_or_else(|| v.clone())))
        .collect();
    let out = run_shell(&a.command, &env, &dir, run_limit(a)).await?;
    let mut used: Vec<&String> = values.keys().collect();
    used.sort();
    Ok(json!({
        "exitCode": out.code,
        "timedOut": out.timed_out,
        "stdout": redact(&out.stdout, out.stdout_cut),
        "stderr": redact(&out.stderr, out.stderr_cut),
        "truncated": out.stdout_cut || out.stderr_cut,
        "secrets": used,
    }))
}

/// How long a `run_with_secrets` may run.
pub(crate) fn run_limit(a: &RunWithSecrets) -> std::time::Duration {
    std::time::Duration::from_secs(a.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS).clamp(1, MAX_TIMEOUT_SECS))
}

struct ShellOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    /// Cut at [`OUTPUT_CAP`]: redacted with [`Redactor::string_cut`](pdt_core::secret::Redactor::string_cut).
    stdout_cut: bool,
    stderr_cut: bool,
    timed_out: bool,
}

async fn run_shell(
    command: &str,
    env: &BTreeMap<String, String>,
    dir: &std::path::Path,
    limit: std::time::Duration,
) -> Result<ShellOutput, String> {
    use crate::workflow::nodes::command::{TreeGuard, read_capped};
    use std::process::Stdio;
    #[cfg(windows)]
    let mut cmd = {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.current_dir(dir)
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child =
        pdt_agents::launch::spawn_child(cmd).await.map_err(|e| format!("could not run the command: {e}"))?;
    let mut guard = TreeGuard(child.id());
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take().ok_or("no stderr")?;
    let all = async { tokio::join!(read_capped(stdout, OUTPUT_CAP), read_capped(stderr, OUTPUT_CAP), child.wait()) };
    match tokio::time::timeout(limit, all).await {
        Ok((out, err, status)) => {
            let status = status.map_err(|e| e.to_string())?;
            guard.0 = None;
            Ok(ShellOutput {
                code: status.code(),
                stdout: String::from_utf8_lossy(&out.0).into_owned(),
                stderr: String::from_utf8_lossy(&err.0).into_owned(),
                stdout_cut: out.1,
                stderr_cut: err.1,
                timed_out: false,
            })
        }
        // Dropping the guard kills the process tree.
        Err(_) => Ok(ShellOutput {
            code: None,
            stdout: String::new(),
            stderr: format!("stopped after {} s", limit.as_secs()),
            stdout_cut: false,
            stderr_cut: false,
            timed_out: true,
        }),
    }
}

/// What `write_secret_file` refuses before it asks the user: the secrets it names and (for a session on this
/// instance) the file it writes; a remote instance checks its own folder.
pub(crate) fn check_write(s: &Session, a: &WriteSecretFile) -> Result<Vec<String>, String> {
    let names = write_names(a)?;
    if s.instance.is_none() {
        session_path(&s.cwd, Some(&a.path))?;
    } else {
        secret::checkout_path(std::path::Path::new(&s.cwd), Some(&a.path))?;
    }
    Ok(names)
}

/// The secrets a `write_secret_file` names: at least one, in its template.
pub(crate) fn write_names(a: &WriteSecretFile) -> Result<Vec<String>, String> {
    if a.path.trim().is_empty() {
        return Err("the path is empty".into());
    }
    let names = secret::template_names(&a.template);
    // It is for files with secrets in, not a way round the agent's own edits and its sandbox (PDT-404).
    if names.is_empty() {
        return Err("name a secret in the template ({{secret.<name>}}): write_secret_file writes only files with one \
                    in; write anything else with your own tools"
            .into());
    }
    Ok(names)
}

/// `write_secret_file`: the template with its secrets filled in, written to the file (owner-only on macOS and
/// Linux); nothing of the content comes back. A session on a remote instance writes it there, with the owner's values
/// forwarded for the call (`exec::use_secrets`).
pub(crate) async fn write_file_tool(st: &AppState, s: &Session, a: WriteSecretFile) -> Result<Value, String> {
    let names = check_write(s, &a)?;
    if s.instance.is_some() {
        return crate::exec::use_secrets(st, s, crate::exec::SecretOp::Write(a), names).await;
    }
    let values = values_for(st, &names, session_user(s), &session_usage(s, "write_secret_file")).await?;
    write_in(&s.cwd, &a, &values, &names).await
}

/// Writes a `write_secret_file` under the session's folder `cwd` with `values` (by name as written). The folders and
/// the file are made through a handle on the session's folder (cap-std resolves each step of the path beneath it), so
/// a folder swapped for a symlink between the checks and the write can't lead it outside (PDT-829).
pub(crate) async fn write_in(
    cwd: &str,
    a: &WriteSecretFile,
    values: &HashMap<String, String>,
    names: &[String],
) -> Result<Value, String> {
    let path = session_path(cwd, Some(&a.path))?;
    let rel = path.strip_prefix(cwd).map_err(|_| format!("{} is not in this session's folder", path.display()))?;
    if rel.as_os_str().is_empty() {
        return Err("the path names no file".into());
    }
    let text = secret::fill_template(&a.template, values);
    let (cwd, rel, shown, bytes) = (PathBuf::from(cwd), rel.to_path_buf(), path.clone(), text.len());
    tokio::task::spawn_blocking(move || {
        let dir = cap_std::fs::Dir::open_ambient_dir(&cwd, cap_std::ambient_authority())
            .map_err(|e| format!("this session's folder {}: {e}", cwd.display()))?;
        let parent = open_parent(dir, &cwd, &rel, &shown)?;
        let name = rel.file_name().ok_or("the path names no file")?;
        write_private(&parent, name.as_ref(), text.as_bytes()).map_err(|e| write_err("could not write", &shown, e))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(json!({"path": path.display().to_string(), "bytes": bytes, "secrets": names}))
}

/// The folder `rel`'s file goes in, opened one folder at a time beneath `dir` (made when missing) without following
/// a symlink, so each handle is the real folder of that name: a folder swapped for a link to `.git` after the checks
/// can't take the write there (PDT-891). A `.git` folder on the way is refused. Blocking.
fn open_parent(
    mut dir: cap_std::fs::Dir,
    cwd: &std::path::Path,
    rel: &std::path::Path,
    shown: &std::path::Path,
) -> Result<cap_std::fs::Dir, String> {
    use cap_fs_ext::DirExt;
    let Some(parent) = rel.parent() else { return Ok(dir) };
    let mut at = cwd.to_path_buf();
    for part in parent.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(format!("{} is not in this session's folder", shown.display()));
        };
        if name.eq_ignore_ascii_case(".git") {
            return Err(format!("{} leads into a .git folder: secret tools never write there", shown.display()));
        }
        at.push(name);
        match dir.create_dir(name) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(write_err("could not make", &at, e)),
        }
        dir = dir.open_dir_nofollow(name).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => write_err("could not open", &at, e),
            _ => format!("could not open {}: it is a link or not a folder", at.display()),
        })?;
    }
    Ok(dir)
}

/// cap-std refuses a path that leads out of its folder as `PermissionDenied`.
fn write_err(what: &str, path: &std::path::Path, e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("{what} {}: it leads outside this session's folder", path.display())
        }
        _ => format!("{what} {}: {e}", path.display()),
    }
}

/// Writes `rel` under `dir`, owner-only on macOS and Linux, never through a symlink (PDT-404): it would write wherever
/// that points.
fn write_private(dir: &cap_std::fs::Dir, rel: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use std::io::Write;
    let mut options = cap_std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = dir.open_with(rel, &options)?;
    // An existing file keeps its mode on open: make it owner-only too.
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt;
        f.set_permissions(cap_std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)
}

// ---- workflows ----

/// A step's input with its secrets filled in, just before its node runs (the stored input keeps the references).
/// Only the references the node's `config` itself holds count: they are filled in as the config is resolved again
/// against the run's context, so a reference that comes in as data (a trigger's payload, a ticket's text, an earlier
/// step's output) is neither filled nor an error (`secret::resolve_with_secrets`). `{{secret.<name>}}` must name a
/// secret; `{"$secret": "<name>"}` naming none is left for the node (a connection, for an integration's nodes). Nodes that
/// send text to an agent, or keep it (the workflow's state, a ticket), take no secrets. Without any, `input` is used as it is.
pub(crate) async fn fill_step(
    cx: &crate::workflow::catalog::StepCx<'_>,
    config: &Value,
    input: Value,
) -> Result<Value, String> {
    let named = secret::names_in(config);
    if named.templates.is_empty() && named.refs.is_empty() {
        return Ok(input);
    }
    let st = cx.st;
    let mut names = named.templates.clone();
    for r in &named.refs {
        if st.store.secret_by_name(r).await.map_err(crate::workflow::err)?.is_some() {
            names.push(r.clone());
        }
    }
    if names.is_empty() {
        return Ok(input);
    }
    let kind = &cx.step.kind;
    let to_agent = kind == "session.send"
        || st.registry().catalog().spec(kind).is_some_and(|s| s.category == crate::workflow::catalog::Category::Agent);
    if to_agent {
        return Err(format!("a {kind} step sends its text to an agent: secrets can't go in it"));
    }
    if keeps_text(kind) {
        return Err(format!("a {kind} step keeps its text in PDT: secrets can't go in it"));
    }
    let host;
    let project = match cx.run.project_id.as_deref().or(cx.workflow.project_id.as_deref()) {
        Some(p) => p,
        None => {
            host = st.store.host_project().await.map_err(crate::workflow::err)?.map(|p| p.id).unwrap_or_default();
            host.as_str()
        }
    };
    let usage = Usage {
        by: format!("workflow {}", cx.run.workflow_name),
        how: kind.clone(),
        session_id: None,
        run_id: Some(cx.run.id.clone()),
    };
    let values = values_for(st, &names, User::Workflow { project }, &usage).await?;
    Ok(secret::resolve_with_secrets(config, cx.ctx, &["event"], &values))
}

/// Whether a step of `kind` keeps what it is given (the workflow's state, a ticket's text), where a filled-in secret
/// would stay and be read back (PDT-888).
fn keeps_text(kind: &str) -> bool {
    kind == "state.set" || kind.starts_with("ticket.")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder under the temp dir, resolved (on macOS the temp dir is behind a symlink).
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pdt-vault-{name}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(&dir).unwrap()
    }

    fn open(dir: &std::path::Path) -> cap_std::fs::Dir {
        cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority()).unwrap()
    }

    fn write(path: &str) -> WriteSecretFile {
        serde_json::from_value(json!({"path": path, "template": "k={{secret.k}}\n"})).unwrap()
    }

    #[tokio::test]
    async fn write_in_makes_the_folders_and_writes_the_file() {
        let dir = folder("write-in");
        let cwd = dir.to_str().unwrap();
        let values = HashMap::from([("k".to_string(), "v".to_string())]);
        let out = write_in(cwd, &write("conf/deep/app.env"), &values, &["k".into()]).await.unwrap();
        assert_eq!(out["bytes"], 4);
        assert_eq!(std::fs::read_to_string(dir.join("conf/deep/app.env")).unwrap(), "k=v\n");
        assert!(write_in(cwd, &write("."), &values, &["k".into()]).await.unwrap_err().contains("no file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_written_file_replaces_what_was_there_and_is_owner_only() {
        let dir = folder("write");
        let handle = open(&dir);
        let path = dir.join("app.env");
        write_private(&handle, "app.env".as_ref(), b"k=long-old-value\n").unwrap();
        // An existing file someone made readable by all is cut to the new text and made owner-only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        write_private(&handle, "app.env".as_ref(), b"k=v\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "k=v\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let new = dir.join("new.env");
            write_private(&handle, "new.env".as_ref(), b"x").unwrap();
            assert_eq!(std::fs::metadata(&new).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Windows won't remove a folder that is open.
        drop(handle);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_never_written_through() {
        let (dir, outside) = (folder("link"), folder("outside"));
        let target = outside.join("target.env");
        std::fs::write(&target, "untouched").unwrap();
        std::os::unix::fs::symlink(&target, dir.join("file.env")).unwrap();
        let handle = open(&dir);
        assert!(write_private(&handle, "file.env".as_ref(), b"k=v").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        // A dangling one neither: it would make the file it points at.
        std::os::unix::fs::symlink(outside.join("new.env"), dir.join("dangling.env")).unwrap();
        assert!(write_private(&handle, "dangling.env".as_ref(), b"k=v").is_err());
        assert!(!outside.join("new.env").exists());
        // Nor a folder on the way that is a symlink out, as one swapped in after the checks would be (PDT-829).
        std::os::unix::fs::symlink(&outside, dir.join("conf")).unwrap();
        assert!(write_private(&handle, "conf/x.env".as_ref(), b"k=v").is_err());
        assert!(!outside.join("x.env").exists());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn the_folders_on_the_way_are_never_links_nor_git() {
        let dir = folder("parent");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let opened = open_parent(open(&dir), &dir, "conf/deep/app.env".as_ref(), &dir.join("conf/deep/app.env"));
        assert!(opened.is_ok());
        drop(opened);
        assert!(dir.join("conf").join("deep").is_dir(), "made as it goes");
        let git = open_parent(open(&dir), &dir, ".GIT/hooks/x".as_ref(), &dir.join(".GIT/hooks/x"));
        assert!(git.unwrap_err().contains(".git"));
        // A folder swapped for a link to .git after the checks (PDT-891) is no way in.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join(".git"), dir.join("swapped")).unwrap();
            let r = open_parent(open(&dir), &dir, "swapped/config".as_ref(), &dir.join("swapped/config"));
            assert!(r.unwrap_err().contains("link"));
            assert!(!dir.join(".git").join("config").exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_folders_inside_the_root_and_outside_git_pass() {
        let root = folder("inside");
        let sub = root.join("conf");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(root.join(".git").join("hooks")).unwrap();
        std::fs::create_dir_all(root.join("web").join(".GIT")).unwrap();
        assert!(inside(&root, &root, &root.join("a.env")).is_ok());
        assert!(inside(&root, &sub, &sub.join("a.env")).is_ok());
        let git = root.join(".git").join("hooks");
        assert!(inside(&root, &git, &git.join("pre-commit")).unwrap_err().contains(".git"));
        let upper = root.join("web").join(".GIT");
        assert!(inside(&root, &upper, &upper.join("config")).unwrap_err().contains(".git"), "any case");
        let other = folder("other");
        assert!(inside(&root, &other, &other.join("a.env")).unwrap_err().contains("outside"));
        assert!(inside(&root, &root.join("missing"), &root.join("missing").join("a")).is_err(), "not on disk");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, root.join("away")).unwrap();
            let away = root.join("away");
            assert!(inside(&root, &away, &away.join("a.env")).unwrap_err().contains("outside"));
        }
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
    }
}
