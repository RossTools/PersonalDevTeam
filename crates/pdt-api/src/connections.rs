//! Connections (services that nodes, tools and integrations call, with their secrets in the OS keychain) and the
//! integrations' settings: their API.

use crate::error::{ApiError, OrNotFound, codes};
use crate::extract::ApiPath;
use crate::routes::{AppState, now_ms};
use crate::workflow::routes::body;
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use pdt_core::workflow::api::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

pub(crate) fn secret_account(id: &str) -> String {
    format!("connection:{id}")
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectionInput {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub url: Option<String>,
    #[ts(type = "Record<string, unknown> | null")]
    pub config: Option<Value>,
}

fn valid_name(name: &str) -> Result<String, ApiError> {
    let n = name.trim();
    if n.is_empty() || n.len() > 80 {
        return Err(ApiError::invalid("a connection needs a name of at most 80 characters"));
    }
    Ok(n.to_string())
}

/// What a kind needs in its config, as its integration checks it (a bot: its server's id). A kind of an integration
/// that is turned off (or not built in) is refused.
fn check_config(st: &AppState, kind: &str, config: &Value) -> Result<(), ApiError> {
    let reg = st.registry();
    if let Some(i) = pdt_core::integration::owner_of_connection(kind)
        && !reg.connection_kinds().iter().any(|k| k.id == kind)
    {
        let why = if st.integrations.built().iter().any(|b| b.id() == i.id) {
            "which is turned off (Settings → Plugins)".to_string()
        } else {
            format!("which this {} was built without", pdt_core::brand::SHORT_NAME)
        };
        return Err(ApiError::invalid(format!("{kind} connections are part of the {} integration, {why}", i.label)));
    }
    reg.check_connection_config(kind, config).map_err(ApiError::invalid)
}

pub(crate) async fn list_connections(State(st): State<AppState>) -> Result<Json<Vec<Connection>>, ApiError> {
    Ok(Json(st.store.list_connections().await?))
}

pub async fn create_connection(
    State(st): State<AppState>,
    payload: Result<Json<ConnectionInput>, JsonRejection>,
) -> Result<(StatusCode, Json<Connection>), ApiError> {
    let c = body(payload)?;
    let now = now_ms();
    let config = c.config.unwrap_or(Value::Object(Default::default()));
    if !config.is_object() {
        return Err(ApiError::invalid("config must be an object"));
    }
    let kind = c.kind.unwrap_or_else(|| "http".into()).trim().to_string();
    check_config(&st, &kind, &config)?;
    let conn = Connection {
        id: uuid::Uuid::now_v7().to_string(),
        name: valid_name(c.name.as_deref().unwrap_or_default())?,
        kind,
        url: c.url.unwrap_or_default().trim().to_string(),
        config,
        has_secret: false,
        created_at: now,
        updated_at: now,
        last_error: None,
        last_error_at: None,
    };
    st.store.insert_connection(&conn).await.map_err(|e| match e {
        pdt_store::StoreError::Conflict(_) => {
            ApiError::conflict(codes::CONNECTION_EXISTS, format!("a connection is already called {}", conn.name))
        }
        other => other.into(),
    })?;
    crate::connection_health::forget(&st, &[&conn.name]).await;
    crate::mcp_client::connection_changed(&st, Some(&conn)).await;
    crate::local_network::prompt_soon(&st);
    Ok((StatusCode::CREATED, Json(conn)))
}

async fn load_connection(st: &AppState, id: &str) -> Result<Connection, ApiError> {
    st.store.get_connection(id).await?.or_404("connection")
}

pub(crate) async fn get_connection(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Connection>, ApiError> {
    Ok(Json(load_connection(&st, &id).await?))
}

pub(crate) async fn patch_connection(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<ConnectionInput>, JsonRejection>,
) -> Result<Json<Connection>, ApiError> {
    let p = body(payload)?;
    let mut c = load_connection(&st, &id).await?;
    let old_name = c.name.clone();
    if let Some(n) = p.name {
        c.name = valid_name(&n)?;
    }
    if let Some(k) = p.kind {
        c.kind = k.trim().to_string();
    }
    if let Some(u) = p.url {
        c.url = u.trim().to_string();
    }
    if let Some(cfg) = p.config {
        if !cfg.is_object() {
            return Err(ApiError::invalid("config must be an object"));
        }
        c.config = cfg;
    }
    check_config(&st, &c.kind, &c.config)?;
    c.updated_at = now_ms();
    st.store.update_connection(&c).await.map_err(|e| match e {
        pdt_store::StoreError::Conflict(_) => {
            ApiError::conflict(codes::CONNECTION_EXISTS, format!("a connection is already called {}", c.name))
        }
        other => other.into(),
    })?;
    (c.last_error, c.last_error_at) = (None, None);
    crate::connection_health::forget(&st, &[&old_name, &c.name]).await;
    crate::mcp_client::connection_changed(&st, Some(&c)).await;
    crate::local_network::prompt_soon(&st);
    Ok(Json(c))
}

pub(crate) async fn delete_connection(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let c = load_connection(&st, &id).await?;
    // Its integration forgets what it keeps for it (Google's sign-in), turned on or not.
    for int in st.integrations.built() {
        if int.connection_kinds().iter().any(|k| k.id == c.kind) {
            int.connection_deleted(&st, &c).await;
        }
    }
    let secrets = st.secrets.clone();
    let account = secret_account(&id);
    crate::routes::blocking(move || secrets.delete(&account)).await?.map_err(ApiError::keychain)?;
    if c.kind == crate::mcp_client::MCP {
        crate::mcp_oauth::forget(&st, &id).await?;
    }
    st.store.delete_connection(&id).await?;
    crate::connection_health::forget(&st, &[&c.name]).await;
    crate::mcp_client::connection_changed(&st, None).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectionSecret {
    pub secret: String,
}

/// `PUT /api/connections/{id}/secret`: kept in the OS keychain, never returned.
pub async fn put_secret(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    payload: Result<Json<ConnectionSecret>, JsonRejection>,
) -> Result<Json<Connection>, ApiError> {
    let s = body(payload)?;
    if s.secret.is_empty() {
        return Err(ApiError::invalid("the secret is empty"));
    }
    let mut c = load_connection(&st, &id).await?;
    let secrets = st.secrets.clone();
    let account = secret_account(&id);
    crate::routes::blocking(move || secrets.set(&account, &s.secret)).await?.map_err(ApiError::keychain)?;
    c.has_secret = true;
    c.updated_at = now_ms();
    st.store.update_connection(&c).await?;
    (c.last_error, c.last_error_at) = (None, None);
    crate::connection_health::forget(&st, &[&c.name]).await;
    crate::mcp_client::connection_changed(&st, Some(&c)).await;
    Ok(Json(c))
}

pub(crate) async fn delete_secret(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Connection>, ApiError> {
    let mut c = load_connection(&st, &id).await?;
    let secrets = st.secrets.clone();
    let account = secret_account(&id);
    crate::routes::blocking(move || secrets.delete(&account)).await?.map_err(ApiError::keychain)?;
    c.has_secret = false;
    c.updated_at = now_ms();
    st.store.update_connection(&c).await?;
    (c.last_error, c.last_error_at) = (None, None);
    crate::connection_health::forget(&st, &[&c.name]).await;
    crate::mcp_client::connection_changed(&st, Some(&c)).await;
    Ok(Json(c))
}

/// `GET /api/connections/{id}/tools`: an `mcp` connection's tools as last listed (null before the first listing).
pub(crate) async fn connection_tools(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Option<crate::mcp_client::McpTools>>, ApiError> {
    let c = mcp_connection(&st, &id).await?;
    Ok(Json(st.mcp.cached(&c.name)))
}

/// `POST /api/connections/{id}/tools`: lists an `mcp` connection's tools now (starting its server if need be).
pub(crate) async fn refresh_connection_tools(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<crate::mcp_client::McpTools>, ApiError> {
    let c = mcp_connection(&st, &id).await?;
    Ok(Json(st.mcp.refresh(&st, &c.name).await))
}

async fn mcp_connection(st: &AppState, id: &str) -> Result<Connection, ApiError> {
    let c = load_connection(st, id).await?;
    if c.kind != crate::mcp_client::MCP {
        return Err(ApiError::conflict(
            codes::NOT_MCP,
            format!("{} is a {} connection, not an MCP server", c.name, c.kind),
        ));
    }
    Ok(c)
}

/// The connection of `kind` that `name` means: that one, or the only one of its kind there is (the PM's tools).
pub async fn connection_of_kind(st: &AppState, kind: &str, name: Option<&str>) -> Result<Connection, String> {
    let label = st.registry().connection_label(kind);
    let all: Vec<Connection> = st
        .store
        .list_connections()
        .await
        .map_err(crate::workflow::err)?
        .into_iter()
        .filter(|c| c.kind == kind)
        .collect();
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => {
            let c = all.into_iter().find(|c| c.name.eq_ignore_ascii_case(n));
            c.ok_or_else(|| format!("no {label} connection is called {n}"))
        }
        None => match <[Connection; 1]>::try_from(all) {
            Ok([one]) => Ok(one),
            Err(all) if all.is_empty() => {
                Err(format!("there is no {label} connection: the user adds one in Settings → Plugins"))
            }
            Err(all) => Err(format!(
                "there are several {label} connections; name one (`connection`): {}",
                all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
            )),
        },
    }
}

/// A connection and its secret by name, for node kinds that call external services (7e).
pub async fn connection_with_secret(st: &AppState, name: &str) -> Result<(Connection, Option<String>), String> {
    let c = st
        .store
        .connection_by_name(name)
        .await
        .map_err(crate::workflow::err)?
        .ok_or_else(|| format!("no connection is called {name}"))?;
    let secrets = st.secrets.clone();
    let account = secret_account(&c.id);
    let what = format!("the secret of the connection {}", c.name);
    let secret = tokio::task::spawn_blocking(move || secrets.get(&account).map_err(|e| e.naming(&account, &what)))
        .await
        .map_err(crate::workflow::err)?
        .map_err(crate::workflow::err)?;
    Ok((c, secret))
}

pub(crate) fn router() -> axum::Router<AppState> {
    use axum::routing::{get, post, put};
    axum::Router::new()
        .route("/connections", get(list_connections).post(create_connection))
        .route("/connections/kinds", get(crate::integrations::connection_kinds))
        .route("/connections/{id}", get(get_connection).patch(patch_connection).delete(delete_connection))
        .route("/connections/{id}/secret", put(put_secret).delete(delete_secret))
        .route("/connections/{id}/status", get(crate::integrations::connection_status))
        .route("/connections/{id}/tools", get(connection_tools).post(refresh_connection_tools))
        .route("/integrations", get(crate::integrations::list).put(crate::integrations::put))
        .route("/integrations/project-settings", get(crate::integrations::project_settings))
        .route("/integrations/{id}/check", post(crate::integrations::check))
        .route("/projects/{id}/import/{integration}", post(crate::integrations::import_by_key))
}
