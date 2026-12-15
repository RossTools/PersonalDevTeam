//! Opens on a remote instance (PDT-893): a session's agent start that hangs holds up no other session's open, and two
//! opens of one session at once still start one agent.

use crate::common::call_with;
use crate::common::wait::wait_until;
use crate::remote_attempts::{Pair, paired};
use axum::http::StatusCode;
use base64::Engine;
use serde_json::{Value, json};
use std::time::Duration;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// Calls the remote instance's `path` as the owner would, signed with the link's key.
async fn signed(p: &Pair, path: &str, body: Value) -> (StatusCode, Value) {
    let (_, v) =
        crate::common::call(&p.owner.app, "GET", &format!("/api/projects/{}/remote-instances", p.project), None).await;
    let link = v["instances"][0]["linkId"].as_str().unwrap().to_string();
    let raw = p.owner.state.secrets.get(&format!("project-link:{link}")).unwrap().unwrap();
    let bytes: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(raw).unwrap().try_into().unwrap();
    let key = ed25519_dalek::SigningKey::from_bytes(&bytes);
    let raw = serde_json::to_vec(&body).unwrap();
    let headers = pdt_api::link::sign_headers(&key, path, &link, &p.project, &raw, 1, now_ms());
    let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    call_with(&p.remote.app, "POST", path, Some(body), &headers).await
}

fn open(session: &str, agent: &str, branch: Option<&str>) -> Value {
    json!({
        "sessionId": session, "agent": agent, "title": "x", "ticketKey": null, "branch": branch, "base": "main",
        "externalId": null, "hasHistory": false, "model": null, "permissionMode": "bypass",
        "credentials": "subscription", "instructions": null, "mcp": null,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hung_start_holds_up_no_other_sessions_open() {
    let p = paired().await;
    let make = json!({"branch": "slow", "base": "main", "existingBranch": false});
    let (s, v) = signed(&p, "/api/link/exec/worktree", make).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let slow = p.checkout.join(".worktrees").join("slow");
    std::fs::write(slow.join("fake-agent-hangs"), "").unwrap();

    // The agent's start there never finishes: it never answers.
    let hung = signed(&p, "/api/link/exec/open", open(&uuid::Uuid::now_v7().to_string(), "devin", Some("slow")));
    tokio::pin!(hung);
    tokio::select! {
        r = &mut hung => panic!("the hung start answered: {r:?}"),
        _ = wait_until("the hung start", async || slow.join("fake-agent-hung").exists()) => {}
    }

    // Another session's open goes through meanwhile.
    let quick = uuid::Uuid::now_v7().to_string();
    let next =
        tokio::time::timeout(Duration::from_secs(20), signed(&p, "/api/link/exec/open", open(&quick, "claude", None)));
    let (s, v) = tokio::select! {
        r = &mut hung => panic!("the hung start answered: {r:?}"),
        r = next => r.expect("the second session's open waited for the hung start"),
    };
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["proc"].as_str().is_some_and(|p| !p.is_empty()), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_opens_of_one_session_at_once_start_one_agent() {
    let p = paired().await;
    let id = uuid::Uuid::now_v7().to_string();
    let ((s1, a), (s2, b)) = tokio::join!(
        signed(&p, "/api/link/exec/open", open(&id, "claude", None)),
        signed(&p, "/api/link/exec/open", open(&id, "claude", None)),
    );
    assert_eq!((s1, s2), (StatusCode::OK, StatusCode::OK), "{a} {b}");
    assert_eq!(a["proc"], b["proc"], "one agent: {a} {b}");
    let rows = p.remote.state.store.list_open_exec_sessions(None).await.unwrap();
    assert_eq!(rows.iter().filter(|r| r.session_id == id).count(), 1);
}
