//! The local forge for remote attempts (PDT-730): an owner (`studio`) whose project has no remote (`forge = "local"`,
//! a `[ci]` command) and a remote instance (`win-box`) on loopback. The remote's checkout is made from the owner's
//! base over the link; a `windows` ticket's branch there comes back to the owner, which opens its change request,
//! runs CI in its worktree there, and merges it into its own base once CI passes; the next attempt there starts
//! from that base.

use crate::common::wait::wait_until;
use crate::common::{self, call, call_as_ui, git};
use crate::remote_attempts::{Instance, instance};
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const CONFIG: &str = "forge = \"local\"\n\n[ci]\ncommand = \"git ls-files --error-unmatch ok.txt\"\n";

fn commit(dir: &Path, file: &str) {
    std::fs::write(dir.join(file), format!("{file}\n")).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
}

fn rev(dir: &Path, rev: &str) -> String {
    let out = std::process::Command::new("git").current_dir(dir).args(["rev-parse", rev]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Env {
    owner: Instance,
    remote: Instance,
    project: String,
    repo: PathBuf,
}

/// The owner's project (no origin, on the local forge, its CI command approved) with `windows` tickets placed on the
/// remote instance, which has no checkout of it yet.
async fn setup() -> Env {
    setup_with(CONFIG).await
}

/// [`setup`] with `config` as the project's `.pdt/project.toml`.
async fn setup_with(config: &str) -> Env {
    let owner = instance("studio", None).await;
    owner.state.link.set_no_join_heartbeat(true);
    let remote = instance("win-box", None).await;
    tokio::spawn(pdt_api::run_local_ci_watch(owner.state.clone()));
    let repo = owner.tmp.path().join("offline");
    common::init_repo(&repo);
    std::fs::create_dir_all(repo.join(".pdt")).unwrap();
    std::fs::write(repo.join(".pdt/project.toml"), config).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "config"]);
    let body = json!({"name": "Offline", "repoPath": repo.to_string_lossy()});
    let (s, p) = call(&owner.app, "POST", "/api/projects", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let project = p["id"].as_str().unwrap().to_string();
    common::approve_commands(&owner.app, &project, None).await;

    let (_, v) = call(&owner.app, "POST", &format!("/api/projects/{project}/remote-instances/pairing"), None).await;
    let code = v["pairing"]["code"].as_str().unwrap().to_string();
    let join = json!({"ownerAddress": owner.url, "code": code, "address": remote.url});
    let (s, v) = call(&remote.app, "POST", "/api/remote-projects", Some(join)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    pdt_api::link::heartbeat_all(&owner.state).await;
    let (_, v) = call(&owner.app, "GET", &format!("/api/projects/{project}/remote-instances"), None).await;
    let instance_id = v["instances"][0]["instanceId"].as_str().unwrap().to_string();
    let rules = json!({"rules": [{"label": "Windows", "instance": instance_id}]});
    let (s, v) = call(&owner.app, "PUT", &format!("/api/projects/{project}/placement"), Some(rules)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    Env { owner, remote, project, repo }
}

/// Starts a `windows` ticket: (ticket, attempt, its worktree there).
async fn start(env: &Env, title: &str) -> (String, String, PathBuf) {
    let body = json!({"title": title, "labels": ["windows"]});
    let (s, t) =
        call_as_ui(&env.owner.app, "POST", &format!("/api/projects/{}/tickets", env.project), Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let ticket = t["id"].as_str().unwrap().to_string();
    let start = json!({"agent": "claude", "noSession": true});
    let (s, started) = call(&env.owner.app, "POST", &format!("/api/tickets/{ticket}/start"), Some(start)).await;
    assert_eq!(s, StatusCode::CREATED, "{started}");
    let attempt = started["attempt"]["id"].as_str().unwrap().to_string();
    let wt = started["attempt"]["worktreeId"].as_str().unwrap();
    let wt = env.owner.state.store.get_worktree(wt).await.unwrap().unwrap();
    assert_eq!(wt.instance.as_ref().map(|i| i.name.as_str()), Some("win-box"));
    let path = PathBuf::from(wt.path);
    assert!(path.starts_with(env.remote.tmp.path()), "{}", path.display());
    (ticket, attempt, path)
}

async fn ticket(env: &Env, id: &str) -> Value {
    call(&env.owner.app, "GET", &format!("/api/tickets/{id}"), None).await.1
}

async fn wait_for(env: &Env, id: &str, done: impl Fn(&Value) -> bool) -> Value {
    wait_until("the ticket", async || {
        let t = ticket(env, id).await;
        if done(&t) { Ok(t) } else { Err(t) }
    })
    .await
}

async fn ci_log(env: &Env, t: &Value) -> String {
    let url = t["attempt"]["pr"]["ci"]["url"].as_str().unwrap();
    let path = url.split_once("/api/").map(|(_, p)| format!("/api/{p}")).unwrap();
    let (s, _, body) = common::call_raw(&env.owner.app, "GET", &path, vec![]).await;
    assert_eq!(s, StatusCode::OK);
    String::from_utf8_lossy(&body).into_owned()
}

/// Another local-forge project on the owner, with a ticket here whose change request passed CI: (its checkout, the
/// ticket, its attempt).
async fn other_project(env: &Env) -> (PathBuf, String, String) {
    let repo = env.owner.tmp.path().join("other");
    common::init_repo(&repo);
    std::fs::create_dir_all(repo.join(".pdt")).unwrap();
    std::fs::write(repo.join(".pdt/project.toml"), CONFIG).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "config"]);
    let body = json!({"name": "Other", "repoPath": repo.to_string_lossy()});
    let (s, p) = call(&env.owner.app, "POST", "/api/projects", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let other = p["id"].as_str().unwrap().to_string();
    common::approve_commands(&env.owner.app, &other, None).await;
    let (s, t) =
        call_as_ui(&env.owner.app, "POST", &format!("/api/projects/{other}/tickets"), Some(json!({"title": "Here"})))
            .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let here = t["id"].as_str().unwrap().to_string();
    let start = json!({"agent": "claude", "noSession": true});
    let (s, started) = call(&env.owner.app, "POST", &format!("/api/tickets/{here}/start"), Some(start)).await;
    assert_eq!(s, StatusCode::CREATED, "{started}");
    let attempt = started["attempt"]["id"].as_str().unwrap().to_string();
    let wt = started["attempt"]["worktreeId"].as_str().unwrap();
    let wt = env.owner.state.store.get_worktree(wt).await.unwrap().unwrap();
    commit(Path::new(&wt.path), "ok.txt");
    pdt_api::refresh_prs(&env.owner.state).await;
    let t = wait_for(env, &here, |t| t["attempt"]["pr"]["ci"]["state"] == "passed").await;
    assert_eq!(t["attempt"]["pr"]["state"], "open", "{t:#}");

    (repo, here, attempt)
}

#[tokio::test]
async fn a_remote_attempt_goes_through_local_ci_there_to_a_merge_here() {
    let env = setup().await;
    // The remote's checkout comes from the owner's base: there is no origin to clone.
    let (id, attempt, worktree) = start(&env, "Ship it").await;
    assert!(worktree.join(".pdt/project.toml").is_file());
    assert_eq!(rev(&worktree, "HEAD"), rev(&env.repo, "main"));
    pdt_api::refresh_prs(&env.owner.state).await;
    assert!(ticket(&env, &id).await["attempt"]["pr"].is_null(), "nothing of its own yet");

    // A commit there without ok.txt: the branch comes here, change request #1 opens, and CI fails there.
    commit(&worktree, "work.txt");
    let branch = ticket(&env, &id).await["attempt"]["branch"].as_str().unwrap().to_string();
    pdt_api::refresh_prs(&env.owner.state).await;
    let t = wait_for(&env, &id, |t| t["attempt"]["pr"]["ci"]["state"] == "failed").await;
    assert_eq!(t["attempt"]["pr"]["number"], 1, "{t:#}");
    assert_eq!(rev(&env.repo, &branch), rev(&worktree, "HEAD"), "the branch is here too");
    let log = ci_log(&env, &t).await;
    assert!(log.contains("$ git ls-files --error-unmatch ok.txt") && log.contains("on win-box"), "{log}");
    assert!(log.contains("did not match any file") && log.contains("exited with 1"), "{log}");

    // Set to merge, the fix passes CI there and merges here: the owner's main is the branch's head.
    let (s, r) =
        call(&env.owner.app, "POST", &format!("/api/attempts/{attempt}/merge"), Some(json!({"by": "user"}))).await;
    assert_eq!((s, r["outcome"].as_str()), (StatusCode::OK, Some("queued")), "{r}");
    commit(&worktree, "ok.txt");
    let head = rev(&worktree, "HEAD");

    // While win-box can't be reached, the branch stays as last brought here: no CI, no merge.
    env.owner.state.link.set_offline(true);
    let before = rev(&env.repo, &branch);
    pdt_api::refresh_prs(&env.owner.state).await;
    let t = ticket(&env, &id).await;
    assert_eq!(
        (t["attempt"]["state"].as_str(), t["attempt"]["pr"]["ci"]["state"].as_str()),
        (Some("active"), Some("failed")),
        "{t:#}"
    );
    assert_eq!(rev(&env.repo, &branch), before);
    env.owner.state.link.set_offline(false);

    pdt_api::refresh_prs(&env.owner.state).await;
    let t = wait_for(&env, &id, |t| t["attempt"]["state"] == "merged").await;
    assert_eq!(t["attempt"]["pr"]["state"], "merged", "{t:#}");
    assert_eq!(rev(&env.repo, "main"), head);
    assert!(env.repo.join("ok.txt").is_file(), "the owner's checkout of main moved too");

    // The next attempt there starts from the merged base.
    let (_, _, next) = start(&env, "Next").await;
    assert_eq!(rev(&next, "HEAD"), head);
    assert!(next.join("ok.txt").is_file());
}

#[tokio::test]
async fn a_stalled_remote_holds_up_only_its_own_branch() {
    let env = setup().await;
    let (_, _, worktree) = start(&env, "Over there").await;
    commit(&worktree, "work.txt");

    // Another local-forge project here, with a change request of its own.
    let (repo, here, attempt) = other_project(&env).await;

    // win-box takes the connection and never answers: the remote attempt's read waits on it.
    env.owner.state.link.set_latency(std::time::Duration::from_secs(3600));
    let git_calls = env.owner.state.link.calls_to("/api/link/exec/git");
    let st = env.owner.state.clone();
    let stalled = tokio::spawn(async move { pdt_api::refresh_prs(&st).await });
    wait_until("the remote branch's read", async || {
        let n = env.owner.state.link.calls_to("/api/link/exec/git");
        if n > git_calls { Ok(()) } else { Err(n) }
    })
    .await;

    // The other project's change request still merges.
    merges(&env, &repo, &here, &attempt).await;
    assert!(!stalled.is_finished());
    stalled.abort();
}

/// [`other_project`]'s change request is set to merge and merges, without waiting on anything stalled.
async fn merges(env: &Env, repo: &Path, here: &str, attempt: &str) {
    let path = format!("/api/attempts/{attempt}/merge");
    let merge = call(&env.owner.app, "POST", &path, Some(json!({"by": "user"})));
    let (s, r) = tokio::time::timeout(std::time::Duration::from_secs(30), merge)
        .await
        .expect("the merge waited on the stalled remote");
    assert_eq!(s, StatusCode::OK, "{r}");
    let t = wait_for(env, here, |t| t["attempt"]["state"] == "merged").await;
    assert_eq!(t["attempt"]["pr"]["state"], "merged", "{t:#}");
    assert!(repo.join("ok.txt").is_file());
}

/// PDT-811: a refused push's catching up merges the base into the branch on its instance, which may hang; every
/// local-forge project's change requests go on meanwhile.
#[tokio::test]
async fn a_stalled_remote_while_a_refused_push_catches_up_holds_up_only_its_own_branch() {
    // `[push]` to a bare remote that isn't `origin`, so win-box's checkout still comes from the owner over the link.
    let config = format!("{CONFIG}\n[push]\nremote = \"upstream\"\n");
    let env = setup_with(&config).await;
    let bare = env.owner.tmp.path().join("upstream.git");
    git(env.owner.tmp.path(), &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
    git(&env.repo, &["remote", "add", "upstream", bare.to_str().unwrap()]);
    git(&env.repo, &["push", "-q", "upstream", "main"]);
    let (id, there, worktree) = start(&env, "Over there").await;
    commit(&worktree, "ok.txt");
    pdt_api::refresh_prs(&env.owner.state).await;
    wait_for(&env, &id, |t| t["attempt"]["pr"]["ci"]["state"] == "passed").await;
    let (repo, here, attempt) = other_project(&env).await;

    // Someone else pushes to the remote's main, so the merge's push is refused.
    let elsewhere = env.owner.tmp.path().join("elsewhere");
    git(env.owner.tmp.path(), &["clone", "-q", bare.to_str().unwrap(), elsewhere.to_str().unwrap()]);
    commit(&elsewhere, "theirs.txt");
    git(&elsewhere, &["push", "-q", "origin", "main"]);

    // Catching up, win-box asks the owner for its base and never hears back: the merge there waits on it.
    let base_calls = env.remote.state.link.calls_to("/api/link/exec/git/base");
    env.remote.state.link.set_latency(std::time::Duration::from_secs(3600));
    let (app, path) = (env.owner.app.clone(), format!("/api/attempts/{there}/merge"));
    let stalled = tokio::spawn(async move { call(&app, "POST", &path, Some(json!({"by": "user"}))).await });
    wait_until("catching up on win-box", async || {
        let n = env.remote.state.link.calls_to("/api/link/exec/git/base");
        if n > base_calls { Ok(()) } else { Err(n) }
    })
    .await;
    assert_eq!(rev(&env.repo, "main"), rev(&elsewhere, "HEAD"), "the local main caught up first");

    // The other project's change request still merges.
    merges(&env, &repo, &here, &attempt).await;
    assert_eq!(ticket(&env, &id).await["attempt"]["state"], "active");
    stalled.abort();
}

/// PDT-1028: a Stop of CI on win-box that can't reach it is kept in the store, and sent again after a restart here
/// until win-box has it; one whose instance is gone, or whose time is up, is forgotten.
#[tokio::test]
async fn a_stop_of_remote_ci_that_cant_be_delivered_is_sent_again_after_a_restart() {
    let hang =
        format!("forge = \"local\"\n\n[ci]\ncommand = '\"{}\" sleep 600000'\n", env!("CARGO_BIN_EXE_fake-command"));
    let env = setup_with(&hang).await;
    let (id, _, worktree) = start(&env, "Long CI").await;
    commit(&worktree, "work.txt");
    pdt_api::refresh_prs(&env.owner.state).await;
    let t = wait_for(&env, &id, |t| t["attempt"]["pr"]["ci"]["state"] == "running").await;
    let url = t["attempt"]["pr"]["ci"]["url"].as_str().unwrap();
    let run: i64 = url.trim_end_matches("/log").rsplit('/').next().unwrap().parse().unwrap();
    // The run reads running before it is sent to win-box: taking the link down first would fail its start, and leave no
    // stop to send (a slow runner).
    wait_until("the run sent to win-box", async || {
        let n = env.owner.state.link.calls_to("/api/link/exec/run/start");
        if n > 0 { Ok(()) } else { Err(n) }
    })
    .await;

    // win-box can't be reached: the run stops here, and its stop waits in the store.
    let store = &env.owner.state.store;
    let pending = async || store.host_keys_with_prefix("exec.ci_stop.").await.unwrap();
    env.owner.state.link.set_offline(true);
    let (s, r) = call(&env.owner.app, "POST", &format!("/api/local-ci/runs/{run}/stop"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{r}");
    // (The change request isn't read again while win-box can't be reached: its CI state is checked once it's back.)
    let keys = wait_until("the stop kept", async || {
        let keys = pending().await;
        if keys.is_empty() { Err(keys) } else { Ok(keys) }
    })
    .await;
    assert_eq!(keys.len(), 1, "{keys:?}");

    // Beside it, what a previous run left that can't be sent: an instance that's gone, a stop whose time is up.
    let now = pdt_core::now_ms();
    let link = env.owner.state.store.list_remote_instances(None).await.unwrap()[0].link_id.clone();
    for (key, value) in [
        ("exec.ci_stop.gone.1", json!({"linkId": "gone", "id": 1, "until": now + 60_000})),
        ("exec.ci_stop.late.2", json!({"linkId": link, "id": 2, "until": now - 1})),
    ] {
        store.put_host_value(key, &value).await.unwrap();
    }

    // After a restart, with win-box back, the stop is sent at once and forgotten once it answers.
    env.owner.state.link.set_offline(false);
    let stops = env.owner.state.link.calls_to("/api/link/exec/run/stop");
    pdt_api::exec::resume_pollers(&env.owner.state).await;
    wait_until("the stop delivered", async || {
        let keys = pending().await;
        if keys.is_empty() { Ok(()) } else { Err(keys) }
    })
    .await;
    assert!(env.owner.state.link.calls_to("/api/link/exec/run/stop") > stops, "sent");
    pdt_api::refresh_prs(&env.owner.state).await;
    wait_for(&env, &id, |t| t["attempt"]["pr"]["ci"]["state"] == "failed").await;
}
