//! Removing a remote instance while the owner follows sessions on it (PDT-774): they end with a note saying why, the
//! owner stops reading its events, and the ticket whose worktree was there can still be finished.

use crate::common::call;
use crate::common::wait::wait_until;
use crate::remote_attempts::{agent_says, events, get_ticket, paired, sessions, ticket, worktrees};
use axum::http::StatusCode;
use serde_json::json;
use std::time::Duration;

#[tokio::test(flavor = "multi_thread")]
async fn removing_an_instance_ends_its_sessions_and_its_poller() {
    let p = paired().await;
    let owner = &p.owner;
    let t = ticket(&p, "Port the client", &["windows"]).await;
    let start = json!({"agent": "claude", "permissionMode": "bypass"});
    let (s, started) = call(&owner.app, "POST", &format!("/api/tickets/{t}/start"), Some(start)).await;
    assert_eq!(s, StatusCode::CREATED, "{started}");
    let agent = started["session"]["id"].as_str().unwrap().to_string();
    wait_until("the first reply", async || !agent_says(&p, &agent).await.is_empty()).await;
    let body = json!({"projectId": p.project, "kind": "shell", "cols": 80, "rows": 24, "instanceId": p.instance_id});
    let (s, shell) = call(&owner.app, "POST", "/api/sessions", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{shell}");
    let shell = shell["id"].as_str().unwrap().to_string();
    assert_eq!(owner.state.exec.pollers(), 1, "the owner reads win-box's events");

    let (_, v) = call(&owner.app, "GET", &format!("/api/projects/{}/remote-instances", p.project), None).await;
    let link = v["instances"][0]["linkId"].as_str().unwrap().to_string();
    let url = format!("/api/projects/{}/remote-instances/{link}", p.project);
    let (s, v) = call(&owner.app, "DELETE", &url, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    wait_until("the sessions to end", async || {
        let list = sessions(&p).await;
        let running: Vec<_> = list.iter().filter(|s| s["status"] == "running").map(|s| s["id"].clone()).collect();
        running.is_empty().then_some(()).ok_or(running)
    })
    .await;
    assert!(sessions(&p).await.iter().any(|s| s["id"] == shell.as_str()), "the shell stays, ended");
    let note = wait_until("the conversation to say why", async || {
        let all = events(&p, &agent).await;
        all.iter()
            .rev()
            .find(|e| e["event"]["kind"] == "error")
            .map(|e| e["event"]["text"].as_str().unwrap_or_default().to_string())
    })
    .await;
    assert!(note.contains("win-box was removed from the project"), "{note}");
    wait_until("the poller to stop", async || owner.state.exec.pollers() == 0).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(owner.state.exec.pollers(), 0, "and it isn't started again");

    // The ticket's worktree was on win-box: finishing forgets it.
    assert_eq!(worktrees(&p).await.len(), 1);
    let finish = json!({"stopRunning": true, "discardChanges": true});
    let (s, r) = call(&owner.app, "POST", &format!("/api/tickets/{t}/finish"), Some(finish)).await;
    assert_eq!((s, r["outcome"].as_str()), (StatusCode::OK, Some("finished")), "{r}");
    assert_eq!(r["worktreeRemoved"], true, "{r}");
    assert!(worktrees(&p).await.is_empty());
    assert_eq!(get_ticket(&p, &t).await["stage"], "done");
}
