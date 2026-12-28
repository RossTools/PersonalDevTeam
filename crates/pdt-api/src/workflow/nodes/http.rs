//! `http.request`: one HTTP request, optionally through a connection (its base URL, and its
//! secret sent the way its config says). A status outside `expect` is an error.

use crate::workflow::catalog::{BoxFut, Category, KindSpec, NodeKind, Outcome, StepCx, parse, spec};
use pdt_core::workflow::api::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use ts_rs::TS;

/// The largest response body a step keeps.
pub const BODY_CAP: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct HttpConfig {
    /// A connection: `url` may then be relative to its URL, and its secret is sent (`config.auth`: `bearer`
    /// (default), `basic` with `config.username`, `header` with `config.header`, `query` with `config.param`).
    #[serde(default)]
    #[schemars(extend("x-connection-kind" = "any"))]
    pub connection: Option<String>,
    #[serde(default = "get")]
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    #[ts(type = "Record<string, unknown>")]
    pub query: BTreeMap<String, Value>,
    /// JSON (sent as `application/json`) or a string (sent as it is).
    #[serde(default)]
    #[ts(type = "unknown")]
    #[schemars(extend("x-format" = "code", "x-language" = "json"))]
    pub body: Value,
    /// The statuses that count as success: `"2xx"` (default), `"any"`, or a list (`[200, 404]`).
    #[serde(default = "two_xx")]
    #[ts(type = "string | number[]")]
    pub expect: Value,
}

fn get() -> String {
    "GET".into()
}

fn two_xx() -> Value {
    json!("2xx")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HttpOutput {
    pub status: u16,
    pub ok: bool,
    #[ts(type = "Record<string, string>")]
    pub headers: BTreeMap<String, String>,
    /// Parsed JSON when the response is JSON, else the text.
    #[ts(type = "unknown")]
    pub body: Value,
}

/// Whether `status` is one `expect` allows.
pub fn expected(expect: &Value, status: u16) -> Result<bool, String> {
    match expect {
        Value::String(s) if s == "any" => Ok(true),
        Value::String(s) if s.len() == 3 && s.ends_with("xx") => {
            let class = s[..1].parse::<u16>().map_err(|_| format!("expect {s:?} is not like \"2xx\""))?;
            Ok(status / 100 == class)
        }
        Value::Array(list) => Ok(list.iter().any(|v| v.as_u64() == Some(u64::from(status)))),
        Value::Number(n) => Ok(n.as_u64() == Some(u64::from(status))),
        other => Err(format!("expect {other} is not \"2xx\", \"any\" or a list of statuses")),
    }
}

/// `url` against a connection's base URL; absolute ones stay as they are.
pub fn full_url(base: Option<&str>, url: &str) -> String {
    let absolute = url.starts_with("http://") || url.starts_with("https://");
    match base.filter(|b| !b.is_empty()) {
        Some(b) if !absolute => format!("{}/{}", b.trim_end_matches('/'), url.trim_start_matches('/')),
        _ => url.to_string(),
    }
}

/// Whether `url` is at or below `base` (so a connection's secret never goes to another host).
pub fn under(base: &str, url: &str) -> bool {
    let base = base.trim_end_matches('/');
    !base.is_empty()
        && url.strip_prefix(base).is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
}

/// The longest connecting to a service may take, for every call through [`client`].
pub const CONNECT_TIMEOUT: std::time::Duration = pdt_core::outbound::CONNECT_TIMEOUT;

/// The HTTP client of workflows' nodes, the sensors and MCP servers. It bounds connecting only: MCP keeps streams open
/// for as long as a server lives, so each caller bounds its own requests (nodes by the step timeout, sensors by
/// `AppState::sensor_timeout`). Neither client sends a `Referer`: on a redirect it would carry the first URL, query
/// and all, to the next host (PDT-942). It follows a redirect into this machine or its private networks only from
/// that same host ([`follows_redirect`]).
pub fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(pdt_core::brand::user_agent("workflows"))
            .connect_timeout(CONNECT_TIMEOUT)
            .referer(false)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    return attempt.error("too many redirects");
                }
                if follows_redirect(attempt.previous(), attempt.url()) { attempt.follow() } else { attempt.stop() }
            }))
            .build()
            .expect("an HTTP client")
    })
}

/// [`client`] for requests that carry a key: it follows a redirect only to the same origin (or the same host moving to
/// https). reqwest drops `Authorization` and `Cookie` on a redirect to another host, but not custom headers such as
/// `X-Api-Key`, so an open redirect on the service would send them on (PDT-887). A redirect it doesn't follow is the
/// answer itself (a 3xx).
pub fn keyed_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(pdt_core::brand::user_agent("workflows"))
            .connect_timeout(CONNECT_TIMEOUT)
            .referer(false)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    return attempt.error("too many redirects");
                }
                match attempt.previous().first() {
                    Some(first) if !same_origin(first, attempt.url()) => attempt.stop(),
                    _ => attempt.follow(),
                }
            }))
            .build()
            .expect("an HTTP client")
    })
}

/// [`client`] that follows no redirect at all: a 3xx is the answer. For OAuth token and registration requests, whose
/// form carries a code verifier, a client secret or a refresh token that a 307/308 would post again to wherever it
/// points (PDT-989).
pub fn unredirected_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(pdt_core::brand::user_agent("workflows"))
            .connect_timeout(CONNECT_TIMEOUT)
            .referer(false)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("an HTTP client")
    })
}

/// Whether a redirect from `from` may go on to `next`: anywhere but this machine and its private networks
/// (`outbound::is_internal_host`), and there only from the host that redirects. pdtd counts a request from itself
/// with no browser headers as its trusted local caller, so an outside service that redirects to
/// `http://127.0.0.1:<port>/api/…` would otherwise have PDT read (or, with a 307/308, change) its own API, or another
/// local service, for it (PDT-990). Calling such an address directly still works.
pub fn follows_into(from: &reqwest::Url, next: &reqwest::Url) -> bool {
    !next.host_str().is_some_and(pdt_core::outbound::is_internal_host) || from.host_str() == next.host_str()
}

/// [`follows_into`] for a redirect chain: `previous` are the URLs requested so far, the last one the one that
/// redirects to `next`. Each hop is judged by the one before it, so a local service that redirects out can't have an
/// outside one send the request back into this machine.
fn follows_redirect(previous: &[reqwest::Url], next: &reqwest::Url) -> bool {
    previous.last().is_none_or(|from| follows_into(from, next))
}

/// Whether a redirect from `from` to `to` stays with the same service: the same origin, or the same host moving from
/// http to https on its default port.
pub fn same_origin(from: &reqwest::Url, to: &reqwest::Url) -> bool {
    from.origin() == to.origin()
        || (from.scheme() == "http"
            && to.scheme() == "https"
            && to.port().is_none()
            && from.host_str().is_some()
            && from.host_str() == to.host_str())
}

/// A request's error without its URL, with its causes. reqwest's own message ends with the URL, and a URL can be a
/// secret (a webhook URL's token, a key sent as a query parameter): every outbound call's error goes through
/// this before it reaches a step, a run, a notification or the log. A connection macOS's Local Network permission
/// blocked names the setting instead of "No route to host" (PDT-156).
pub fn send_error(e: reqwest::Error) -> String {
    let host = e.url().and_then(|u| u.host_str()).map(String::from);
    let e = e.without_url();
    if let Some(m) = pdt_core::local_network::explain_failure(cfg!(target_os = "macos"), host.as_deref(), os_error(&e))
    {
        return m;
    }
    let mut out = e.to_string();
    let mut cause = std::error::Error::source(&e);
    while let Some(c) = cause {
        out.push_str(": ");
        out.push_str(&c.to_string());
        cause = c.source();
    }
    out
}

/// The OS error code somewhere in an error's causes (hyper wraps a failed connect's `io::Error`).
fn os_error(e: &(dyn std::error::Error + 'static)) -> Option<i32> {
    let mut cause = Some(e);
    while let Some(c) = cause {
        if let Some(code) = c.downcast_ref::<std::io::Error>().and_then(std::io::Error::raw_os_error) {
            return Some(code);
        }
        cause = c.source();
    }
    None
}

/// Whether a node's written config takes anything from outside itself anywhere: a secret (`{{secret.*}}` or
/// `{"$secret": …}`) or any other `{{…}}` reference (an earlier step's output, the trigger's data), which can be a key
/// too (`{{steps.login.output.token}}`, PDT-1021). Its request then follows no redirect to another origin; only an
/// all-literal config does.
fn takes_data(config: &Value) -> bool {
    fn templated(v: &Value) -> bool {
        match v {
            Value::String(s) => s.contains("{{"),
            Value::Array(a) => a.iter().any(templated),
            Value::Object(m) => m.iter().any(|(k, v)| k.contains("{{") || templated(v)),
            _ => false,
        }
    }
    let named = pdt_core::secret::names_in(config);
    !named.templates.is_empty() || !named.refs.is_empty() || templated(config)
}

/// Adds a connection's secret to a request, the way its config says.
pub fn authorize(
    req: reqwest::RequestBuilder,
    conn: &Connection,
    secret: Option<&str>,
) -> Result<reqwest::RequestBuilder, String> {
    let Some(secret) = secret else { return Ok(req) };
    let cfg = |k: &str| conn.config.get(k).and_then(|v| v.as_str()).map(String::from);
    Ok(match cfg("auth").as_deref().unwrap_or("bearer") {
        "bearer" => req.bearer_auth(secret),
        "basic" => req.basic_auth(cfg("username").unwrap_or_default(), Some(secret)),
        "header" => req.header(cfg("header").ok_or("the connection's auth is header but it names no header")?, secret),
        "query" => req.query(&[(cfg("param").ok_or("the connection's auth is query but it names no param")?, secret)]),
        "none" => req,
        other => return Err(format!("the connection's auth {other:?} is not bearer, basic, header, query or none")),
    })
}

/// Reads a response body, up to `cap` bytes.
pub async fn read_body(mut resp: reqwest::Response, cap: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(send_error)? {
        let room = cap.saturating_sub(out.len());
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if chunk.len() > room {
            break;
        }
    }
    Ok(out)
}

/// A connection of `kind` and its secret, for kinds made for one service (an integration's).
pub async fn service(st: &crate::routes::AppState, name: &str, kind: &str) -> Result<(Connection, String), String> {
    if name.trim().is_empty() {
        return Err(format!("connection is empty: name a {kind} connection"));
    }
    let (conn, secret) = crate::connections::connection_with_secret(st, name.trim()).await?;
    if conn.kind != kind {
        return Err(format!("{} is a {} connection, not {kind}", conn.name, conn.kind));
    }
    if conn.url.trim().is_empty() {
        return Err(format!("{} has no address", conn.name));
    }
    let secret = secret.filter(|s| !s.is_empty()).ok_or_else(|| format!("{} has no secret", conn.name))?;
    Ok((conn, secret))
}

/// One JSON call to a service: `path` under its `base` URL, with `headers` (its key); a status other than 2xx is an
/// error naming `who`, the status and the start of the answer. An empty answer is null.
pub async fn call_json(
    who: &str,
    method: reqwest::Method,
    base: &str,
    path: &str,
    headers: &[(&str, &str)],
    query: &[(&str, String)],
    body: Option<&Value>,
) -> Result<Value, String> {
    call_json_capped(who, method, base, path, headers, query, body, BODY_CAP).await
}

/// [`call_json`] reading at most `cap` bytes of the answer (a GraphQL schema's introspection is bigger than most).
#[allow(clippy::too_many_arguments)]
pub async fn call_json_capped(
    who: &str,
    method: reqwest::Method,
    base: &str,
    path: &str,
    headers: &[(&str, &str)],
    query: &[(&str, String)],
    body: Option<&Value>,
    cap: usize,
) -> Result<Value, String> {
    let opts = CallOpts { cap, ..CallOpts::new(who) };
    Ok(call_json_with(&opts, method, base, path, headers, query, body).await?.unwrap_or(Value::Null))
}

/// How a service's key goes with a call, besides plain headers.
#[derive(Clone, Copy, Default)]
pub enum CallAuth<'a> {
    #[default]
    None,
    Bearer(&'a str),
    Basic {
        user: &'a str,
        password: &'a str,
    },
}

/// How [`call_json_with`] calls a service.
pub struct CallOpts<'a> {
    /// The service, as errors name it ("Jira").
    pub who: &'a str,
    /// The longest the call may take; [`client`] bounds only connecting.
    pub timeout: Option<std::time::Duration>,
    /// The most bytes of the answer read.
    pub cap: usize,
    pub auth: CallAuth<'a>,
    /// The service's own message in an error's JSON answer; without one the error quotes the answer's start.
    pub error_msg: Option<fn(&Value) -> Option<String>>,
    /// Added to the error of a 401 (which of the connection's fields to check).
    pub unauthorized_hint: Option<&'a str>,
    /// A 404 is `Ok(None)` rather than an error.
    pub not_found_ok: bool,
}

impl<'a> CallOpts<'a> {
    pub fn new(who: &'a str) -> Self {
        CallOpts {
            who,
            timeout: None,
            cap: BODY_CAP,
            auth: CallAuth::None,
            error_msg: None,
            unauthorized_hint: None,
            not_found_ok: false,
        }
    }
}

/// [`call_json`] the way `opts` says: `Ok(None)` only for a 404 with `not_found_ok`.
pub async fn call_json_with(
    opts: &CallOpts<'_>,
    method: reqwest::Method,
    base: &str,
    path: &str,
    headers: &[(&str, &str)],
    query: &[(&str, String)],
    body: Option<&Value>,
) -> Result<Option<Value>, String> {
    let who = opts.who;
    let url = full_url(Some(base), path);
    let keyed = !matches!(opts.auth, CallAuth::None) || !headers.is_empty();
    let http = if keyed { keyed_client() } else { client() };
    let mut req = http.request(method.clone(), &url).header("accept", "application/json");
    req = match opts.auth {
        CallAuth::None => req,
        CallAuth::Bearer(token) => req.bearer_auth(token),
        CallAuth::Basic { user, password } => req.basic_auth(user, Some(password)),
    };
    if let Some(t) = opts.timeout {
        req = req.timeout(t);
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    if !query.is_empty() {
        req = req.query(query);
    }
    if let Some(b) = body {
        req = req.json(b);
    }
    let resp = req.send().await.map_err(|e| format!("{who}: {method} {path}: {}", send_error(e)))?;
    let status = resp.status().as_u16();
    let bytes = read_body(resp, opts.cap).await?;
    if status == 404 && opts.not_found_ok {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&bytes);
    if !(200..300).contains(&status) {
        let own = opts.error_msg.and_then(|f| f(&serde_json::from_str(&text).unwrap_or(Value::Null)));
        let mut msg = own.unwrap_or_else(|| text.chars().take(300).collect());
        if let Some(hint) = opts.unauthorized_hint.filter(|_| status == 401) {
            msg.push_str(hint);
        }
        return Err(format!("{who} answered {status} to {method} {path}: {msg}"));
    }
    if text.trim().is_empty() {
        return Ok(Some(Value::Null));
    }
    serde_json::from_str(&text).map(Some).map_err(|e| format!("{who}: {method} {path} did not answer JSON: {e}"))
}

pub struct Http;

impl NodeKind for Http {
    fn spec(&self) -> KindSpec {
        spec::<HttpConfig, HttpOutput>(
            "http.request",
            1,
            Category::Action,
            "HTTP request",
            "Sends an HTTP request, through a connection (its URL and secret) or to a full URL. A status outside \
             `expect` fails the step; the response is `{{steps.<id>.body}}`.",
            &[("out", "Then")],
            false,
        )
    }

    /// A request that may change something (any method but GET, HEAD and OPTIONS, or one given by a reference).
    fn outward(&self, config: &Value) -> bool {
        let method = config.get("method").and_then(Value::as_str).unwrap_or("GET");
        !["GET", "HEAD", "OPTIONS"].contains(&method.trim().to_uppercase().as_str())
    }

    /// GET, HEAD, PUT, DELETE and OPTIONS can be sent again; other methods (POST, PATCH) cut short aren't sent again on
    /// their own (PDT-131).
    fn rerun_safe(&self, input: &Value) -> bool {
        let method = input.get("method").and_then(Value::as_str).unwrap_or("GET");
        ["GET", "HEAD", "PUT", "DELETE", "OPTIONS"].contains(&method.to_uppercase().as_str())
    }

    /// What the service answered: its body and headers are whatever it sends (PDT-812).
    fn outside_output(&self) -> &'static [&'static str] {
        &["body", "headers"]
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: HttpConfig = parse(config)?;
        if c.url.trim().is_empty() && c.connection.is_none() {
            return Err("url is empty".into());
        }
        if !c.method.contains("{{") {
            reqwest::Method::from_bytes(c.method.to_uppercase().as_bytes())
                .map_err(|_| format!("{:?} is not an HTTP method", c.method))?;
        }
        expected(&c.expect, 200).map(|_| ())
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: HttpConfig = parse(&input)?;
            let conn = match &c.connection {
                Some(name) if !name.trim().is_empty() => {
                    Some(crate::connections::connection_with_secret(cx.st, name).await?)
                }
                _ => None,
            };
            let base = conn.as_ref().map(|(c, _)| c.url.as_str());
            let url = full_url(base, &c.url);
            let method = c.method.to_uppercase();
            if cx.dry_run {
                return Ok(Outcome::would("out", format!("{method} {url}")));
            }
            let method =
                reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| format!("{method} is not a method"))?;
            // The secret only goes to the connection's own address, and a request that may carry a key (the
            // connection's, a header, or a reference anywhere in its written config: the URL, query or body, PDT-942,
            // PDT-1021) follows no redirect to another one.
            let secret = conn.as_ref().filter(|(conn, s)| s.is_some() && under(&conn.url, &url));
            let keyed = secret.is_some() || !c.headers.is_empty() || takes_data(&cx.node.config);
            let mut req = if keyed { keyed_client() } else { client() }.request(method.clone(), &url);
            if let Some((conn, secret)) = secret {
                req = authorize(req, conn, secret.as_deref())?;
            }
            for (k, v) in &c.headers {
                req = req.header(k, v);
            }
            let query: Vec<(String, String)> = c
                .query
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))
                .collect();
            if !query.is_empty() {
                req = req.query(&query);
            }
            req = match &c.body {
                Value::Null => req,
                Value::String(s) => req.body(s.clone()),
                v => req.json(v),
            };
            let resp = req.send().await.map_err(|e| format!("{method} {url}: {}", send_error(e)))?;
            let status = resp.status().as_u16();
            let resp_url = resp.url().clone();
            let headers: BTreeMap<String, String> = resp
                .headers()
                .iter()
                .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
                .collect();
            let is_json = headers.get("content-type").is_some_and(|t| t.contains("json"));
            let bytes = read_body(resp, BODY_CAP).await?;
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let body =
                if is_json { serde_json::from_str(&text).unwrap_or(Value::String(text.clone())) } else { json!(text) };
            if !expected(&c.expect, status)? {
                let start: String = text.chars().take(300).collect();
                if keyed && (300..400).contains(&status) && headers.contains_key("location") {
                    return Err(format!(
                        "{method} {url} answered {status}: it redirects to another address, and a request with a \
                         secret, headers or a reference ({{…}}) follows redirects only on the same one"
                    ));
                }
                let into_local = (300..400).contains(&status)
                    && headers
                        .get("location")
                        .and_then(|to| resp_url.join(to).ok())
                        .is_some_and(|to| !follows_into(&resp_url, &to));
                if into_local {
                    return Err(format!(
                        "{method} {url} answered {status}: it redirects to an address on this machine or its \
                         private network, which a request is followed to only from that same host"
                    ));
                }
                return Err(format!("{method} {url} answered {status}: {start}"));
            }
            Ok(Outcome::next("out", HttpOutput { status, ok: (200..300).contains(&status), headers, body }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_error_is_found_among_the_causes() {
        #[derive(Debug)]
        struct Wrap(std::io::Error);
        impl std::fmt::Display for Wrap {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("tcp connect error")
            }
        }
        impl std::error::Error for Wrap {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        assert_eq!(os_error(&Wrap(std::io::Error::from_raw_os_error(65))), Some(65));
        assert_eq!(os_error(&Wrap(std::io::Error::other("no code"))), None);
    }

    #[test]
    fn expect_takes_a_class_any_or_a_list() {
        assert!(expected(&json!("2xx"), 204).unwrap());
        assert!(!expected(&json!("2xx"), 404).unwrap());
        assert!(expected(&json!("4xx"), 404).unwrap());
        assert!(expected(&json!("any"), 500).unwrap());
        assert!(expected(&json!([200, 404]), 404).unwrap());
        assert!(!expected(&json!([200]), 201).unwrap());
        assert!(expected(&json!("ok"), 200).is_err());
    }

    #[test]
    fn relative_urls_join_the_connection() {
        assert_eq!(full_url(Some("http://h:7878/api/"), "/v3/movie"), "http://h:7878/api/v3/movie");
        assert_eq!(full_url(Some("http://h"), "https://other/x"), "https://other/x");
        assert_eq!(full_url(None, "https://x/y"), "https://x/y");
        assert!(under("http://h:1/api", "http://h:1/api/v3"));
        assert!(under("http://h/", "http://h?x=1"));
        assert!(!under("http://h", "http://h.evil.com/x"));
        assert!(!under("", "http://h"));
    }

    #[test]
    fn a_reference_anywhere_in_the_config_makes_the_request_keyed() {
        assert!(takes_data(&json!({"url": "https://h/hook/{{secret.HOOK}}"})));
        assert!(takes_data(&json!({"url": "https://h", "query": {"key": {"$secret": "API"}}})));
        assert!(takes_data(&json!({"url": "https://h", "body": {"token": "{{secret.T}}"}})));
        assert!(takes_data(&json!({"url": "https://h/{{trigger.path}}", "body": {"a": 1}})));
        assert!(takes_data(&json!({"url": "https://h", "query": {"key": "{{steps.login.output.token}}"}})));
        assert!(takes_data(&json!({"url": "https://h", "body": {"items": [{"t": "{{ trigger.data.key }}"}]}})));
        assert!(!takes_data(&json!({"url": "https://h/x?q=1", "method": "POST", "body": {"a": 1, "b": ["c"]}})));
    }

    #[test]
    fn a_keyed_redirect_stays_with_the_same_service() {
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        assert!(same_origin(&u("https://h/a"), &u("https://h/b?x")));
        assert!(same_origin(&u("http://h/a"), &u("https://h/a")), "moving to https");
        assert!(!same_origin(&u("https://h/a"), &u("http://h/a")), "not back to http");
        assert!(!same_origin(&u("https://h/a"), &u("https://evil/a")));
        assert!(!same_origin(&u("https://h/a"), &u("https://h.evil/a")));
        assert!(!same_origin(&u("http://h:1/a"), &u("http://h:2/a")));
        assert!(!same_origin(&u("http://h/a"), &u("https://h:8443/a")));
    }

    #[test]
    fn a_redirect_goes_into_this_machine_only_from_its_own_host() {
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        assert!(!follows_into(&u("https://status.example/x"), &u("http://127.0.0.1:7420/api/tickets")));
        assert!(!follows_into(&u("https://status.example/x"), &u("http://localhost:7420/api")));
        assert!(!follows_into(&u("https://status.example/x"), &u("http://[::1]:7420/api")));
        assert!(!follows_into(&u("https://status.example/x"), &u("http://169.254.169.254/latest")));
        assert!(!follows_into(&u("http://192.168.1.5/x"), &u("http://127.0.0.1:7420/api")));
        assert!(!follows_into(&u("http://localhost:9000/x"), &u("http://127.0.0.1:7420/api")));
        assert!(follows_into(&u("http://127.0.0.1:9000/x"), &u("http://127.0.0.1:7420/api")), "already there");
        assert!(follows_into(&u("http://192.168.1.5/x"), &u("http://192.168.1.5:8080/y")));
        assert!(follows_into(&u("https://status.example/x"), &u("https://cdn.example/y")));
        assert!(follows_into(&u("http://127.0.0.1:9000/x"), &u("https://example.com/y")));
    }

    #[test]
    fn each_hop_into_this_machine_is_judged_by_the_host_that_redirects() {
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        let api = u("http://127.0.0.1:7420/api/tickets");
        // A local service redirects out, and the outside one tries to send the request back in.
        assert!(!follows_redirect(&[u("http://127.0.0.1:9000/x"), u("https://evil.example/")], &api));
        assert!(follows_redirect(&[u("http://127.0.0.1:9000/x")], &u("https://evil.example/")));
        assert!(follows_redirect(&[u("http://127.0.0.1:9000/x"), u("http://127.0.0.1:9001/y")], &api));
        assert!(!follows_redirect(&[u("https://status.example/x"), u("https://cdn.example/y")], &api));
        assert!(follows_redirect(&[], &api));
    }
}
