//! Incoming webhooks: `POST /api/hooks/<name>`, where `<name>` is a `webhook` connection whose
//! secret authenticates the sender (a bearer token or GitHub's `X-Hub-Signature-256`). Records a `webhook.received`
//! event; workflows run on the engine's next tick. The identity guard lets these through (the senders are machines on
//! the tailnet with no user identity), never over Funnel; the secret is what lets them in.

use crate::error::{ApiError, codes};
use crate::extract::ApiBytes;
use crate::extract::ApiPath;
use crate::extract::ApiQuery;
use crate::routes::{AppState, now_ms};
use crate::workflow::nodes::webhook::WEBHOOK_CONNECTION;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use hmac::{Hmac, KeyInit, Mac};
use pdt_core::workflow::api::NewLogEvent;
use pdt_core::workflow::events::{WEBHOOK_RECEIVED, WebhookReceived};
use serde_json::{Value, json};
use sha2::Sha256;
use std::collections::BTreeMap;

/// The largest body a webhook takes.
pub const MAX_BODY: usize = 1024 * 1024;

/// The path prefix the identity guard lets through.
pub const HOOKS_PREFIX: &str = "/api/hooks/";

/// Equal, in time that depends on neither value: it compares their SHA-256 digests, so not even the secret's length
/// shows (PDT-421).
fn same(a: &[u8], b: &[u8]) -> bool {
    use sha2::Digest;
    let (a, b) = (Sha256::digest(a), Sha256::digest(b));
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// How many refused requests one caller makes in a window before its every request is refused until the window ends.
const MAX_FAILURES: u32 = 10;
const FAILURE_WINDOW_MS: i64 = 60_000;
/// How many refused requests one hook name takes in a window, from any callers, before its requests are paced: a
/// caller with many addresses steps around the per-caller limit, so this one holds across them (PDT-1030).
const MAX_NAME_FAILURES: u32 = 100;
/// A paced name's requests are checked one at a time, at most one per this.
const PACE_MS: i64 = 500;
/// A paced request whose turn is further off than this is refused unchecked, so waiting requests can't pile up.
const MAX_WAIT_MS: i64 = 10_000;
/// The most callers (and names) it remembers, so the maps can't grow without end.
const MAX_TRACKED: usize = 1024;

/// Who sent a webhook request, for the failure limit: the last `X-Forwarded-For` (the address `tailscale serve` saw),
/// or "" for a request from this machine. Keyed by caller rather than hook name, so a device hammering a name locks
/// out only itself, never the genuine sender (PDT-940). An IPv6 caller is its /64, the block one device usually has
/// (PDT-1030).
fn caller_key(headers: &HeaderMap) -> String {
    let last = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .rfind(|v| !v.is_empty())
        .unwrap_or_default();
    match last.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(ip)) if ip.to_ipv4_mapped().is_none() => {
            let net = std::net::Ipv6Addr::from(ip.to_bits() & !((1u128 << 64) - 1));
            format!("{net}/64")
        }
        Ok(ip) => ip.to_canonical().to_string(),
        Err(_) => last.to_string(),
    }
}

/// One key's refusals in its window, and (for a hook name) when its next paced request may be checked.
#[derive(Clone, Copy)]
struct Count {
    start: i64,
    n: u32,
    next: i64,
}

/// Refusals per key in a fixed window, remembering at most `MAX_TRACKED` keys.
#[derive(Default)]
struct Counts(std::collections::HashMap<String, Count>);

impl Counts {
    /// The key's count in the window `now` is in.
    fn get(&self, key: &str, now: i64) -> Option<Count> {
        self.0.get(key).copied().filter(|c| now - c.start < FAILURE_WINDOW_MS)
    }

    fn failed(&mut self, key: &str, now: i64) {
        let map = &mut self.0;
        if map.len() >= MAX_TRACKED && !map.contains_key(key) {
            map.retain(|_, c| now - c.start < FAILURE_WINDOW_MS);
            // Still full: forget the key with the fewest refusals (the oldest of them), never everyone's count, so
            // filling the map doesn't free a guesser (PDT-940).
            if map.len() >= MAX_TRACKED
                && let Some(least) = map.iter().min_by_key(|(_, c)| (c.n, c.start)).map(|(k, _)| k.clone())
            {
                map.remove(&least);
            }
        }
        let c = map.entry(key.to_string()).or_insert(Count { start: now, n: 0, next: now });
        if now - c.start >= FAILURE_WINDOW_MS {
            *c = Count { start: now, n: 0, next: c.next };
        }
        c.n += 1;
    }
}

/// What to do with a webhook request before its secret is checked.
#[derive(Debug, PartialEq)]
enum Gate {
    /// Check it after waiting this long (0 unless its hook name is paced).
    After(i64),
    /// Refuse it unchecked: its caller is over its limit, or its name's queue is too long.
    Refuse,
}

/// Refused webhook requests per caller, whatever hook name they asked for (so the limit says nothing about which names
/// exist, and guessing names counts too), and per hook name, across callers. A caller over its limit is refused for
/// the rest of the window; a name over its higher limit is only slowed, never locked, so a genuine sender still gets
/// through (PDT-940). Slows guessing a secret (PDT-421, PDT-1030).
#[derive(Default)]
pub(crate) struct HookFailures(std::sync::Mutex<(Counts, Counts)>);

impl HookFailures {
    /// Whether to check a request from `caller` for hook `name`, and when; takes the request's turn if `name` is paced.
    fn gate(&self, caller: &str, name: &str, now: i64) -> Gate {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (callers, names) = &mut *guard;
        if callers.get(caller, now).is_some_and(|c| c.n >= MAX_FAILURES) {
            return Gate::Refuse;
        }
        if names.get(name, now).is_none_or(|c| c.n < MAX_NAME_FAILURES) {
            return Gate::After(0);
        }
        let Some(c) = names.0.get_mut(name) else { return Gate::After(0) };
        let turn = c.next.max(now);
        if turn - now > MAX_WAIT_MS {
            return Gate::Refuse;
        }
        c.next = turn + PACE_MS;
        Gate::After(turn - now)
    }

    fn failed(&self, caller: &str, name: &str, now: i64) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (callers, names) = &mut *guard;
        callers.failed(caller, now);
        names.failed(name, now);
    }
}

/// Every refusal looks the same, whatever the reason (no such hook, no secret yet, the wrong secret), so a caller
/// can't learn which hooks exist. The log says which it was.
fn refused() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        codes::BAD_SIGNATURE,
        "send the hook's secret as Authorization: Bearer <secret> or an X-Hub-Signature-256",
    )
}

/// Whether the request carries `secret`: `Authorization: Bearer <secret>`, or `X-Hub-Signature-256: sha256=<hex HMAC
/// of the body>`.
pub fn authentic(headers: &HeaderMap, body: &[u8], secret: &str) -> bool {
    let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(str::trim);
    if let Some(token) = header("authorization").and_then(|a| a.strip_prefix("Bearer ")) {
        return same(token.trim().as_bytes(), secret.as_bytes());
    }
    if let Some(sig) = header("x-hub-signature-256").and_then(|s| s.strip_prefix("sha256="))
        && let Ok(sig) = hex::decode(sig)
        && let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
    {
        mac.update(body);
        return mac.verify_slice(&sig).is_ok();
    }
    false
}

/// Whether a header looks like a credential (`X-Api-Key`, `X-Gitlab-Token`, `X-Hub-Signature-256`, …): never stored.
fn credential(name: &str) -> bool {
    const WORDS: [&str; 8] = ["auth", "token", "secret", "signature", "password", "passwd", "credential", "cookie"];
    WORDS.iter().any(|w| name.contains(w)) || (name.ends_with("key") && !name.ends_with("idempotency-key"))
}

/// The headers a workflow sees: `content-type`, `user-agent` and the `x-*` ones, but no credential.
fn kept_headers(headers: &HeaderMap) -> BTreeMap<String, String> {
    headers
        .iter()
        .filter(|(n, _)| {
            let n = n.as_str();
            (n == "content-type" || n == "user-agent" || n.starts_with("x-")) && !credential(n)
        })
        .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect()
}

/// The sender's delivery id, for dedupe.
fn delivery(headers: &HeaderMap) -> Option<String> {
    ["x-github-delivery", "idempotency-key", "x-request-id"]
        .iter()
        .find_map(|n| headers.get(*n).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_string()))
        .filter(|v| !v.is_empty())
}

pub(crate) async fn receive(
    State(st): State<AppState>,
    ApiPath(name): ApiPath<String>,
    ApiQuery(query): ApiQuery<BTreeMap<String, String>>,
    method: Method,
    headers: HeaderMap,
    ApiBytes(body): ApiBytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let from = caller_key(&headers);
    match st.hook_failures.gate(&from, &name, now_ms()) {
        Gate::Refuse => {
            tracing::warn!(hook = %name, from = %from, "refused a webhook request: too many without the secret");
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                codes::TOO_MANY_FAILURES,
                "too many requests without the hook's secret: try again in a minute",
            ));
        }
        Gate::After(0) => {}
        Gate::After(ms) => tokio::time::sleep(std::time::Duration::from_millis(ms as u64)).await,
    }
    let hook = st.store.connection_by_name(&name).await?.filter(|c| c.kind == WEBHOOK_CONNECTION);
    let secret = match &hook {
        Some(hook) => crate::connections::connection_with_secret(&st, &hook.name)
            .await
            .map_err(ApiError::keychain)?
            .1
            .filter(|s| !s.is_empty()),
        None => None,
    };
    let why = match &secret {
        None if hook.is_none() => Some("there is no webhook connection by that name"),
        None => Some("the webhook has no secret yet: set one on its connection"),
        Some(secret) if !authentic(&headers, &body, secret) => Some("it doesn't carry the hook's secret"),
        Some(_) => None,
    };
    if let Some(why) = why {
        tracing::warn!(hook = %name, from = %from, "refused a webhook request: {why}");
        st.hook_failures.failed(&from, &name, now_ms());
        return Err(refused());
    }
    let body = serde_json::from_slice::<Value>(&body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
    let key = format!("webhook:{name}:{}", delivery(&headers).unwrap_or_else(|| uuid::Uuid::now_v7().to_string()));
    let payload = WebhookReceived {
        hook: name.clone(),
        method: method.to_string(),
        query,
        headers: kept_headers(&headers),
        body,
    };
    let e = NewLogEvent::new(WEBHOOK_RECEIVED, key, "webhook", payload);
    match st.store.emit_event(&e, now_ms()).await? {
        Some(ev) => {
            tracing::info!(hook = %name, event = %ev.id, "webhook received");
            Ok((StatusCode::ACCEPTED, Json(json!({"eventId": ev.id}))))
        }
        None => Ok((StatusCode::OK, Json(json!({"duplicate": true})))),
    }
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::post;
    axum::Router::new().route("/hooks/{name}", post(receive).layer(axum::extract::DefaultBodyLimit::max(MAX_BODY)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (n, v) in pairs {
            h.insert(*n, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn a_bearer_secret_or_a_github_signature() {
        assert!(authentic(&headers(&[("authorization", "Bearer s3cret")]), b"{}", "s3cret"));
        assert!(!authentic(&headers(&[("authorization", "Bearer nope")]), b"{}", "s3cret"));
        assert!(!authentic(&headers(&[]), b"{}", "s3cret"));
        // GitHub's documented example: secret "It's a Secret to Everybody", body "Hello, World!".
        let sig = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        let h = headers(&[("x-hub-signature-256", sig)]);
        assert!(authentic(&h, b"Hello, World!", "It's a Secret to Everybody"));
        assert!(!authentic(&h, b"Hello, World?", "It's a Secret to Everybody"));
        assert!(!authentic(&headers(&[("x-hub-signature-256", "sha256=zz")]), b"x", "s"));
    }

    #[test]
    fn a_caller_refused_too_often_is_refused_for_the_rest_of_the_window() {
        let f = HookFailures::default();
        for _ in 0..MAX_FAILURES {
            assert_eq!(f.gate("100.64.0.7", "h", 1_000), Gate::After(0));
            f.failed("100.64.0.7", "h", 1_000);
        }
        assert_eq!(f.gate("100.64.0.7", "h", 1_000), Gate::Refuse);
        assert_eq!(f.gate("100.64.0.7", "other", 1_000), Gate::Refuse, "whatever name it asks for");
        assert_eq!(f.gate("100.64.0.9", "h", 1_000), Gate::After(0), "per caller");
        assert_eq!(f.gate("100.64.0.7", "h", 1_000 + FAILURE_WINDOW_MS), Gate::After(0), "a new window");
        f.failed("100.64.0.7", "h", 1_000 + FAILURE_WINDOW_MS);
        assert_eq!(f.gate("100.64.0.7", "h", 1_000 + FAILURE_WINDOW_MS), Gate::After(0), "it starts counting again");
    }

    #[test]
    fn a_caller_rotating_addresses_is_slowed_down_but_the_hook_is_never_locked() {
        let f = HookFailures::default();
        let now = 1_000;
        // A new address every few guesses: never over the per-caller limit.
        for i in 0..MAX_NAME_FAILURES {
            let caller = format!("2001:db8:{i:x}::1");
            assert_eq!(f.gate(&caller, "h", now), Gate::After(0));
            f.failed(&caller, "h", now);
        }
        // Now each request to the name waits its turn, one every PACE_MS, from whatever address.
        assert_eq!(f.gate("2001:db8:ffff::1", "h", now), Gate::After(0));
        assert_eq!(f.gate("2001:db8:fffe::1", "h", now), Gate::After(PACE_MS));
        assert_eq!(f.gate("2001:db8:fffd::1", "h", now), Gate::After(2 * PACE_MS));
        assert_eq!(f.gate("100.64.0.7", "other", now), Gate::After(0), "other names aren't slowed");
        // A queue longer than MAX_WAIT_MS is refused unchecked, and frees up as time passes.
        let mut turns = 3;
        while f.gate("x", "h", now) != Gate::Refuse {
            turns += 1;
        }
        assert_eq!(turns as i64, MAX_WAIT_MS / PACE_MS + 1, "at most one check per PACE_MS");
        let later = now + MAX_WAIT_MS;
        assert!(matches!(f.gate("genuine", "h", later), Gate::After(ms) if ms <= MAX_WAIT_MS), "still gets in");
        let next = now + FAILURE_WINDOW_MS;
        assert_eq!(f.gate("genuine", "h", next), Gate::After(0), "a new window isn't paced");
    }

    #[test]
    fn filling_the_map_forgets_the_least_refused_and_keeps_a_guessers_count() {
        let f = HookFailures::default();
        f.failed("first", "h", 1_000);
        for _ in 0..MAX_FAILURES {
            f.failed("guesser", "h", 2_000);
        }
        for i in 0..MAX_TRACKED + 5 {
            f.failed(&format!("c{i}"), &format!("n{i}"), 3_000);
        }
        let guard = f.0.lock().unwrap();
        let (callers, names) = &*guard;
        assert!(callers.0.len() <= MAX_TRACKED && names.0.len() <= MAX_TRACKED);
        assert!(!callers.0.contains_key("first"), "the oldest of the fewest refusals goes");
        assert!(names.0.contains_key("h"), "the most refused name is kept");
        drop(guard);
        assert_eq!(f.gate("guesser", "h", 3_000), Gate::Refuse, "another caller's count is kept");
    }

    #[test]
    fn the_caller_is_the_last_forwarded_address_and_an_ipv6_callers_64() {
        assert_eq!(caller_key(&headers(&[])), "");
        assert_eq!(caller_key(&headers(&[("x-forwarded-for", "100.64.0.9")])), "100.64.0.9");
        assert_eq!(caller_key(&headers(&[("x-forwarded-for", "1.2.3.4, 100.64.0.9 ")])), "100.64.0.9");
        let v6 = |a: &str| caller_key(&headers(&[("x-forwarded-for", a)]));
        assert_eq!(v6("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_eq!(v6("2001:db8:1:2:aaaa::1"), v6("2001:db8:1:2:bbbb:cccc:dddd:eeee"), "one /64 is one caller");
        assert_ne!(v6("2001:db8:1:2::1"), v6("2001:db8:1:3::1"));
        assert_eq!(v6("::ffff:1.2.3.4"), "1.2.3.4", "a mapped IPv4 address is that address");
        assert_eq!(v6("not an address"), "not an address");
    }

    #[test]
    fn workflows_see_some_headers_and_never_a_credential() {
        let h = headers(&[
            ("content-type", "application/json"),
            ("x-github-event", "issues"),
            ("x-hub-signature-256", "sha256=00"),
            ("x-hub-signature", "sha1=00"),
            ("authorization", "Bearer s"),
            ("cookie", "c"),
            ("x-api-key", "k"),
            ("x-gitlab-token", "t"),
            ("x-auth-user", "u"),
            ("x-webhook-secret", "s"),
            ("x-idempotency-key", "i"),
        ]);
        let kept = kept_headers(&h);
        assert_eq!(
            kept.keys().map(String::as_str).collect::<Vec<_>>(),
            ["content-type", "x-github-event", "x-idempotency-key"]
        );
        assert_eq!(delivery(&headers(&[("x-github-delivery", "abc")])).as_deref(), Some("abc"));
        assert_eq!(delivery(&headers(&[])), None);
    }
}
