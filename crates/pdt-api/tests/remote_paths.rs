//! A remote attempt's worktree path is the one its instance reported (PDT-941): the owner never checks, reads or runs
//! in a folder by it. Owner and remote share a disk here ([`crate::remote_attempts`]), so the reported path is a real
//! folder on the owner's, as a malicious remote naming one of the owner's checkouts would make it.

use crate::common::wait::wait_until;
use crate::common::{call, call_with, git};
use crate::remote_attempts::{paired, pipeline, ticket};
use axum::http::StatusCode;
use serde_json::{Value, json};

/// Files calls go here.
const FILES: &str = "/api/link/exec/files";

/// A pdt-mcp call on the owner, as the session's agent.
async fn mcp(app: &axum::Router, bearer: &str, tool: &str, arguments: Value) -> Value {
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": tool, "arguments": arguments}});
    let (s, v) = call_with(app, "POST", "/api/mcp", Some(rpc), &[("authorization", bearer)]).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

#[tokio::test]
async fn the_owner_never_uses_a_remote_worktrees_path_as_a_folder_of_its_own() {
    let p = paired().await;
    let owner = &p.owner;
    pipeline(&p, &[]).await;
    let t = ticket(&p, "Fix the Windows client", &["windows", "agentic"]).await;
    let start = json!({"agent": "claude", "noSession": true});
    let (s, started) = call(&owner.app, "POST", &format!("/api/tickets/{t}/start"), Some(start)).await;
    assert_eq!(s, StatusCode::CREATED, "{started}");
    let branch = started["attempt"]["branch"].as_str().unwrap().to_string();
    let attempt = started["attempt"]["id"].as_str().unwrap().to_string();
    let path = p.checkout.join(".worktrees").join(&branch);
    assert!(path.is_dir());
    let coder = wait_until("the Coder's session", async || {
        pdt_api::run_workflows(&owner.state).await;
        let steps = owner.state.store.active_agent_steps().await.unwrap();
        steps.into_iter().find(|a| a.node_id == "code").and_then(|a| a.session_id)
    })
    .await;
    let bearer = format!("Bearer {}", pdt_api::mcp_token(&owner.state, &coder).unwrap());

    // A review comment quotes its lines through the remote's Files route, not by reading that folder here.
    std::fs::write(path.join("notes.txt"), "one\nseen there\n").unwrap();
    let before = owner.state.link.calls_to(FILES);
    let v =
        mcp(&owner.app, &bearer, "add_review_comment", json!({"file": "notes.txt", "line": 2, "body": "why?"})).await;
    assert_ne!(v["result"]["isError"], true, "{v}");
    assert_eq!(owner.state.link.calls_to(FILES) - before, 1);
    let wt = started["attempt"]["worktreeId"].as_str().unwrap();
    let comments = owner.state.store.list_review_comments(wt).await.unwrap();
    assert_eq!(comments.iter().map(|c| c.line_text.as_str()).collect::<Vec<_>>(), ["seen there"], "{comments:?}");

    // `submitted` doesn't run git here in that folder: its uncommitted change isn't the owner's to report.
    git(&path, &["add", "notes.txt"]);
    git(&path, &["commit", "-q", "-m", "notes"]);
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let v = mcp(&owner.app, &bearer, "submit_outcome", json!({"outcome": "submitted", "summary": "done"})).await;
    let said = v["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert!(v["result"]["isError"] != true && !said.contains("notes.txt"), "{v}");

    // A command step set to run in the attempt's worktree is refused, not run in that folder here.
    let doc = json!({"name": "Probe", "nodes": [{"id": "go", "kind": "manual", "version": 1},
        {"id": "run", "kind": "command", "version": 1,
         "config": {"program": env!("CARGO_BIN_EXE_fake-command"), "args": ["echo"], "cwd": "attempt"}}],
        "edges": [{"from": "go", "to": "run"}]});
    let body = json!({"doc": doc, "enabled": true, "projectId": p.project});
    let (s, w) = call(&owner.app, "POST", "/api/workflows", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{w}");
    let wf = w["id"].as_str().unwrap();
    let input = json!({"input": {"projectId": p.project, "attemptId": attempt}});
    let (s, r) = call(&owner.app, "POST", &format!("/api/workflows/{wf}/run"), Some(input)).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let run = r["runId"].as_str().unwrap().to_string();
    let detail = wait_until("the probe to finish", async || {
        pdt_api::run_workflows(&owner.state).await;
        let (_, v) = call(&owner.app, "GET", &format!("/api/workflow-runs/{run}"), None).await;
        if v["status"] == "running" { Err(v) } else { Ok(v) }
    })
    .await;
    assert_eq!(detail["status"], "failed", "{detail}");
    assert!(detail.to_string().contains("on a remote instance"), "{detail}");
    assert!(!detail.to_string().contains(&*path.to_string_lossy()), "it never ran there: {detail}");
}
