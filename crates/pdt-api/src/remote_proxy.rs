//! The owner check in front of a web run's tailnet port. `tailscale serve` maps the run's HTTPS port to pdtd's own
//! port, never to the run itself, and [`with_run_routes`] picks the run by the request's Host
//! (`<machine>.<tailnet>.ts.net:<run port>`): it refuses requests that pdtd's identity guard would refuse and passes
//! the rest to the run unchanged (headers included, upgrades such as WebSockets too), so the run sees what it saw
//! from `tailscale serve`. A mapping whose run has gone (or that a previous pdtd left) reaches pdtd, whose Host
//! allowlist refuses it, or nothing: never a port some other process may now listen on (PDT-889).
//!
//! Dropping a [`RunRoute`] ends its WebSocket tunnels and event streams; they also end when their caller loses access
//! (the owner changes, or remote access is turned off), as pdtd's own do.

use crate::error::{ApiError, codes};
use crate::identity_guard::Revoke;
use crate::routes::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hyper::StatusCode;
use hyper::body::Body as _;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use pdt_core::identity::check;
use std::sync::LazyLock;
use tokio::sync::watch;

/// One mapped web run: the Host its tailnet requests carry. Dropping it ends what was opened through it.
#[derive(Debug)]
pub(crate) struct RunRoute {
    /// `<machine>.<tailnet>.ts.net:<run port>`, lower-case.
    host: String,
    /// Every tunnel and stream of this route ends when the sender is dropped.
    closed: watch::Sender<()>,
}

impl RunRoute {
    pub(crate) fn new(host: &str) -> Self {
        Self { host: host.to_ascii_lowercase(), closed: watch::channel(()).0 }
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    /// A watch on the route's end, for a request whose Host is the route's.
    pub(crate) fn open(&self, host: &str) -> Option<watch::Receiver<()>> {
        self.host.eq_ignore_ascii_case(host).then(|| self.closed.subscribe())
    }
}

/// Sends requests for a mapped web run's tailnet Host to the run (through the owner check); the rest go to `app`.
/// Outside the Host guard, since a run's Host and Origin are its own, not pdtd's.
pub fn with_run_routes(app: axum::Router, st: AppState) -> axum::Router {
    app.layer(axum::middleware::from_fn_with_state(st, dispatch))
}

async fn dispatch(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let route = req.headers().get(hyper::header::HOST).and_then(|h| h.to_str().ok()).and_then(|host| {
        let port: u16 = host.rsplit_once(':')?.1.parse().ok()?;
        Some((port, crate::remote::run_route(&st, port, host)?))
    });
    match route {
        Some((port, closed)) => forward(st, port, closed, req).await,
        None => next.run(req).await,
    }
}

static CLIENT: LazyLock<Client<HttpConnector, Body>> =
    LazyLock::new(|| Client::builder(TokioExecutor::new()).build_http());

/// One request: refused unless pdtd's identity guard would let it in, otherwise sent to the run as it came.
async fn forward(st: AppState, target: u16, closed: watch::Receiver<()>, mut req: Request) -> Response {
    // Subscribed before the check, so a change of owner from here on is not missed (PDT-826).
    let changed = st.access_changed.subscribe();
    let caller = crate::identity_guard::caller(req.headers());
    if let Err(denied) = check(&caller, st.owner().as_deref()) {
        tracing::warn!(reason = %denied, port = target, "refused a remote request to a run");
        return ApiError::forbidden(codes::FORBIDDEN_IDENTITY, denied.to_string()).into_response();
    }
    let revoke = Revoke::watch(st, caller, changed);
    let path = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let uri = match format!("http://127.0.0.1:{target}{path}").parse() {
        Ok(u) => u,
        Err(_) => return plain(StatusCode::BAD_REQUEST, "the request's path could not be read"),
    };
    let upgrade = req.headers().contains_key(hyper::header::UPGRADE).then(|| hyper::upgrade::on(&mut req));
    let (mut parts, body) = req.into_parts();
    parts.uri = uri;
    let mut resp = match CLIENT.request(Request::from_parts(parts, body)).await {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!(port = target, error = %e, "the run proxy could not reach its run");
            return plain(StatusCode::BAD_GATEWAY, "the run is not answering");
        }
    };
    if resp.status() == StatusCode::SWITCHING_PROTOCOLS
        && let Some(from_caller) = upgrade
    {
        let to_run = hyper::upgrade::on(&mut resp);
        tokio::spawn(revoke.clone().guard(tunnel(from_caller, to_run, closed.clone())));
    }
    // A body of no known length (an event stream, a log) ends when the caller loses access or the route goes, as
    // pdtd's own event streams do (`identity_guard::guard`); one of known length is left alone.
    if resp.body().size_hint().exact().is_some() {
        return resp.map(Body::new);
    }
    resp.map(|body| {
        use futures_util::StreamExt;
        Body::from_stream(Body::new(body).into_data_stream().take_until(Box::pin(ended(revoke, closed))))
    })
}

/// Resolves when the caller loses access or the route goes.
async fn ended(revoke: Revoke, mut closed: watch::Receiver<()>) {
    tokio::select! {
        () = revoke.revoked() => {}
        _ = closed.changed() => {}
    }
}

/// Copies bytes both ways between an upgraded caller connection and the run's, until either side ends or the route
/// goes (or, through [`Revoke::guard`], the caller loses access).
async fn tunnel(
    from_caller: hyper::upgrade::OnUpgrade,
    to_run: hyper::upgrade::OnUpgrade,
    mut closed: watch::Receiver<()>,
) {
    let (a, b) = match tokio::try_join!(from_caller, to_run) {
        Ok(both) => both,
        Err(e) => {
            tracing::debug!(error = %e, "the run proxy could not upgrade a connection");
            return;
        }
    };
    let (mut a, mut b) = (TokioIo::new(a), TokioIo::new(b));
    tokio::select! {
        _ = closed.changed() => {}
        _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}
    }
}

fn plain(status: StatusCode, message: &'static str) -> Response {
    (status, message).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ws::{Message, WebSocketUpgrade};
    use axum::http::HeaderMap;
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite;

    const OWNER: (&str, &str) = ("Tailscale-User-Login", "me@example.com");
    const FWD: (&str, &str) = ("X-Forwarded-For", "100.64.0.2");
    const DNS: &str = "box.t.ts.net";

    /// A run's server: `/` answers with the Host and login it saw, `/ws` echoes WebSocket text, `/events` is an
    /// event stream that never ends.
    async fn run_server() -> u16 {
        let app = axum::Router::new()
            .route(
                "/",
                axum::routing::get(|h: HeaderMap| async move {
                    let get = |k: &str| h.get(k).map_or("-".to_string(), |v| v.to_str().unwrap().to_string());
                    format!("{} {}", get("host"), get("tailscale-user-login"))
                }),
            )
            .route(
                "/ws",
                axum::routing::get(|ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(|mut s| async move {
                        while let Some(Ok(Message::Text(t))) = s.recv().await {
                            let _ = s.send(Message::Text(format!("echo {t}").into())).await;
                        }
                    })
                }),
            )
            .route(
                "/events",
                axum::routing::get(|| async {
                    use axum::response::sse::{Event, Sse};
                    Sse::new(futures_util::stream::unfold((), |()| async {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        Some((Ok::<_, std::convert::Infallible>(Event::default().data("tick")), ()))
                    }))
                }),
            );
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        port
    }

    async fn state(owner: Option<&str>) -> (AppState, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let store = pdt_store::Store::open(&tmp.path().join("pdt.db")).await.unwrap();
        let st = AppState::with_platform(store, tmp.path().join("data"), crate::isolated_platform(tmp.path()));
        *st.owner_cache.write().unwrap() = owner.map(str::to_string);
        (st, tmp)
    }

    /// pdtd's listener: the run routes in front of an app that answers "pdtd". Its port.
    async fn pdtd(st: &AppState) -> u16 {
        let app = with_run_routes(axum::Router::new().fallback(|| async { "pdtd" }), st.clone());
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        port
    }

    fn host(run: u16) -> String {
        format!("{DNS}:{run}")
    }

    /// One HTTP/1.1 GET of `path` to pdtd with `Host: host`: (status, body).
    async fn get(pdtd: u16, host: &str, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", pdtd)).await.unwrap();
        s.write_all(request(host, path, headers).as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let status = out.split(' ').nth(1).unwrap().parse().unwrap();
        (status, out.split("\r\n\r\n").nth(1).unwrap_or_default().to_string())
    }

    fn request(host: &str, path: &str, headers: &[(&str, &str)]) -> String {
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req
    }

    #[tokio::test]
    async fn only_the_owner_and_this_machine_reach_the_run_and_it_sees_the_request_unchanged() {
        let (st, _tmp) = state(Some("me@example.com")).await;
        let (pdtd, run) = (pdtd(&st).await, run_server().await);
        crate::remote::route_run(&st, run, DNS);
        let h = host(run);
        assert_eq!(get(pdtd, &h, "/", &[]).await, (200, format!("{h} -")), "from this machine");
        assert_eq!(get(pdtd, &h, "/", &[OWNER, FWD]).await, (200, format!("{h} me@example.com")));
        let (s, body) = get(pdtd, &h, "/", &[("Tailscale-User-Login", "eve@example.com"), FWD]).await;
        assert_eq!(s, 403, "{body}");
        assert!(body.contains("not this host's owner"), "{body}");
        assert_eq!(get(pdtd, &h, "/", &[FWD]).await.0, 403, "a tagged device has no login");
        assert_eq!(get(pdtd, &h, "/", &[OWNER, FWD, ("Tailscale-Funnel-Request", "?1")]).await.0, 403, "Funnel");
        // Another name on the run's port, or the name on another port, is pdtd's.
        assert_eq!(get(pdtd, &format!("localhost:{run}"), "/", &[]).await, (200, "pdtd".into()));
        assert_eq!(get(pdtd, &host(run.wrapping_add(1)), "/", &[OWNER, FWD]).await, (200, "pdtd".into()));
    }

    #[tokio::test]
    async fn without_an_owner_every_remote_request_is_refused() {
        let (st, _tmp) = state(None).await;
        let (pdtd, run) = (pdtd(&st).await, run_server().await);
        crate::remote::route_run(&st, run, DNS);
        assert_eq!(get(pdtd, &host(run), "/", &[OWNER, FWD]).await.0, 403);
    }

    #[tokio::test]
    async fn a_run_that_is_not_answering_is_a_bad_gateway() {
        let (st, _tmp) = state(Some("me@example.com")).await;
        let pdtd = pdtd(&st).await;
        let gone = TcpListener::bind(("127.0.0.1", 0)).await.unwrap().local_addr().unwrap().port();
        crate::remote::route_run(&st, gone, DNS);
        assert_eq!(get(pdtd, &host(gone), "/", &[OWNER, FWD]).await.0, 502);
    }

    type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    /// A WebSocket to the run's `/ws` through pdtd, from the tailnet as `login` or (without one) from this machine.
    async fn connect(pdtd: u16, run: u16, login: Option<&str>) -> Result<Ws, tungstenite::Error> {
        let mut req =
            tungstenite::client::IntoClientRequest::into_client_request(format!("ws://127.0.0.1:{pdtd}/ws")).unwrap();
        req.headers_mut().insert("host", host(run).parse().unwrap());
        if let Some(login) = login {
            req.headers_mut().insert("tailscale-user-login", login.parse().unwrap());
            req.headers_mut().insert("x-forwarded-for", FWD.1.parse().unwrap());
        }
        tokio_tungstenite::connect_async(req).await.map(|(ws, _)| ws)
    }

    async fn echoes(ws: &mut Ws) -> bool {
        if ws.send(tungstenite::Message::Text("hi".into())).await.is_err() {
            return false;
        }
        let reply = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
        matches!(reply, Ok(Some(Ok(m))) if m.to_text().is_ok_and(|t| t == "echo hi"))
    }

    async fn closes(ws: &mut Ws) -> bool {
        tokio::time::timeout(Duration::from_secs(5), async { while let Some(Ok(_)) = ws.next().await {} }).await.is_ok()
    }

    #[tokio::test]
    async fn websockets_pass_through_and_removing_the_route_closes_them() {
        let (st, _tmp) = state(Some("me@example.com")).await;
        let (pdtd, run) = (pdtd(&st).await, run_server().await);
        crate::remote::route_run(&st, run, DNS);
        assert!(connect(pdtd, run, Some("eve@example.com")).await.is_err(), "a non-owner gets no WebSocket");
        let mut ws = connect(pdtd, run, Some("me@example.com")).await.unwrap();
        assert!(echoes(&mut ws).await);

        crate::remote::unroute_run(&st, run);
        assert!(closes(&mut ws).await, "the tunnel closed with the route");
        assert_eq!(get(pdtd, &host(run), "/", &[OWNER, FWD]).await, (200, "pdtd".into()), "now pdtd's");
    }

    /// Turns remote access on with `owner` as the owner and tells open connections, as the settings route does.
    async fn set_owner(st: &AppState, owner: &str) {
        let mut settings = st.store.get_host_settings().await.unwrap();
        settings.remote_access = true;
        settings.owner_login = Some(owner.to_string());
        st.store.put_host_settings(&settings).await.unwrap();
        st.refresh_owner().await;
        st.access_changed.send_modify(|g| *g += 1);
    }

    #[tokio::test]
    async fn a_websocket_closes_when_its_caller_is_no_longer_the_owner() {
        let (st, _tmp) = state(None).await;
        set_owner(&st, "me@example.com").await;
        let (pdtd, run) = (pdtd(&st).await, run_server().await);
        crate::remote::route_run(&st, run, DNS);
        let mut remote = connect(pdtd, run, Some(OWNER.1)).await.unwrap();
        let mut local = connect(pdtd, run, None).await.unwrap();

        set_owner(&st, "me@example.com").await;
        assert!(echoes(&mut remote).await, "the owner is unchanged: the tunnel stays open");

        set_owner(&st, "someone-else@example.com").await;
        assert!(closes(&mut remote).await, "the old owner's tunnel closed");
        assert!(echoes(&mut local).await, "this machine's tunnel stays open");
        assert!(connect(pdtd, run, Some(OWNER.1)).await.is_err(), "the old owner cannot open another");
    }

    /// An open event stream of the run's, read until its first event has come.
    async fn events(pdtd: u16, run: u16, headers: &[(&str, &str)]) -> tokio::net::TcpStream {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", pdtd)).await.unwrap();
        s.write_all(request(&host(run), "/events", headers).as_bytes()).await.unwrap();
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("data: tick") {
            let mut buf = [0u8; 1024];
            let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await.unwrap().unwrap();
            assert_ne!(n, 0, "the stream ended early: {}", String::from_utf8_lossy(&seen));
            seen.extend_from_slice(&buf[..n]);
        }
        assert!(String::from_utf8_lossy(&seen).starts_with("HTTP/1.1 200 "));
        s
    }

    /// Whether the stream reaches its end within a few seconds (its events keep coming until then).
    async fn ends(s: &mut tokio::net::TcpStream) -> bool {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut buf = [0u8; 1024];
            while s.read(&mut buf).await.is_ok_and(|n| n > 0) {}
        })
        .await
        .is_ok()
    }

    #[tokio::test]
    async fn an_event_stream_ends_when_its_caller_loses_access_or_the_route_goes() {
        let (st, _tmp) = state(None).await;
        set_owner(&st, "me@example.com").await;
        let (pdtd, run) = (pdtd(&st).await, run_server().await);
        crate::remote::route_run(&st, run, DNS);
        let mut remote = events(pdtd, run, &[OWNER, FWD]).await;
        let mut local = events(pdtd, run, &[]).await;

        set_owner(&st, "someone-else@example.com").await;
        assert!(ends(&mut remote).await, "the old owner's stream ended");
        let mut buf = [0u8; 256];
        let more = tokio::time::timeout(Duration::from_secs(2), local.read(&mut buf)).await;
        assert!(matches!(more, Ok(Ok(n)) if n > 0), "this machine's stream goes on");

        crate::remote::unroute_run(&st, run);
        assert!(ends(&mut local).await, "it ends with the route");
    }
}
