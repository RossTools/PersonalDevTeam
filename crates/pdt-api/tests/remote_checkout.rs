//! The remote instance's checkout of a project (PDT-777): two first tickets share one clone, its folder can't move
//! once it is made, pairing again keeps it (and ends the old link's agents), and Leave can delete it.

use crate::common::wait::wait_until;
use crate::common::{self, call, call_with, git};
use crate::remote_attempts::{agent_says, instance, paired, ticket};
use axum::http::StatusCode;
use base64::Engine;
use serde_json::json;
use std::path::PathBuf;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

#[tokio::test(flavor = "multi_thread")]
async fn two_first_tickets_share_one_clone_whose_folder_stays_until_leave_deletes_it() {
    let owner = instance("studio", None).await;
    let remote = instance("win-box", None).await;
    let origin = owner.tmp.path().join("origin");
    common::init_repo(&origin);
    let main = owner.tmp.path().join("valley");
    git(owner.tmp.path(), &["clone", "-q", &origin.to_string_lossy(), &main.to_string_lossy()]);
    let (s, p) =
        call(&owner.app, "POST", "/api/projects", Some(json!({"name": "Valley", "repoPath": main.to_string_lossy()})))
            .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let project = p["id"].as_str().unwrap().to_string();
    let (_, v) = call(&owner.app, "POST", &format!("/api/projects/{project}/remote-instances/pairing"), None).await;
    let join = json!({"ownerAddress": owner.url, "code": v["pairing"]["code"], "address": remote.url});
    let (s, joined) = call(&remote.app, "POST", "/api/remote-projects", Some(join)).await;
    assert_eq!(s, StatusCode::CREATED, "{joined}");
    let rp = joined["project"]["id"].as_str().unwrap().to_string();
    // Kept by the owner's project, so pairing again finds the same folder.
    let checkout = PathBuf::from(joined["checkoutPath"].as_str().unwrap());
    assert_eq!(checkout, remote.state.data_dir.join("checkouts").join(&project), "{joined}");
    // Two tickets' worktrees asked for at once, as the owner would with room for both.
    let link = joined["link"]["linkId"].as_str().unwrap().to_string();
    let raw = owner.state.secrets.get(&format!("project-link:{link}")).unwrap().unwrap();
    let bytes: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(raw).unwrap().try_into().unwrap();
    let key = ed25519_dalek::SigningKey::from_bytes(&bytes);
    let worktree = async |branch: &str| {
        const PATH: &str = "/api/link/exec/worktree";
        let body = json!({"branch": branch, "base": "main", "existingBranch": false});
        let raw = serde_json::to_vec(&body).unwrap();
        let headers = pdt_api::link::sign_headers(&key, PATH, &link, &project, &raw, 1, now_ms());
        let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        call_with(&remote.app, "POST", PATH, Some(body), &headers).await
    };
    // At once in one `.git`: on Windows git can fail reading a config another git is replacing (PDT-871).
    let (one, two, three, four) = tokio::join!(worktree("one"), worktree("two"), worktree("three"), worktree("four"));
    for (b, (s, v)) in [("one", one), ("two", two), ("three", three), ("four", four)] {
        assert_eq!(s, StatusCode::OK, "{b}: {v}");
        let wt = checkout.join(".worktrees").join(b);
        assert!(pdt_git::rev_parse(&wt, "HEAD").is_some(), "{b}");
    }
    let left: Vec<_> = std::fs::read_dir(checkout.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left.len(), 1, "nothing but the checkout: {left:?}");

    // Its worktrees are there: the folder can't move now, but saying the same one again is fine.
    let url = format!("/api/remote-projects/{rp}");
    let elsewhere = remote.tmp.path().join("elsewhere");
    let (s, v) = call(&remote.app, "PATCH", &url, Some(json!({"checkoutPath": elsewhere.to_string_lossy()}))).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert!(v["message"].as_str().unwrap().contains("can't change now"), "{v}");
    let (s, v) = call(&remote.app, "PATCH", &url, Some(json!({"checkoutPath": ""}))).await;
    assert_eq!((s, v["checkoutPath"].as_str()), (StatusCode::OK, checkout.to_str()), "{v}");

    let (s, v) = call(&remote.app, "DELETE", &format!("{url}?deleteCheckout=true"), None).await;
    assert_eq!((s, &v["checkoutLeft"]), (StatusCode::OK, &json!(false)), "{v}");
    assert!(!checkout.exists(), "Leave deleted the checkout");
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_again_ends_the_old_links_agents_and_keeps_the_checkout() {
    let p = paired().await;
    let t = ticket(&p, "Port the client", &["windows"]).await;
    let start = json!({"agent": "claude", "permissionMode": "bypass"});
    let (s, started) = call(&p.owner.app, "POST", &format!("/api/tickets/{t}/start"), Some(start)).await;
    assert_eq!(s, StatusCode::CREATED, "{started}");
    let agent = started["session"]["id"].as_str().unwrap().to_string();
    wait_until("the first reply", async || !agent_says(&p, &agent).await.is_empty()).await;

    let (_, v) =
        call(&p.owner.app, "POST", &format!("/api/projects/{}/remote-instances/pairing", p.project), None).await;
    let join = json!({"ownerAddress": p.owner.url, "code": v["pairing"]["code"], "address": p.remote.url});
    let (s, joined) = call(&p.remote.app, "POST", "/api/remote-projects", Some(join)).await;
    assert_eq!(s, StatusCode::CREATED, "{joined}");
    assert_eq!(joined["checkoutPath"], p.checkout.to_string_lossy().as_ref(), "the same checkout: {joined}");
    let (_, listed) = call(&p.remote.app, "GET", "/api/remote-projects", None).await;
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");

    wait_until("the old link's agent to stop", async || {
        let rows = p.remote.state.store.list_open_exec_sessions(None).await.unwrap();
        let open: Vec<_> = rows.iter().filter(|r| r.ended_at.is_none()).map(|r| r.session_id.clone()).collect();
        open.is_empty().then_some(()).ok_or(open)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_owner_sends_is_checked_before_it_names_a_folder_or_a_command() {
    let p = paired().await;
    let (_, v) = call(&p.owner.app, "GET", &format!("/api/projects/{}/remote-instances", p.project), None).await;
    let link = v["instances"][0]["linkId"].as_str().unwrap().to_string();
    let raw = p.owner.state.secrets.get(&format!("project-link:{link}")).unwrap().unwrap();
    let bytes: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(raw).unwrap().try_into().unwrap();
    let key = ed25519_dalek::SigningKey::from_bytes(&bytes);
    let signed = async |path: &str, body: serde_json::Value| {
        let raw = serde_json::to_vec(&body).unwrap();
        let headers = pdt_api::link::sign_headers(&key, path, &link, &p.project, &raw, 1, now_ms());
        let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        call_with(&p.remote.app, "POST", path, Some(body), &headers).await
    };

    // A session id that isn't a UUID would name a folder outside `sessions`.
    let escape = p.remote.tmp.path().join("escaped");
    for id in ["../../escaped", escape.to_str().unwrap()] {
        let open = json!({
            "sessionId": id, "agent": "claude", "title": "x", "ticketKey": null, "branch": null, "base": "main",
            "externalId": null, "hasHistory": false, "model": null, "permissionMode": "ask",
            "credentials": "subscription", "instructions": {"text": "x", "fileName": "CLAUDE.md"}, "mcp": null,
        });
        let (s, v) = signed("/api/link/exec/open", open).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{id}: {v}");
    }
    assert!(!escape.exists());

    // A branch that would leave `.worktrees` is refused by removing and by git, as by making one.
    for branch in ["..\\..\\x", "C:\\x", "../x"] {
        let remove = json!({"branch": branch, "force": true, "deleteBranch": true});
        let (s, v) = signed("/api/link/exec/remove-worktree", remove).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{branch}: {v}");
        let (s, v) = signed("/api/link/exec/git", json!({"branch": branch, "op": {"op": "head"}})).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{branch}: {v}");
        let (s, v) = signed("/api/link/exec/run/config", json!({"branch": branch})).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{branch}: {v}");
        let (s, v) =
            signed("/api/link/exec/run/start", run_start(&uuid::Uuid::now_v7().to_string(), Some(branch))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{branch}: {v}");
    }

    // A run id names `runs/scripts/<id>` and the run's logs: only a UUID or a CI run's id starts a run.
    for id in ["..\\..\\escaped", "../../escaped", escape.to_str().unwrap()] {
        let (s, v) = signed("/api/link/exec/run/start", run_start(id, None)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{id}: {v}");
    }
    assert!(p.remote.state.store.list_active_runs().await.unwrap().is_empty());

    // A clone can commit `.worktrees -> ../..`: no agent starts, and no worktree is made or removed, where it points.
    #[cfg(unix)]
    {
        let worktrees = p.checkout.join(".worktrees");
        if worktrees.exists() {
            std::fs::rename(&worktrees, p.remote.tmp.path().join("worktrees-before")).unwrap();
        }
        let out = p.remote.tmp.path().join("out");
        std::fs::create_dir_all(out.join("evil")).unwrap();
        std::os::unix::fs::symlink(&out, &worktrees).unwrap();
        let open = json!({
            "sessionId": uuid::Uuid::now_v7().to_string(), "agent": "claude", "title": "x", "ticketKey": null,
            "branch": "evil", "base": "main", "externalId": null, "hasHistory": false, "model": null,
            "permissionMode": "ask", "credentials": "subscription", "instructions": null, "mcp": null,
        });
        let unsafe_path = |s: StatusCode, v: &serde_json::Value| {
            (s, v["code"].as_str()) == (StatusCode::BAD_REQUEST, Some("worktree_path_unsafe"))
        };
        let (s, v) = signed("/api/link/exec/open", open).await;
        assert!(unsafe_path(s, &v), "open: {s} {v}");
        let make = json!({"branch": "other", "base": "main", "existingBranch": false});
        let (s, v) = signed("/api/link/exec/worktree", make).await;
        assert!(unsafe_path(s, &v), "make: {s} {v}");
        let remove = json!({"branch": "evil", "force": true, "deleteBranch": true});
        let (s, v) = signed("/api/link/exec/remove-worktree", remove).await;
        assert!(unsafe_path(s, &v), "remove: {s} {v}");
        assert!(out.join("evil").is_dir() && !out.join("other").exists());
        assert!(p.remote.state.store.list_open_exec_sessions(None).await.unwrap().is_empty());
    }

    // A bundle request names a handful of commits, not one process each for thousands.
    let have: Vec<String> = (0..1000).map(|i| format!("{i:040x}")).collect();
    let (s, v) = signed("/api/link/exec/git/branch", json!({"branch": "main", "have": have})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
}

/// A `/link/exec/run/start` body for run `id` in `branch`'s worktree (None: the checkout).
fn run_start(id: &str, branch: Option<&str>) -> serde_json::Value {
    json!({
        "runId": id, "proc": "p", "kind": "run", "branch": branch, "runBranch": "main",
        "def": {"name": "app", "setup": null, "command": "echo hi", "web": false, "data": false, "detach": false, "env": {}},
    })
}

/// Each route the owner calls on a remote instance checks the signature before it reads the body: an unsigned
/// request whose body fits no route is refused as unsigned, never as bad input.
#[tokio::test]
async fn link_exec_routes_refuse_an_unsigned_request_before_reading_it() {
    let remote = instance("win-box", None).await;
    for path in [
        "open",
        "send",
        "answer",
        "interrupt",
        "set",
        "close",
        "events",
        "worktree",
        "remove-worktree",
        "git",
        "run/start",
        "run/stop",
        "run/config",
        "files",
        "download",
        "pty/open",
        "pty/attach",
        "pty/write",
        "secrets",
        "git/branch",
    ] {
        let uri = format!("/api/link/exec/{path}");
        let (s, v) = call(&remote.app, "POST", &uri, Some(json!({"unexpected": true}))).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{path}: {v}");
        assert_eq!(v["code"], "link_refused", "{path}: {v}");
    }
}

/// A checkout that won't delete doesn't fail a Leave that already happened: the reply says it was left, without the
/// folder's path, and the project is gone (PDT-897).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn leave_that_cant_delete_the_checkout_still_leaves() {
    use std::os::unix::fs::PermissionsExt;
    let p = paired().await;
    // A folder whose files can't be removed: its own permissions forbid it.
    let stuck = p.checkout.join("stuck");
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("f"), "x").unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555)).unwrap();

    let url = format!("/api/remote-projects/{}?deleteCheckout=true", p.remote_project);
    let (s, v) = call(&p.remote.app, "DELETE", &url, None).await;
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["checkoutLeft"], true, "{v}");
    assert!(!v.to_string().contains(&*p.checkout.to_string_lossy()), "no path: {v}");
    let (_, listed) = call(&p.remote.app, "GET", "/api/remote-projects", None).await;
    assert_eq!(listed.as_array().unwrap().len(), 0, "{listed}");
    // Asking again finds nothing to leave, rather than failing the same way.
    let (s, v) = call(&p.remote.app, "DELETE", &url, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
}
