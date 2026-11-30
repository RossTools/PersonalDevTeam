//! Attachments from a session on a remote instance (PDT-740): an owner (`studio`) and a remote instance (`win-box`) on
//! loopback, as in `remote_attempts.rs`. The folder win-box reports for its session is a path on win-box, so the
//! owner never reads files by path for it: the agent attaches only images pasted into its conversation.

use crate::common::{call, call_raw};
use crate::remote_attempts::{agent_says, paired, said_after, send, ticket};
use axum::http::StatusCode;
use serde_json::json;
use std::path::PathBuf;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRfake";

#[tokio::test]
async fn a_remote_session_attaches_pasted_images_but_never_a_path_on_the_owner() {
    let p = paired().await;
    let t = ticket(&p, "Screenshot the crash", &["windows"]).await;
    let (s, started) =
        call(&p.owner.app, "POST", &format!("/api/tickets/{t}/start"), Some(json!({"agent": "claude"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{started}");
    assert_eq!(started["session"]["instance"]["name"], "win-box");
    let id = started["session"]["id"].as_str().unwrap().to_string();
    crate::common::wait::wait_until("the first reply", async || !agent_says(&p, &id).await.is_empty()).await;
    let attach = async |files: serde_json::Value| {
        let n = agent_says(&p, &id).await.len();
        let args = json!({"body": "See this.", "files": files});
        send(&p, &id, &format!("mcp: add_ticket_comment {args}")).await;
        said_after(&p, &id, n, "mcp add_ticket_comment").await
    };

    // The folder the remote reported, and the owner's own temporary folder: both on this machine in the test, neither
    // read for it.
    let cwd = PathBuf::from(started["session"]["cwd"].as_str().unwrap());
    let in_cwd = cwd.join("shot.png");
    std::fs::write(&in_cwd, PNG).unwrap();
    let tmp = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    std::fs::write(tmp.path(), PNG).unwrap();
    for path in [in_cwd, tmp.path().to_path_buf()] {
        let said = attach(json!([path.to_string_lossy()])).await;
        assert!(said.contains("runs on win-box") && said.contains("pasted:1"), "{said}");
    }
    let (_, list) = call(&p.owner.app, "GET", &format!("/api/tickets/{t}/attachments"), None).await;
    assert_eq!(list, json!([]), "nothing was attached");

    // An image the user pasted is kept on the owner, so it attaches.
    let (s, _, _) = call_raw(&p.owner.app, "POST", &format!("/api/sessions/{id}/attachments"), PNG.to_vec()).await;
    assert_eq!(s, StatusCode::CREATED);
    let said = attach(json!(["pasted:1"])).await;
    assert!(said.contains("\"commented\": true") || said.contains("\"commented\":true"), "{said}");
    let (_, list) = call(&p.owner.app, "GET", &format!("/api/tickets/{t}/attachments"), None).await;
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
}
