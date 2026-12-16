use crate::common;
use crate::port_blocks;

use axum::http::StatusCode;
use common::wait::{still_after, wait_until};
use common::{call, git};
use pdt_api::{AppState, router};
use pdt_tailscale::testing::RecordingTailscale;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// A web server in node (CI has node for pnpm): answers every request with the run's branch.
const CONFIG: &str = r#"
[[run]]
name = "web"
setup = "node -e \"require('fs').writeFileSync(require('path').join(process.env.PDT_RUN_DATA, 'setup.txt'), String(process.env.PORT))\""
command = "node -e \"require('http').createServer((q, s) => s.end(process.env.PDT_RUN_BRANCH)).listen(Number(process.env.PORT), '127.0.0.1')\""
web = true
data = true

[[run]]
name = "webhost"
command = "node -e \"require('http').createServer((q, s) => s.end(process.env.SEEN_HOST)).listen(Number(process.env.PORT), '127.0.0.1')\""
web = true
env = { SEEN_HOST = "$PDT_RUN_HOST" }

[[run]]
name = "broken-setup"
setup = "node -e \"process.exit(3)\""
command = "node -e \"setTimeout(() => {}, 60000)\""

[[run]]
name = "web6"
command = "node -e \"require('http').createServer((q, s) => s.end('six')).listen(Number(process.env.PORT), '::1')\""
web = true

[[run]]
name = "idle"
command = "node -e \"setTimeout(() => {}, 120000)\""

[[run]]
name = "idle2"
command = "node -e \"setTimeout(() => {}, 120000)\""

[[run]]
name = "app"
command = "node -e \"console.log('app up on ' + process.env.PDT_RUN_BRANCH); setTimeout(() => {}, 120000)\""
detach = true

[[run]]
name = "app-exits"
command = "node -e \"console.log('bye'); process.exit(3)\""
detach = true

[[test]]
name = "ok"
command = "node -e \"process.exit(0)\""

[[test]]
name = "bad"
command = "node -e \"process.exit(1)\""

[[test]]
name = "hosttest"
command = "node -e \"require('fs').appendFileSync('hosttest-starts.txt', process.env.SEEN_HOST + '\\n'); setTimeout(() => {}, 120000)\""
env = { SEEN_HOST = "$PDT_RUN_HOST" }

[[test]]
name = "shim"
command = '.\failing-shim'
"#;

struct Env {
    app: axum::Router,
    state: AppState,
    pid: String,
    repo: PathBuf,
    _tmp: tempfile::TempDir,
}

/// A block of 40 run ports in 10000–19999, below every OS's ephemeral range (Linux starts at 32768, Windows and macOS
/// at 49152) and apart from pdtd's lifecycle tests (20000–29999), so a port the OS hands to some connection never lands
/// in it. Each call claims a block no other test holds (`port_blocks`).
fn free_range() -> (u16, u16) {
    let start = port_blocks::claim(10000, 250, 40);
    (start, start + 39)
}

async fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join(".pdt")).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join(".pdt").join("project.toml"), CONFIG).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let store = pdt_store::Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let state = common::app_state(store, tmp.path());
    let app = router(state.clone(), None);
    let (s, p) =
        call(&app, "POST", "/api/projects", Some(json!({"name": "P", "repoPath": repo.to_string_lossy()}))).await;
    assert_eq!(s, StatusCode::CREATED);
    common::approve_commands(&app, p["id"].as_str().unwrap(), None).await;
    let (start, end) = free_range();
    let (s, v) = call(&app, "PUT", "/api/host/settings", Some(json!({"runPorts": {"start": start, "end": end}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    Env { app, state, pid: p["id"].as_str().unwrap().into(), repo, _tmp: tmp }
}

async fn start(env: &Env, body: Value) -> (StatusCode, Value) {
    call(&env.app, "POST", &format!("/api/projects/{}/runs", env.pid), Some(body)).await
}

pub(crate) async fn wait_state(app: &axum::Router, id: &str, want: &[&str]) -> Value {
    wait_until(&format!("run {id} to be {want:?}"), async || {
        let (_, r) = call(app, "GET", &format!("/api/runs/{id}"), None).await;
        if want.contains(&r["state"].as_str().unwrap_or("")) { Ok(r) } else { Err(r) }
    })
    .await
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

async fn http_get(port: u16) -> String {
    http_get_with(port, "x", "").await
}

/// A GET to pdtd's port `pdtd` for the tailnet `host`, as `tailscale serve` sends it for the tailnet user `login`.
pub(crate) async fn http_get_as(pdtd: u16, host: &str, login: &str) -> String {
    http_get_with(pdtd, host, &format!("Tailscale-User-Login: {login}\r\nX-Forwarded-For: 100.64.0.2\r\n")).await
}

async fn http_get_with(port: u16, host: &str, headers: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(format!("GET / HTTP/1.0\r\nHost: {host}\r\n{headers}\r\n").as_bytes()).await.unwrap();
    let mut buf = String::new();
    s.read_to_string(&mut buf).await.unwrap();
    buf
}

#[tokio::test]
async fn web_run_becomes_ready_and_serves_its_branch() {
    let env = setup().await;
    let (s, r) = start(&env, json!({"name": "web", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    assert_eq!(r["branch"], "main");
    let id = r["id"].as_str().unwrap();
    let r = wait_state(&env.app, id, &["ready", "failed"]).await;
    assert_eq!(r["state"], "ready", "{r}");
    let port = r["port"].as_u64().unwrap() as u16;
    assert_eq!(r["url"], format!("http://127.0.0.1:{port}/"));
    assert!(http_get(port).await.ends_with("main"));
    let data = PathBuf::from(r["dataDir"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(data.join("setup.txt")).unwrap(), port.to_string(), "setup saw $PORT");
    let (_, list) = call(&env.app, "GET", &format!("/api/projects/{}/runs", env.pid), None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (_, active) = call(&env.app, "GET", "/api/runs", None).await;
    assert_eq!(active.as_array().unwrap().len(), 1);
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, id, &["stopped"]).await;
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn stopping_a_web_run_frees_its_port() {
    let env = setup().await;
    let (_, r) = start(&env, json!({"name": "web", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    let r = wait_state(&env.app, &id, &["ready", "failed"]).await;
    let port = r["port"].as_u64().unwrap() as u16;
    let (s, _) = call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let r = wait_state(&env.app, &id, &["stopped", "failed"]).await;
    assert_eq!(r["state"], "stopped", "{r}");
    wait_until(&format!("the node server (a grandchild of the shell) to let go of port {port}"), async || {
        std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
    })
    .await;
    let (s, v) = call(&env.app, "POST", &format!("/api/runs/{id}/restart"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let r = wait_state(&env.app, &id, &["ready", "failed"]).await;
    assert_eq!(r["state"], "ready", "restarts after a stop: {r}");
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, &id, &["stopped"]).await;
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn failing_setup_fails_the_run() {
    let env = setup().await;
    let (_, r) = start(&env, json!({"name": "broken-setup", "kind": "run"})).await;
    let r = wait_state(&env.app, r["id"].as_str().unwrap(), &["failed", "ready"]).await;
    assert_eq!((r["state"].as_str(), r["exitCode"].as_i64()), (Some("failed"), Some(3)), "{r}");
    assert!(r["error"].as_str().unwrap().contains("setup"));
    assert_eq!(r["port"], Value::Null, "not a web run");
}

#[tokio::test]
async fn tests_pass_and_fail() {
    let env = setup().await;
    let (_, ok) = start(&env, json!({"name": "ok", "kind": "test"})).await;
    let (_, bad) = start(&env, json!({"name": "bad", "kind": "test"})).await;
    let ok = wait_state(&env.app, ok["id"].as_str().unwrap(), &["passed", "failed"]).await;
    let bad = wait_state(&env.app, bad["id"].as_str().unwrap(), &["passed", "failed"]).await;
    assert_eq!(ok["state"], "passed");
    assert_eq!((bad["state"].as_str(), bad["exitCode"].as_i64()), (Some("failed"), Some(1)));
    let (s, v) = start(&env, json!({"name": "nope", "kind": "test"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::NOT_FOUND, Some("unknown_run")));
}

#[tokio::test]
async fn a_run_opens_a_tab_in_its_project_workspace_or_where_asked() {
    let env = setup().await;
    let tabs = |w: &Value| -> Vec<String> {
        w["tabs"].as_array().unwrap().iter().map(|t| t["runId"].as_str().unwrap().to_string()).collect()
    };
    let (_, list) = call(&env.app, "GET", "/api/workspaces", None).await;
    let home = list[0]["id"].as_str().unwrap().to_string();
    let (_, first) = start(&env, json!({"name": "ok", "kind": "test"})).await;
    let (s, second) =
        start(&env, json!({"name": "bad", "kind": "test", "tab": {"workspaceId": home, "position": 0}})).await;
    assert_eq!(s, StatusCode::CREATED, "{second}");
    let (_, list) = call(&env.app, "GET", "/api/workspaces", None).await;
    assert_eq!(tabs(&list[0]), [second["id"].as_str().unwrap(), first["id"].as_str().unwrap()]);
    let (s, v) = start(&env, json!({"name": "ok", "kind": "test", "tab": {"workspaceId": "nope"}})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("unknown_workspace")));
    for r in [&first, &second] {
        wait_state(&env.app, r["id"].as_str().unwrap(), &["passed", "failed"]).await;
    }
}

/// A step that runs a `.cmd` shim (like pnpm.cmd) keeps the shim's exit code (ruling F22). This shim's code is lost
/// when the step's batch file hands control to it without `call`.
#[cfg(windows)]
#[tokio::test]
async fn a_cmd_shim_keeps_its_exit_code() {
    let env = setup().await;
    std::fs::write(
        env.repo.join("failing-shim.cmd"),
        "@echo off\r\nsetlocal\r\nnode -e \"process.exit(3)\"\r\nendlocal\r\n",
    )
    .unwrap();
    let (_, r) = start(&env, json!({"name": "shim", "kind": "test"})).await;
    let r = wait_state(&env.app, r["id"].as_str().unwrap(), &["passed", "failed"]).await;
    assert_eq!((r["state"].as_str(), r["exitCode"].as_i64()), (Some("failed"), Some(3)), "{r}");
}

#[tokio::test]
async fn the_run_limit_asks_before_stopping_another_run() {
    let env = setup().await;
    call(&env.app, "PUT", "/api/host/settings", Some(json!({"maxConcurrentRuns": 1}))).await;
    let (_, first) = start(&env, json!({"name": "web", "kind": "run"})).await;
    let first = first["id"].as_str().unwrap().to_string();
    wait_state(&env.app, &first, &["ready"]).await;
    let (s, v) = start(&env, json!({"name": "broken-setup", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("too_many_runs")), "{v}");
    let (s, v) = start(&env, json!({"name": "ok", "kind": "test"})).await;
    assert_eq!(s, StatusCode::CREATED, "tests do not count: {v}");
    let (s, v) = start(&env, json!({"name": "broken-setup", "kind": "run", "stopRunId": first})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    wait_state(&env.app, &first, &["stopped"]).await;
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn restarting_a_run_counts_toward_the_limit() {
    let env = setup().await;
    call(&env.app, "PUT", "/api/host/settings", Some(json!({"maxConcurrentRuns": 1}))).await;
    let (_, a) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    let a = a["id"].as_str().unwrap().to_string();
    call(&env.app, "POST", &format!("/api/runs/{a}/stop"), None).await;
    wait_state(&env.app, &a, &["stopped"]).await;
    let (_, b) = start(&env, json!({"name": "idle2", "kind": "run"})).await;
    let b = b["id"].as_str().unwrap().to_string();
    let restart = format!("/api/runs/{a}/restart");
    let (s, v) = call(&env.app, "POST", &restart, None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("too_many_runs")), "{v}");
    let (s, v) = call(&env.app, "POST", &restart, Some(json!({"stopRunId": "not-active"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("too_many_runs")), "{v}");
    let (s, v) = call(&env.app, "POST", &restart, Some(json!({"stopRunId": b}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    wait_state(&env.app, &b, &["stopped"]).await;
    let r = wait_state(&env.app, &a, &["starting", "ready", "running"]).await;
    assert!(r["error"].is_null(), "{r}");
    call(&env.app, "POST", &format!("/api/runs/{a}/stop"), None).await;
    env.state.ptys.shutdown().await;
}

/// Asserts a run's `port` is mapped on the tailnet to pdtd's own port `pdtd` (never the run's), so the owner check applies.
pub(crate) fn mapped_to_pdtd(calls: &[String], port: u16, pdtd: u16) {
    let prefix = format!("serve --bg --https={port} http://127.0.0.1:");
    let target = calls
        .iter()
        .rev()
        .find_map(|c| c.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("{port} not mapped: {calls:?}"));
    assert_eq!(target.parse::<u16>().unwrap(), pdtd, "not mapped to pdtd's own port: {calls:?}");
}

fn recording() -> Arc<RecordingTailscale> {
    Arc::new(RecordingTailscale::new(Ok(pdt_tailscale::TsStatus {
        dns_name: "box.t.ts.net".into(),
        self_login: None,
        https_enabled: true,
    })))
}

#[tokio::test]
async fn remote_runs_get_https_links_and_mappings() {
    let mut env = setup().await;
    let fake = recording();
    env.state.tailscale = fake.clone();
    *env.state.remote.lock().unwrap() = pdt_api::RemoteStatus {
        enabled: true,
        active: true,
        dns_name: Some("box.t.ts.net".into()),
        ..Default::default()
    };
    env.app = router(env.state.clone(), None);
    let (_, r) = start(&env, json!({"name": "web", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    let r = wait_state(&env.app, &id, &["ready", "failed"]).await;
    let port = r["port"].as_u64().unwrap();
    assert_eq!(r["url"], format!("https://box.t.ts.net:{port}/"));
    mapped_to_pdtd(&fake.calls(), port as u16, env.state.listen_port);
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, &id, &["stopped"]).await;
    assert_eq!(fake.calls().last().unwrap(), &format!("serve --https={port} off"));
    env.state.ptys.shutdown().await;
}

/// Review Focus 5, with the controller's ruling: a run the previous pdtd left on a port that is now taken moves to a
/// free one. Applying remote access at startup maps nothing for it (the old port may now be another instance's),
/// the resumed run maps its new port, and the old port, which this instance never mapped, is never unserved.
#[tokio::test]
async fn a_resumed_run_that_moves_port_maps_only_its_new_port() {
    let mut env = setup().await;
    let fake = recording();
    env.state.tailscale = fake.clone();
    env.app = router(env.state.clone(), None);
    let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let old = squatter.local_addr().unwrap().port();
    let now = 1;
    let left_behind = pdt_core::run::Run {
        id: "left-behind".into(),
        project_id: env.pid.clone(),
        worktree_id: None,
        branch: "main".into(),
        name: "web".into(),
        kind: pdt_core::run::RunKind::Run,
        state: pdt_core::run::RunState::Ready,
        port: Some(old),
        url: Some(format!("https://box.t.ts.net:{old}/")),
        data_dir: Some(env._tmp.path().join("data").join("old-run").to_string_lossy().into_owned()),
        cwd: env.repo.to_string_lossy().into_owned(),
        exit_code: None,
        error: None,
        detached: false,
        process: None,
        instance: None,
        created_at: now,
        updated_at: now,
    };
    env.state.store.insert_run(&left_behind).await.unwrap();
    let (s, v) = call(
        &env.app,
        "PUT",
        "/api/host/settings",
        Some(json!({"remoteAccess": true, "ownerLogin": "me@example.com"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // pdtd's startup order: apply remote access, then resume.
    pdt_api::apply_remote_access(&env.state).await;
    assert!(fake.calls().iter().all(|c| !c.contains(&format!("--https={old}"))), "{:?}", fake.calls());
    assert_eq!(pdt_api::resume_runs(&env.state).await, 1);
    // The row still says "ready" from the previous daemon, so wait for the new server itself.
    let (_, r) = call(&env.app, "GET", "/api/runs/left-behind", None).await;
    let new = r["port"].as_u64().unwrap() as u16;
    assert_ne!(new, old, "{r}");
    assert_eq!(r["url"], format!("https://box.t.ts.net:{new}/"));
    wait_until(&format!("the server on port {new}"), async || {
        tokio::net::TcpStream::connect(("127.0.0.1", new)).await.is_ok()
    })
    .await;
    wait_state(&env.app, "left-behind", &["ready"]).await;
    let calls = fake.calls();
    assert!(calls.iter().all(|c| !c.contains(&format!("--https={old}"))), "the old port is left alone: {calls:?}");
    mapped_to_pdtd(&calls, new, env.state.listen_port);
    call(&env.app, "POST", "/api/runs/left-behind/stop", None).await;
    wait_state(&env.app, "left-behind", &["stopped"]).await;
    env.state.ptys.shutdown().await;
}

/// PDT-355: a pdtd with remote access on maps a web run's port, then exits; the run's row stays active and the
/// mapping stays in Tailscale. Returns the run's id and port.
async fn exit_with_a_mapped_web_run(env: &mut Env, fake: &Arc<RecordingTailscale>) -> (String, u16) {
    env.state.tailscale = fake.clone();
    env.app = router(env.state.clone(), None);
    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, r) = start(env, json!({"name": "web", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    let r = wait_state(&env.app, &id, &["ready"]).await;
    let port = r["port"].as_u64().unwrap() as u16;
    mapped_to_pdtd(&fake.calls(), port as u16, env.state.listen_port);
    env.state.shutting_down.store(true, std::sync::atomic::Ordering::SeqCst);
    env.state.ptys.shutdown().await;
    (id, port)
}

/// The next pdtd on the same database and data folder, with its own recording Tailscale.
fn next_pdtd(env: &Env, fake: &Arc<RecordingTailscale>) -> (AppState, axum::Router) {
    let mut next = common::app_state(env.state.store.clone(), env._tmp.path());
    next.tailscale = fake.clone();
    (next.clone(), router(next, None))
}

/// PDT-355: when the run a previous pdtd of this instance mapped moves to another port on resume, its old port's
/// mapping is removed: the store says this instance made it.
#[tokio::test]
async fn a_resumed_run_that_moves_port_unmaps_the_port_this_instance_mapped() {
    let mut env = setup().await;
    let (id, old) = exit_with_a_mapped_web_run(&mut env, &recording()).await;
    let _squatter = wait_until("the old run's server to let go of its port", async || {
        std::net::TcpListener::bind(("127.0.0.1", old))
    })
    .await;
    let fake = recording();
    let (next, app) = next_pdtd(&env, &fake);
    pdt_api::apply_remote_access(&next).await;
    assert_eq!(pdt_api::resume_runs(&next).await, 1);
    let (_, r) = call(&app, "GET", &format!("/api/runs/{id}"), None).await;
    let new = r["port"].as_u64().unwrap() as u16;
    assert_ne!(new, old, "{r}");
    let calls = fake.calls();
    assert!(calls.contains(&format!("serve --https={old} off")), "{calls:?}");
    call(&app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&app, &id, &["stopped"]).await;
    next.ptys.shutdown().await;
}

/// PDT-355: a run left active whose row is gone by the next start loses its mapping, and the port is no longer
/// recorded: turning remote access off afterwards removes only pdtd's own mapping.
#[tokio::test]
async fn a_mapped_run_that_does_not_come_back_is_unmapped_after_resume() {
    let mut env = setup().await;
    let (id, port) = exit_with_a_mapped_web_run(&mut env, &recording()).await;
    env.state.store.delete_run(&id).await.unwrap();
    let fake = recording();
    let (next, app) = next_pdtd(&env, &fake);
    pdt_api::apply_remote_access(&next).await;
    assert_eq!(pdt_api::resume_runs(&next).await, 0);
    let (s, v) = call(&app, "PUT", "/api/host/settings", Some(json!({"remoteAccess": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let offs: Vec<String> = fake.calls().into_iter().filter(|c| c.ends_with(" off")).collect();
    assert_eq!(offs, [format!("serve --https={port} off"), "serve --https=443 off".to_string()]);
    next.ptys.shutdown().await;
}

/// Turning remote access on maps the running web runs to pdtd, which lets only the owner through to them, and gives
/// them tailnet links; turning it off removes those mappings and routes and gives back loopback links.
#[tokio::test]
async fn toggling_remote_access_updates_running_web_runs() {
    let mut env = setup().await;
    let fake = recording();
    env.state.tailscale = fake.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    env.state.listen_port = listener.local_addr().unwrap().port();
    let pdtd = env.state.listen_port;
    env.app = router(env.state.clone(), None);
    let served = pdt_api::with_run_routes(env.app.clone(), env.state.clone());
    tokio::spawn(async move { axum::serve(listener, served).await });
    let (_, r) = start(&env, json!({"name": "web", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    let r = wait_state(&env.app, &id, &["ready"]).await;
    let port = r["port"].as_u64().unwrap();
    assert_eq!(r["url"], format!("http://127.0.0.1:{port}/"));
    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    mapped_to_pdtd(&fake.calls(), port as u16, pdtd);
    let host = format!("box.t.ts.net:{port}");
    let owner = http_get_as(pdtd, &host, "me@example.com").await;
    assert!(owner.contains(" 200 ") && owner.ends_with("main"), "{owner}");
    let other = http_get_as(pdtd, &host, "eve@example.com").await;
    assert!(other.contains(" 403 "), "{other}");
    let (_, r) = call(&env.app, "GET", &format!("/api/runs/{id}"), None).await;
    assert_eq!(r["url"], format!("https://box.t.ts.net:{port}/"));
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(json!({"remoteAccess": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(fake.calls().contains(&format!("serve --https={port} off")), "{:?}", fake.calls());
    let after = http_get_as(pdtd, &host, "me@example.com").await;
    assert!(!after.ends_with("main"), "the run is no longer routed: {after}");
    let (_, r) = call(&env.app, "GET", &format!("/api/runs/{id}"), None).await;
    assert_eq!(r["url"], format!("http://127.0.0.1:{port}/"));
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, &id, &["stopped"]).await;
    env.state.ptys.shutdown().await;
}

/// PDT-658: applying remote access while the tailscale CLI is slow does not hold up a run start: the commands run
/// without the settings lock, which applying takes only to commit.
#[tokio::test]
async fn a_slow_tailscale_does_not_hold_up_a_run_start() {
    let mut env = setup().await;
    let fake = recording();
    env.state.tailscale = fake.clone();
    env.app = router(env.state.clone(), None);
    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let seen = fake.status_calls();
    // Well short of the CLI's timeout, well past what a run start takes on a loaded CI runner.
    fake.set_delay(Duration::from_secs(5));
    let st = env.state.clone();
    let apply = tokio::spawn(async move { pdt_api::apply_remote_access(&st).await });
    wait_until("the apply's `tailscale status`", async || fake.status_calls() > seen).await;
    let started = std::time::Instant::now();
    let (s, r) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    assert!(started.elapsed() < Duration::from_secs(4), "the start waited on tailscale: {:?}", started.elapsed());
    assert!(!apply.is_finished(), "the apply was still running tailscale");
    let id = r["id"].as_str().unwrap().to_string();
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, &id, &["stopped"]).await;
    assert!(apply.await.unwrap().active);
    env.state.ptys.shutdown().await;
}

/// Waits until the web server on `port` answers with a body ending
/// in `want`; on failure says what it last answered and where the run `id` is.
async fn wait_body(app: &axum::Router, id: &str, port: u16, want: &str) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let get = async || -> std::io::Result<String> {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        s.write_all(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n").await?;
        let mut buf = String::new();
        s.read_to_string(&mut buf).await?;
        Ok(buf)
    };
    wait_until(&format!("port {port} to answer {want}"), async || {
        let last = match tokio::time::timeout(Duration::from_secs(2), get()).await {
            Ok(Ok(body)) if body.ends_with(want) => return Ok(()),
            Ok(Ok(body)) => body,
            Ok(Err(e)) => e.to_string(),
            Err(_) => "no answer within 2 s".into(),
        };
        let (_, r) = call(app, "GET", &format!("/api/runs/{id}"), None).await;
        Err(format!("{last:?}; the run: {r}"))
    })
    .await;
}

/// Final review #9: a web run whose definition uses `$PDT_RUN_HOST` (a dev PDT's allowlist) restarts on its port when
/// remote access changes the host; a run that does not use it keeps running untouched.
#[tokio::test]
async fn runs_that_use_the_run_host_restart_when_remote_access_changes_it() {
    let mut env = setup().await;
    env.state.tailscale = recording();
    env.app = router(env.state.clone(), None);
    let (_, r) = start(&env, json!({"name": "webhost", "kind": "run"})).await;
    let host_run = r["id"].as_str().unwrap().to_string();
    let (_, r) = start(&env, json!({"name": "web", "kind": "run"})).await;
    let plain_run = r["id"].as_str().unwrap().to_string();
    let r = wait_state(&env.app, &host_run, &["ready"]).await;
    let port = r["port"].as_u64().unwrap() as u16;
    let plain = wait_state(&env.app, &plain_run, &["ready"]).await;
    wait_body(&env.app, &host_run, port, "127.0.0.1").await;
    let setup_txt = PathBuf::from(plain["dataDir"].as_str().unwrap()).join("setup.txt");
    std::fs::remove_file(&setup_txt).unwrap();

    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    wait_body(&env.app, &host_run, port, "box.t.ts.net").await;
    let r = wait_state(&env.app, &host_run, &["ready"]).await;
    assert_eq!(
        (r["port"].as_u64(), r["url"].as_str()),
        (Some(port as u64), Some(format!("https://box.t.ts.net:{port}/").as_str()))
    );

    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(json!({"remoteAccess": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    wait_body(&env.app, &host_run, port, "127.0.0.1").await;
    let r = wait_state(&env.app, &host_run, &["ready"]).await;
    assert_eq!(r["url"], format!("http://127.0.0.1:{port}/"));

    let (_, p) = call(&env.app, "GET", &format!("/api/runs/{plain_run}"), None).await;
    assert_eq!(p["state"], "ready", "{p}");
    assert!(!setup_txt.exists(), "the run that does not use the host was not restarted");
    for id in [&host_run, &plain_run] {
        call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
        wait_state(&env.app, id, &["stopped"]).await;
    }
    env.state.ptys.shutdown().await;
}

/// A test run that uses `$PDT_RUN_HOST` is not restarted when remote access changes the host: it runs to its end.
#[tokio::test]
async fn test_runs_are_not_restarted_when_remote_access_changes_the_host() {
    let mut env = setup().await;
    env.state.tailscale = recording();
    env.app = router(env.state.clone(), None);
    let starts = env.repo.join("hosttest-starts.txt");
    let (_, r) = start(&env, json!({"name": "hosttest", "kind": "test"})).await;
    let test_run = r["id"].as_str().unwrap().to_string();
    let (_, r) = start(&env, json!({"name": "webhost", "kind": "run"})).await;
    let host_run = r["id"].as_str().unwrap().to_string();
    let port = wait_state(&env.app, &host_run, &["ready"]).await["port"].as_u64().unwrap() as u16;
    wait_until("the test run to start", async || std::fs::read_to_string(&starts).is_ok_and(|t| t.ends_with('\n')))
        .await;
    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // The web run restarting with the new host shows the restarts have happened.
    wait_body(&env.app, &host_run, port, "box.t.ts.net").await;
    still_after("the test run starting again", Duration::from_millis(500), async || {
        std::fs::read_to_string(&starts).unwrap() != "127.0.0.1\n"
    })
    .await;
    let (_, t) = call(&env.app, "GET", &format!("/api/runs/{test_run}"), None).await;
    assert_eq!(t["state"], "running", "{t}");
    for id in [&host_run, &test_run] {
        call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
        wait_state(&env.app, id, &["stopped"]).await;
    }
    env.state.ptys.shutdown().await;
}

/// A run stopped right after remote access changed its host stays stopped: the restart does not start it again.
#[tokio::test]
async fn a_stop_during_a_host_restart_is_kept() {
    let mut env = setup().await;
    env.state.tailscale = recording();
    env.app = router(env.state.clone(), None);
    let (_, r) = start(&env, json!({"name": "webhost", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    wait_state(&env.app, &id, &["ready"]).await;
    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    wait_state(&env.app, &id, &["stopped"]).await;
    still_after("the Stop overridden", Duration::from_secs(2), async || {
        let (_, r) = call(&env.app, "GET", &format!("/api/runs/{id}"), None).await;
        r["state"] != "stopped"
    })
    .await;
    env.state.ptys.shutdown().await;
}

/// A run that cannot start again with the new host (its configuration broke meanwhile) ends failed, saying why.
#[tokio::test]
async fn a_host_restart_that_cannot_start_says_why_on_the_run() {
    let mut env = setup().await;
    env.state.tailscale = recording();
    env.app = router(env.state.clone(), None);
    let (_, r) = start(&env, json!({"name": "webhost", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    wait_state(&env.app, &id, &["ready"]).await;
    std::fs::write(env.repo.join(".pdt").join("project.toml"), "[[run]]\nname = \"webhost\"\n").unwrap();
    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let r = wait_state(&env.app, &id, &["failed"]).await;
    let error = r["error"].as_str().unwrap_or("");
    assert!(error.contains("could not start again") && error.contains("configuration"), "{r}");
    env.state.ptys.shutdown().await;
}

/// Remote access turned on and straight off again leaves a host-dependent run on its loopback link and host.
#[tokio::test]
async fn a_quick_on_off_toggle_leaves_the_loopback_link() {
    let mut env = setup().await;
    env.state.tailscale = recording();
    env.app = router(env.state.clone(), None);
    let (_, r) = start(&env, json!({"name": "webhost", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    let port = wait_state(&env.app, &id, &["ready"]).await["port"].as_u64().unwrap() as u16;
    let on = json!({"remoteAccess": true, "ownerLogin": "me@example.com"});
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(on)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let off_at = now_ms();
    let (s, v) = call(&env.app, "PUT", "/api/host/settings", Some(json!({"remoteAccess": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // A restart always starts the run after the off began (one before it is restarted again), so the run is ready
    // again since then, on loopback with the loopback host. A `ready` from before the toggles is not enough.
    wait_until("the run to be ready after the restarts", async || {
        let (_, r) = call(&env.app, "GET", &format!("/api/runs/{id}"), None).await;
        if r["state"] == "ready" && r["updatedAt"].as_i64().is_some_and(|t| t >= off_at) { Ok(r) } else { Err(r) }
    })
    .await;
    wait_body(&env.app, &id, port, "127.0.0.1").await;
    let (_, r) = call(&env.app, "GET", &format!("/api/runs/{id}"), None).await;
    assert_eq!(
        (r["state"].as_str(), r["url"].as_str()),
        (Some("ready"), Some(format!("http://127.0.0.1:{port}/").as_str()))
    );
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, &id, &["stopped"]).await;
    env.state.ptys.shutdown().await;
}

/// Starts are serialized: two at once, with room for one more run, start exactly one; and two web runs started
/// at once never get the same port.
#[tokio::test]
async fn concurrent_starts_respect_the_limit_and_never_share_a_port() {
    let env = setup().await;
    call(&env.app, "PUT", "/api/host/settings", Some(json!({"maxConcurrentRuns": 2}))).await;
    let (s, v) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let web = json!({"name": "web", "kind": "run"});
    let ((s1, a), (s2, b)) = tokio::join!(start(&env, web.clone()), start(&env, web.clone()));
    let mut codes = [s1, s2];
    codes.sort();
    assert_eq!(codes, [StatusCode::CREATED, StatusCode::CONFLICT], "{a} {b}");
    call(&env.app, "PUT", "/api/host/settings", Some(json!({"maxConcurrentRuns": 8}))).await;
    let ((s3, c), (s4, d)) = tokio::join!(start(&env, web.clone()), start(&env, web.clone()));
    assert_eq!((s3, s4), (StatusCode::CREATED, StatusCode::CREATED), "{c} {d}");
    let ports: std::collections::BTreeSet<_> = [&a, &b, &c, &d].iter().filter_map(|r| r["port"].as_u64()).collect();
    assert_eq!(ports.len(), 3, "three web runs, three ports: {a} {b} {c} {d}");
    env.state.ptys.shutdown().await;
}

/// A stop that does not finish in time leaves the run alone instead of starting another over it.
#[tokio::test]
async fn a_stop_that_times_out_blocks_the_restart() {
    let mut env = setup().await;
    env.state.run_stop_wait = Duration::ZERO;
    env.app = router(env.state.clone(), None);
    call(&env.app, "PUT", "/api/host/settings", Some(json!({"maxConcurrentRuns": 2}))).await;
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (_, r) = start(&env, json!({"name": "idle", "kind": "run"})).await;
        ids.push(r["id"].as_str().unwrap().to_string());
    }
    for id in &ids {
        wait_state(&env.app, id, &["ready"]).await;
    }
    let (s, v) = start(&env, json!({"name": "idle", "kind": "run", "stopRunId": ids[0]})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("run_stopping")), "{v}");
    let (s, v) = call(&env.app, "POST", &format!("/api/runs/{}/restart", ids[1]), None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("run_stopping")), "{v}");
    let (_, runs) = call(&env.app, "GET", &format!("/api/projects/{}/runs", env.pid), None).await;
    assert_eq!(runs.as_array().unwrap().len(), 2, "nothing new was started: {runs}");
    env.state.ptys.shutdown().await;
}

/// A web server that listens only on IPv6 loopback still counts as ready.
#[tokio::test]
async fn readiness_also_probes_ipv6_loopback() {
    let env = setup().await;
    let (_, r) = start(&env, json!({"name": "web6", "kind": "run"})).await;
    let r = wait_state(&env.app, r["id"].as_str().unwrap(), &["ready", "failed"]).await;
    assert_eq!(r["state"], "ready", "{r}");
    env.state.ptys.shutdown().await;
}

/// With remote access off, a web run runs no tailscale command at all (ruling F1).
#[tokio::test]
async fn local_runs_make_no_tailscale_calls() {
    let mut env = setup().await;
    let fake = recording();
    env.state.tailscale = fake.clone();
    env.app = router(env.state.clone(), None);
    let (_, r) = start(&env, json!({"name": "web", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    wait_state(&env.app, &id, &["ready"]).await;
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, &id, &["stopped"]).await;
    assert_eq!((fake.calls(), fake.status_calls()), (Vec::<String>::new(), 0));
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn a_branch_without_a_worktree_gets_one() {
    let env = setup().await;
    git(&env.repo, &["branch", "feature/x"]);
    let (_, branches) = call(&env.app, "GET", &format!("/api/projects/{}/branches", env.pid), None).await;
    assert!(branches.as_array().unwrap().iter().any(|b| b["name"] == "feature/x"), "{branches}");
    let (s, r) = start(&env, json!({"branch": "feature/x", "name": "ok", "kind": "test"})).await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    assert_eq!(r["branch"], "feature/x");
    assert!(r["worktreeId"].is_string());
    let (_, wts) = call(&env.app, "GET", &format!("/api/projects/{}/worktrees", env.pid), None).await;
    assert_eq!(wts.as_array().unwrap().len(), 1);
    wait_state(&env.app, r["id"].as_str().unwrap(), &["passed"]).await;
    let (s, r2) = start(&env, json!({"branch": "feature/x", "name": "bad", "kind": "test"})).await;
    assert_eq!((s, &r2["worktreeId"]), (StatusCode::CREATED, &r["worktreeId"]), "reuses the worktree");
    let (s, r3) = start(&env, json!({"branch": "main", "name": "ok", "kind": "test"})).await;
    assert_eq!((s, &r3["worktreeId"]), (StatusCode::CREATED, &Value::Null), "the main checkout's branch");
}

/// PDT-752: a slow `git worktree add` (here a post-checkout hook that waits for a file) for one run's new branch
/// doesn't hold up another run's start: the worktree is made before the lock every start takes.
#[tokio::test]
async fn a_slow_worktree_does_not_hold_up_another_run_start() {
    let env = setup().await;
    git(&env.repo, &["branch", "feature/slow"]);
    let (entered, gate) = (env._tmp.path().join("hook-entered"), env._tmp.path().join("hook-gate"));
    let slash = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/");
    let hook = env.repo.join(".git").join("hooks").join("post-checkout");
    let script =
        format!("#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.1; done\n", slash(&entered), slash(&gate));
    std::fs::write(&hook, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (app, pid) = (env.app.clone(), env.pid.clone());
    let slow = tokio::spawn(async move {
        let body = json!({"branch": "feature/slow", "name": "idle", "kind": "run"});
        call(&app, "POST", &format!("/api/projects/{pid}/runs"), Some(body)).await
    });
    wait_until("the hook to start", async || entered.exists()).await;
    let other =
        tokio::time::timeout(Duration::from_secs(20), start(&env, json!({"name": "idle2", "kind": "run"}))).await;
    // Open the gate either way, so a failing test doesn't leave the hook waiting.
    std::fs::write(&gate, "").unwrap();
    let (s, r) = other.expect("the start waited for the other run's worktree");
    assert_eq!(s, StatusCode::CREATED, "{r}");
    let (s, slow) = slow.await.unwrap();
    assert_eq!(s, StatusCode::CREATED, "{slow}");
    assert_eq!(slow["branch"], "feature/slow");
    for id in [&r["id"], &slow["id"]] {
        let id = id.as_str().unwrap();
        call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
        wait_state(&env.app, id, &["stopped"]).await;
    }
    env.state.ptys.shutdown().await;
}

/// Starting a run that already ran in the same checkout and has finished restarts it in its tab (PDT-160); a run
/// still going, another checkout or another name gets a run of its own.
#[tokio::test]
async fn starting_a_finished_run_again_reuses_it_and_its_tab() {
    let env = setup().await;
    let (s, first) = start(&env, json!({"name": "ok", "kind": "test"})).await;
    assert_eq!(s, StatusCode::CREATED, "{first}");
    let id = first["id"].as_str().unwrap().to_string();
    wait_state(&env.app, &id, &["passed"]).await;
    let (s, again) = start(&env, json!({"name": "ok", "kind": "test"})).await;
    assert_eq!((s, again["id"].as_str()), (StatusCode::OK, Some(id.as_str())), "{again}");
    wait_state(&env.app, &id, &["passed"]).await;
    let (_, list) = call(&env.app, "GET", "/api/workspaces", None).await;
    let tabs: Vec<&Value> = list[0]["tabs"].as_array().unwrap().iter().collect();
    assert_eq!(tabs.len(), 1, "one tab: {list}");
    assert_eq!(tabs[0]["runId"], id.as_str());

    let (_, idle) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    wait_state(&env.app, idle["id"].as_str().unwrap(), &["running", "ready"]).await;
    let (s, other) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "a run still going is not restarted: {other}");
    assert_ne!(other["id"], idle["id"]);
    git(&env.repo, &["branch", "feature/y"]);
    let (s, there) = start(&env, json!({"branch": "feature/y", "name": "ok", "kind": "test"})).await;
    assert_eq!(s, StatusCode::CREATED, "another checkout: {there}");
    assert_ne!(there["id"], id.as_str());
    let (_, runs) = call(&env.app, "GET", &format!("/api/projects/{}/runs", env.pid), None).await;
    assert_eq!(runs.as_array().unwrap().len(), 4, "{runs}");
    wait_state(&env.app, there["id"].as_str().unwrap(), &["passed"]).await;
    env.state.ptys.shutdown().await;
}

/// A run started for an attempt's worktree or branch opens in the attempt's workspace, and finishing the ticket
/// removes every run of the attempt, in any state: by worktree, branch or tab (PDT-160).
#[tokio::test]
async fn an_attempts_runs_open_in_its_workspace_and_go_when_it_finishes() {
    let env = setup().await;
    let (s, t) =
        call(&env.app, "POST", &format!("/api/projects/{}/tickets", env.pid), Some(json!({"title": "Runs"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let ticket = t["id"].as_str().unwrap().to_string();
    let (s, st) = call(
        &env.app,
        "POST",
        &format!("/api/tickets/{ticket}/start"),
        Some(json!({"agent": "claude", "noSession": true, "newWorkspace": true})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{st}");
    let (wt, branch) = (st["attempt"]["worktreeId"].clone(), st["attempt"]["branch"].as_str().unwrap().to_string());
    let mine = st["attempt"]["workspaceId"].as_str().unwrap().to_string();

    let (_, ok) = start(&env, json!({"name": "ok", "kind": "test", "worktreeId": wt})).await;
    let (_, bad) = start(&env, json!({"name": "bad", "kind": "test", "branch": branch})).await;
    assert_eq!(bad["worktreeId"], wt, "a run by branch records the attempt's worktree: {bad}");
    let (_, idle) = start(&env, json!({"name": "idle", "kind": "run", "worktreeId": wt})).await;
    let (_, main_run) = start(&env, json!({"name": "ok", "kind": "test"})).await;
    let (_, list) = call(&env.app, "GET", "/api/workspaces", None).await;
    let ws_of = |id: &Value| -> String {
        let w =
            list.as_array().unwrap().iter().find(|w| w["tabs"].as_array().unwrap().iter().any(|t| t["runId"] == *id));
        w.expect("the run has a tab")["id"].as_str().unwrap().to_string()
    };
    for r in [&ok, &bad, &idle] {
        assert_eq!(ws_of(&r["id"]), mine, "in the attempt's workspace: {r}");
    }
    assert_ne!(ws_of(&main_run["id"]), mine, "the main checkout's run is not the attempt's");

    // A run on the branch with no worktree recorded (left by an older version), finished.
    let mut stray = pdt_core::run::Run {
        id: "stray".into(),
        project_id: env.pid.clone(),
        worktree_id: None,
        branch: branch.clone(),
        name: "web".into(),
        kind: pdt_core::run::RunKind::Run,
        state: pdt_core::run::RunState::Stopped,
        port: None,
        url: None,
        data_dir: None,
        cwd: env.repo.to_string_lossy().into_owned(),
        exit_code: None,
        error: None,
        detached: false,
        process: None,
        instance: None,
        created_at: 1,
        updated_at: 1,
    };
    env.state.store.insert_run(&stray).await.unwrap();
    stray.id = "stray-tab".into();
    stray.branch = "elsewhere".into();
    env.state.store.insert_run(&stray).await.unwrap();
    let (s, v) =
        call(&env.app, "POST", &format!("/api/workspaces/{mine}/tabs"), Some(json!({"runId": "stray-tab"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    wait_state(&env.app, ok["id"].as_str().unwrap(), &["passed"]).await;
    wait_state(&env.app, bad["id"].as_str().unwrap(), &["failed"]).await;
    wait_state(&env.app, idle["id"].as_str().unwrap(), &["running", "ready"]).await;
    wait_state(&env.app, main_run["id"].as_str().unwrap(), &["passed"]).await;
    let finish = format!("/api/tickets/{ticket}/finish");
    let (_, r) = call(&env.app, "POST", &finish, Some(json!({}))).await;
    assert_eq!((r["outcome"].as_str(), r["blocked"]["runs"].as_u64()), (Some("blocked"), Some(1)), "{r}");
    let (_, r) = call(&env.app, "POST", &finish, Some(json!({"stopRunning": true}))).await;
    assert_eq!(r["outcome"], "finished", "{r}");
    for id in [&ok["id"], &bad["id"], &idle["id"], &json!("stray"), &json!("stray-tab")] {
        let (s, _) = call(&env.app, "GET", &format!("/api/runs/{}", id.as_str().unwrap()), None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "run {id} is removed");
    }
    let (s, _) = call(&env.app, "GET", &format!("/api/runs/{}", main_run["id"].as_str().unwrap()), None).await;
    assert_eq!(s, StatusCode::OK, "the main checkout's run stays");
    env.state.ptys.shutdown().await;
}

/// A start that is refused creates no worktree; a branch whose worktree folder another branch already has is a
/// conflict, not a server error.
#[tokio::test]
async fn refused_starts_leave_no_worktree_behind() {
    let env = setup().await;
    for b in ["feature/z", "feature/x", "feature-x"] {
        git(&env.repo, &["branch", b]);
    }
    let worktrees = || async {
        let (_, wts) = call(&env.app, "GET", &format!("/api/projects/{}/worktrees", env.pid), None).await;
        wts.as_array().unwrap().len()
    };
    let (s, v) = start(&env, json!({"branch": "feature/z", "name": "nope", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::NOT_FOUND, Some("unknown_run")), "{v}");
    let (s, v) = start(&env, json!({"branch": "no-such-branch", "name": "idle", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("unknown_ref")), "{v}");
    call(&env.app, "PUT", "/api/host/settings", Some(json!({"maxConcurrentRuns": 1}))).await;
    let (_, first) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    let (s, v) = start(&env, json!({"branch": "feature/z", "name": "idle", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("too_many_runs")), "{v}");
    assert_eq!(worktrees().await, 0);
    assert!(!env.repo.join(".worktrees").join("feature-z").exists());
    call(&env.app, "POST", &format!("/api/runs/{}/stop", first["id"].as_str().unwrap()), None).await;
    let (s, v) = start(&env, json!({"branch": "feature-x", "name": "ok", "kind": "test"})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, v) = start(&env, json!({"branch": "feature/x", "name": "ok", "kind": "test"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("worktree_path_taken")), "{v}");
    assert_eq!(worktrees().await, 1);
    env.state.ptys.shutdown().await;
}

/// The sweep goes by the run's folder and branch, so it also stops a run whose worktree record is gone.
#[tokio::test]
async fn the_sweep_needs_no_worktree_record() {
    let env = setup().await;
    let elsewhere = env._tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let mut run = pdt_core::run::Run {
        id: "orphan".into(),
        project_id: env.pid.clone(),
        worktree_id: None,
        branch: "deleted-branch".into(),
        name: "idle".into(),
        kind: pdt_core::run::RunKind::Run,
        state: pdt_core::run::RunState::Ready,
        port: None,
        url: None,
        data_dir: None,
        cwd: elsewhere.to_string_lossy().into_owned(),
        exit_code: None,
        error: None,
        detached: false,
        process: None,
        instance: None,
        created_at: 1,
        updated_at: 1,
    };
    env.state.store.insert_run(&run).await.unwrap();
    run.id = "missing-folder".into();
    run.branch = "main".into();
    run.cwd = env._tmp.path().join("no-such-folder").to_string_lossy().into_owned();
    env.state.store.insert_run(&run).await.unwrap();
    pdt_api::sweep_gone_runs(&env.state).await;
    for id in ["orphan", "missing-folder"] {
        let r = wait_state(&env.app, id, &["stopped"]).await;
        assert!(r["error"].as_str().unwrap_or("").contains("gone"), "{r}");
    }
}

#[tokio::test]
async fn the_sweep_stops_runs_whose_worktree_is_gone() {
    let env = setup().await;
    git(&env.repo, &["branch", "feature/y"]);
    let (_, kept) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    let (_, gone) = start(&env, json!({"branch": "feature/y", "name": "idle", "kind": "run"})).await;
    let (kept, gone) = (kept["id"].as_str().unwrap().to_string(), gone["id"].as_str().unwrap().to_string());
    wait_state(&env.app, &gone, &["ready"]).await;
    wait_state(&env.app, &kept, &["ready"]).await;
    pdt_api::sweep_gone_runs(&env.state).await;
    let (_, r) = call(&env.app, "GET", &format!("/api/runs/{gone}"), None).await;
    assert_eq!(r["state"], "ready", "nothing is gone yet");
    // The branch ref disappears (git refuses `branch -D` for a checked-out branch, and Windows refuses to delete a
    // folder a process works in, so the ref is removed directly).
    git(&env.repo, &["update-ref", "-d", "refs/heads/feature/y"]);
    pdt_api::sweep_gone_runs(&env.state).await;
    let r = wait_state(&env.app, &gone, &["stopped"]).await;
    assert!(r["error"].as_str().unwrap_or("").contains("gone"), "{r}");
    let (_, r) = call(&env.app, "GET", &format!("/api/runs/{kept}"), None).await;
    assert_eq!(r["state"], "ready", "a main-checkout run is never swept: {r}");
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn run_terminals_are_websockets_per_step() {
    let env = setup().await;
    let (_, r) = start(&env, json!({"name": "ok", "kind": "test"})).await;
    let id = r["id"].as_str().unwrap();
    let (s, v) = call(&env.app, "GET", &format!("/api/runs/{id}/pty/command"), None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("websocket_required")));
    let (s, _) = call(&env.app, "GET", &format!("/api/runs/{id}/pty/nope"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v) = call(&env.app, "GET", "/api/runs/nope/pty/command", None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::NOT_FOUND, Some("unknown_run")));
}

#[tokio::test]
async fn data_reset_and_removal_need_a_stopped_run() {
    let env = setup().await;
    let (_, r) = start(&env, json!({"name": "web", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    let r = wait_state(&env.app, &id, &["ready"]).await;
    let data = PathBuf::from(r["dataDir"].as_str().unwrap());
    let (s, v) = call(&env.app, "POST", &format!("/api/runs/{id}/reset-data"), None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("run_active")));
    let (s, _) = call(&env.app, "DELETE", &format!("/api/runs/{id}"), None).await;
    assert_eq!(s, StatusCode::CONFLICT);
    call(&env.app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    wait_state(&env.app, &id, &["stopped"]).await;
    let (s, _) = call(&env.app, "POST", &format!("/api/runs/{id}/reset-data"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(data.is_dir() && std::fs::read_dir(&data).unwrap().next().is_none(), "emptied, still there");
    let (s, _) = call(&env.app, "DELETE", &format!("/api/runs/{id}"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(&env.app, "GET", &format!("/api/runs/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn closing_a_run_tab_stops_and_removes_the_run() {
    let env = setup().await;
    let (s, r) = start(&env, json!({"name": "idle", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    let id = r["id"].as_str().unwrap();
    wait_state(&env.app, id, &["running", "ready"]).await;
    let (_, list) = call(&env.app, "GET", "/api/workspaces", None).await;
    let tab = list[0]["tabs"].as_array().unwrap().iter().find(|t| t["runId"] == id).unwrap()["id"].clone();
    let (s, v) = call(&env.app, "DELETE", &format!("/api/tabs/{}", tab.as_str().unwrap()), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let (s, _) = call(&env.app, "GET", &format!("/api/runs/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, active) = call(&env.app, "GET", "/api/runs", None).await;
    assert_eq!(active, json!([]));
    env.state.ptys.shutdown().await;
}

/// The Output terminal's replay so far (a followed log for a detached run).
fn output(state: &AppState, id: &str) -> String {
    let att = state.ptys.attach(&format!("run:{id}:command")).expect("the Output terminal exists");
    String::from_utf8_lossy(&att.scrollback).into_owned()
}

async fn wait_output(state: &AppState, id: &str, want: &str) {
    wait_until(&format!("the output of {id} to show {want:?}"), async || {
        state.ptys.attach(&format!("run:{id}:command")).is_ok() && output(state, id).contains(want)
    })
    .await
}

/// PDT-32: a detached run keeps running when pdtd exits, and the next pdtd reattaches to it (its log in the Output
/// terminal, Stop ending every process) instead of starting it again.
#[tokio::test]
async fn a_detached_run_survives_pdtd_and_is_reattached() {
    let env = setup().await;
    let (s, r) = start(&env, json!({"name": "app", "kind": "run"})).await;
    assert_eq!((s, &r["detached"]), (StatusCode::CREATED, &json!(true)), "{r}");
    let id = r["id"].as_str().unwrap().to_string();
    wait_state(&env.app, &id, &["ready"]).await;
    wait_output(&env.state, &id, "app up on main\r\n").await;
    let process = env.state.store.get_run(&id).await.unwrap().unwrap().process.expect("its processes are stored");
    assert!(env.state.ptys.write(&format!("run:{id}:command"), b"x").is_err(), "no input");

    // pdtd exits: its terminals are shut down, the run's row stays active.
    env.state.shutting_down.store(true, std::sync::atomic::Ordering::SeqCst);
    env.state.ptys.shutdown().await;
    still_after("the command dying with pdtd", Duration::from_millis(500), async || {
        !pdt_agents::detached::alive(&process)
    })
    .await;

    // The next pdtd, on the same database and data folder.
    let next = common::app_state(env.state.store.clone(), env._tmp.path());
    let app = router(next.clone(), None);
    assert_eq!(pdt_api::resume_runs(&next).await, 1);
    let r = wait_state(&app, &id, &["ready"]).await;
    assert_eq!(r["detached"], true);
    wait_output(&next, &id, "app up on main").await;
    let after = env.state.store.get_run(&id).await.unwrap().unwrap().process;
    assert_eq!(after.as_deref(), Some(process.as_str()), "reattached, not started again");

    let (s, _) = call(&app, "POST", &format!("/api/runs/{id}/stop"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let r = wait_state(&app, &id, &["stopped"]).await;
    assert!(!pdt_agents::detached::alive(&process), "Stop ends every process: {r}");
    assert!(env.state.store.get_run(&id).await.unwrap().unwrap().process.is_none());
    next.ptys.shutdown().await;
}

/// A detached run whose processes all exited while no pdtd was running is marked stopped, and its log stays
/// readable.
#[tokio::test]
async fn a_detached_run_that_ended_while_pdtd_was_down_is_stopped() {
    let env = setup().await;
    let log = pdt_api::run_log_path(&env.state, "gone");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "last words\n").unwrap();
    let gone = if cfg!(windows) { "job:Local\\pdt-run-no-such-job" } else { "pgid:99999999" };
    let run = pdt_core::run::Run {
        id: "gone".into(),
        project_id: env.pid.clone(),
        worktree_id: None,
        branch: "main".into(),
        name: "app".into(),
        kind: pdt_core::run::RunKind::Run,
        state: pdt_core::run::RunState::Ready,
        port: None,
        url: None,
        data_dir: None,
        cwd: env.repo.to_string_lossy().into_owned(),
        exit_code: None,
        error: None,
        detached: true,
        process: Some(gone.into()),
        instance: None,
        created_at: 1,
        updated_at: 1,
    };
    env.state.store.insert_run(&run).await.unwrap();
    assert_eq!(pdt_api::resume_runs(&env.state).await, 0, "nothing is started again");
    let (_, r) = call(&env.app, "GET", "/api/runs/gone", None).await;
    assert_eq!((r["state"].as_str(), r["exitCode"].as_i64()), (Some("stopped"), None), "{r}");
    assert!(r["error"].as_str().unwrap().contains("while PDT was not running"), "{r}");
    wait_output(&env.state, "gone", "last words\r\n").await;
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn a_detached_run_that_exits_reports_its_code() {
    let env = setup().await;
    let (_, r) = start(&env, json!({"name": "app-exits", "kind": "run"})).await;
    let id = r["id"].as_str().unwrap().to_string();
    let r = wait_state(&env.app, &id, &["failed"]).await;
    assert_eq!(r["exitCode"], 3, "{r}");
    wait_output(&env.state, &id, "bye\r\n").await;
    let exited = wait_until("the command's terminal to exit", async || {
        env.state.ptys.attach(&format!("run:{id}:command")).unwrap().exited
    })
    .await;
    assert_eq!(exited, 3);
    env.state.ptys.shutdown().await;
}
