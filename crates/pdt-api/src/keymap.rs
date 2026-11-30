//! The user's keyboard shortcuts (PDT-805): `GET`/`PUT`/`DELETE /api/keymap`, what Settings › Keyboard shortcuts
//! changed from PDT's defaults (pdt-core `keymap`), kept as a host value so it survives a restart and follows the user
//! to every browser. The web app holds the shortcuts and their defaults.

use crate::error::ApiError;
use crate::routes::AppState;
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use pdt_core::keymap::KeymapOverrides;

/// Where the changes are kept (a host value).
const KEY: &str = "keymap";

/// `GET /api/keymap`: the changes, none when nothing was changed (or what is stored doesn't read).
async fn get(State(st): State<AppState>) -> Result<Json<KeymapOverrides>, ApiError> {
    let stored = st.store.get_host_value(KEY).await?;
    Ok(Json(stored.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()))
}

/// `PUT /api/keymap`: replaces the changes.
async fn put(
    State(st): State<AppState>,
    payload: Result<Json<KeymapOverrides>, JsonRejection>,
) -> Result<Json<KeymapOverrides>, ApiError> {
    let Json(o) = payload?;
    o.validate().map_err(ApiError::invalid)?;
    if o == KeymapOverrides::default() {
        st.store.delete_host_value(KEY).await?;
    } else {
        let v = serde_json::to_value(&o).map_err(ApiError::internal)?;
        st.store.put_host_value(KEY, &v).await?;
    }
    Ok(Json(o))
}

/// `DELETE /api/keymap`: every shortcut back to its default.
async fn delete(State(st): State<AppState>) -> Result<axum::http::StatusCode, ApiError> {
    st.store.delete_host_value(KEY).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<AppState> {
    axum::Router::new().route("/keymap", axum::routing::get(get).put(put).delete(delete))
}
