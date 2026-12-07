use crate::error::{ApiError, codes};
use crate::routes::AppState;
use axum::Json;
use axum::body::Body;
use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use pdt_core::identity::{Caller, IdentityHeaders, check, classify, decode_header_value};
use serde::Serialize;
use ts_rs::TS;

pub(crate) fn caller(headers: &HeaderMap) -> Caller {
    let login =
        headers.get("tailscale-user-login").map(|v| decode_header_value(&String::from_utf8_lossy(v.as_bytes())));
    classify(IdentityHeaders {
        login: login.as_deref(),
        forwarded: headers.contains_key("x-forwarded-for") || headers.contains_key("x-forwarded-host"),
        funnel: headers.contains_key("tailscale-funnel-request"),
    })
}

pub(crate) async fn guard(State(st): State<AppState>, req: Request, next: Next) -> Response {
    // Webhooks come from machines with no user identity; their secret authenticates them (hooks.rs). Never over Funnel.
    if req.uri().path().starts_with(crate::hooks::HOOKS_PREFIX)
        && !req.headers().contains_key("tailscale-funnel-request")
    {
        return next.run(req).await;
    }
    // Subscribed before the check, so a change of owner from here on is not missed.
    let changed = st.access_changed.subscribe();
    let caller = caller(req.headers());
    match check(&caller, st.owner().as_deref()) {
        Ok(()) if matches!(caller, Caller::Tailnet { .. }) => {
            let revoke = Revoke::watch(st, caller, changed);
            let mut req = req;
            req.extensions_mut().insert(revoke.clone());
            let res = next.run(req).await;
            // A stream (SSE) ends when the caller loses access; WebSockets take `Revoke` themselves (`Revoke::guard`).
            let streaming =
                res.headers().get(header::CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"));
            if !streaming {
                return res;
            }
            res.map(|body| {
                use futures_util::StreamExt;
                Body::from_stream(body.into_data_stream().take_until(Box::pin(revoke.revoked())))
            })
        }
        Ok(()) => next.run(req).await,
        Err(denied) => {
            tracing::warn!(reason = %denied, path = %req.uri().path(), "refused a remote request");
            ApiError::forbidden(codes::FORBIDDEN_IDENTITY, denied.to_string()).into_response()
        }
    }
}

/// Resolves when a caller the guard let in from the tailnet would no longer get in: the owner changed to someone
/// else, or remote access was turned off. A connection that outlives its request (a terminal's WebSocket, an event
/// stream) closes then, since the guard checks only when it opens (PDT-748). A local caller's never resolves.
#[derive(Clone, Default)]
pub(crate) struct Revoke(Option<Watched>);

#[derive(Clone)]
struct Watched {
    st: AppState,
    caller: Caller,
    changed: tokio::sync::watch::Receiver<u64>,
}

impl Revoke {
    /// Watches `caller`, already let in, for losing access. `changed` is subscribed before the check that let it in,
    /// so a change in between is not missed. A caller that is not from the tailnet is never revoked.
    pub(crate) fn watch(st: AppState, caller: Caller, changed: tokio::sync::watch::Receiver<u64>) -> Self {
        Self(matches!(caller, Caller::Tailnet { .. }).then(|| Watched { st, caller, changed }))
    }

    pub(crate) async fn revoked(self) {
        let Some(Watched { st, caller, mut changed }) = self.0 else { return std::future::pending().await };
        loop {
            if changed.changed().await.is_err() {
                return std::future::pending().await;
            }
            let remote_on = st.store.get_host_settings().await.is_ok_and(|s| s.remote_access);
            if !remote_on || check(&caller, st.owner().as_deref()).is_err() {
                tracing::info!("closed a remote connection: its caller no longer has access");
                return;
            }
        }
    }

    /// Runs a WebSocket's work until it ends or the caller loses access; then the socket is dropped, which closes
    /// it (the browser reconnects and is refused).
    pub(crate) async fn guard(self, work: impl Future<Output = ()>) {
        tokio::select! {
            () = work => {}
            () = self.revoked() => {}
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Revoke {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts.extensions.get::<Revoke>().cloned().unwrap_or_default())
    }
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct WhoAmI {
    /// "local" or "tailnet".
    pub caller: String,
    pub login: Option<String>,
}

pub(crate) async fn whoami(headers: HeaderMap) -> Json<WhoAmI> {
    Json(match caller(&headers) {
        Caller::Tailnet { login } => WhoAmI { caller: "tailnet".into(), login: Some(login) },
        _ => WhoAmI { caller: "local".into(), login: None },
    })
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::get;
    axum::Router::new().route("/host/whoami", get(whoami))
}
