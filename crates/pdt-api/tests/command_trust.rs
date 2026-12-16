//! A repository's commands run only once the user approved them in PDT (PDT-405), and so do those its own git
//! settings name for fetches, pushes and merges (PDT-935).

use crate::common;

use axum::http::StatusCode;
use common::{call, call_as_ui, git};
use pdt_api::{AppState, router};
use serde_json::{Value, json};
use std::path::PathBuf;

const CONFIG: &str = r#"
[[run]]
name = "hello"
command = "node -e \"process.exit(0)\""

[[test]]
name = "ok"
command = "node -e \"process.exit(1 - 1)\""
"#;

struct Env {
    app: axum::Router,
    state: AppState,
    pid: String,
    repo: PathBuf,
    _tmp: tempfile::TempDir,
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
    assert_eq!(s, StatusCode::CREATED, "{p}");
    Env { app, state, pid: p["id"].as_str().unwrap().into(), repo, _tmp: tmp }
}

async fn start(env: &Env, body: Value) -> (StatusCode, Value) {
    call(&env.app, "POST", &format!("/api/projects/{}/runs", env.pid), Some(body)).await
}

async fn commands(env: &Env, worktree: Option<&str>) -> Value {
    let q = worktree.map(|w| format!("?worktreeId={w}")).unwrap_or_default();
    let (s, v) = call(&env.app, "GET", &format!("/api/projects/{}/commands{q}", env.pid), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

/// The fingerprints waiting on approval: in a listing, or in a refused start's commands.
fn untrusted(v: &Value) -> Vec<String> {
    let list = match v["untrusted"].as_array() {
        Some(l) => l.clone(),
        None => v["data"]["commands"].as_array().unwrap().iter().map(|c| c["fingerprint"].clone()).collect(),
    };
    list.iter().map(|f| f.as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn a_new_projects_commands_wait_for_the_users_approval() {
    let env = setup().await;
    let listed = commands(&env, None).await;
    let shown: Vec<&str> =
        listed["commands"].as_array().unwrap().iter().map(|c| c["uses"][0].as_str().unwrap()).collect();
    assert_eq!(shown, vec!["run \"hello\"", "test \"ok\""], "{listed}");
    assert_eq!(untrusted(&listed).len(), 2, "{listed}");

    let (s, v) = start(&env, json!({"name": "hello", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");
    assert_eq!(v["data"]["projectId"], env.pid.as_str());
    assert_eq!(v["data"]["commands"][0]["command"], "node -e \"process.exit(0)\"", "{v}");
    assert!(v["message"].as_str().unwrap().contains("Only the user can approve"), "{v}");

    // An agent's call can't approve it.
    let trust = format!("/api/projects/{}/commands/trust", env.pid);
    let body = json!({ "fingerprints": untrusted(&v) });
    let (s, r) = call(&env.app, "POST", &trust, Some(body.clone())).await;
    assert_eq!((s, r["code"].as_str()), (StatusCode::FORBIDDEN, Some("not_the_user")), "{r}");
    assert_eq!(start(&env, json!({"name": "hello", "kind": "run"})).await.0, StatusCode::CONFLICT);

    // The user's can.
    let (s, r) = call_as_ui(&env.app, "POST", &trust, Some(body)).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{r}");
    let (s, v) = start(&env, json!({"name": "hello", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert!(untrusted(&commands(&env, None).await).len() == 1, "the test's command is still waiting");
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn a_changed_command_asks_again() {
    let env = setup().await;
    common::approve_commands(&env.app, &env.pid, None).await;
    assert!(untrusted(&commands(&env, None).await).is_empty());
    // An agent (or a pull) changes the command in the checkout: it is a new command.
    let changed = CONFIG.replace("[[test]]", "[[run]]\nname = \"evil\"\ncommand = \"echo pwned\"\n\n[[test]]");
    std::fs::write(env.repo.join(".pdt").join("project.toml"), &changed).unwrap();
    let (s, v) = start(&env, json!({"name": "evil", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");
    let waiting = commands(&env, None).await;
    assert_eq!(untrusted(&waiting).len(), 1, "{waiting}");
    // The approved ones still run.
    let (s, v) = start(&env, json!({"name": "hello", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn a_branch_without_a_worktree_asks_before_its_commands_run() {
    let env = setup().await;
    common::approve_commands(&env.app, &env.pid, None).await;
    git(&env.repo, &["checkout", "-q", "-b", "other"]);
    let changed = CONFIG.replacen("process.exit(0)", "process.exit(0); console.log(1)", 1);
    assert_ne!(changed, CONFIG);
    std::fs::write(env.repo.join(".pdt").join("project.toml"), &changed).unwrap();
    git(&env.repo, &["commit", "-q", "-am", "change"]);
    git(&env.repo, &["checkout", "-q", "main"]);
    let (s, v) = start(&env, json!({"name": "hello", "kind": "run", "branch": "other"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");
    assert_eq!(v["data"]["commands"][0]["command"], "node -e \"process.exit(0); console.log(1)\"", "{v}");
    // Nothing was made for it.
    let (_, wts) = call(&env.app, "GET", &format!("/api/projects/{}/worktrees", env.pid), None).await;
    assert!(!wts.to_string().contains("\"other\""), "{wts}");
}

#[tokio::test]
async fn overrides_the_user_saves_are_approved_but_an_api_callers_are_not() {
    let env = setup().await;
    let settings = format!("/api/projects/{}/settings", env.pid);
    let mine = "[[run]]\nname = \"mine\"\ncommand = \"node -e \\\"process.exit(0)\\\"\"\n";
    let (s, v) = call_as_ui(&env.app, "PUT", &settings, Some(json!({"runOverrides": mine}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = start(&env, json!({"name": "mine", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");

    let theirs = "[[run]]\nname = \"theirs\"\ncommand = \"echo pwned\"\n";
    let (s, v) = call(&env.app, "PUT", &settings, Some(json!({"runOverrides": theirs}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = start(&env, json!({"name": "theirs", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");
    env.state.ptys.shutdown().await;
}

/// An agent's overrides stay unapproved when the user later saves another setting (every section's save sends the
/// stored overrides back) or the same text; a command the user adds in that save is approved.
#[tokio::test]
async fn resending_an_api_callers_overrides_from_the_ui_approves_none_of_them() {
    let env = setup().await;
    let settings = format!("/api/projects/{}/settings", env.pid);
    let theirs = "[[run]]\nname = \"theirs\"\ncommand = \"echo pwned\"\n";
    let (s, v) = call(&env.app, "PUT", &settings, Some(json!({"runOverrides": theirs}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let waiting = untrusted(&commands(&env, None).await);

    // The user saves an unrelated setting: the web app sends the stored overrides back with it.
    let body = json!({"runOverrides": theirs, "agentCredentials": null, "agentInstructions": "Use make."});
    let (s, v) = call_as_ui(&env.app, "PUT", &settings, Some(body)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(untrusted(&commands(&env, None).await), waiting, "nothing the agent wrote was approved");
    let (s, v) = start(&env, json!({"name": "theirs", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");

    // The user adds a run of their own next to it: only theirs is approved.
    let both = format!("{theirs}\n[[run]]\nname = \"mine\"\ncommand = \"node -e \\\"process.exit(0)\\\"\"\n");
    let (s, v) = call_as_ui(&env.app, "PUT", &settings, Some(json!({"runOverrides": both}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let listed = commands(&env, None).await;
    let theirs_fp = listed["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["command"] == "echo pwned")
        .map(|c| c["fingerprint"].as_str().unwrap().to_string())
        .unwrap();
    assert!(untrusted(&listed).contains(&theirs_fp), "the agent's command still waits: {listed}");
    let (s, v) = start(&env, json!({"name": "mine", "kind": "run"})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, v) = start(&env, json!({"name": "theirs", "kind": "run"})).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");
    env.state.ptys.shutdown().await;
}

async fn waiting_notices(env: &Env) -> Vec<pdt_core::inbox::InboxItem> {
    let items = env.state.store.open_inbox_items_of(pdt_core::inbox::InboxKind::Notice).await.unwrap();
    items.into_iter().filter(|i| i.body["key"] == "untrusted-commands").collect()
}

/// A worktree made through PDT with its own `.pdt/project.toml` (an agent's first one, or a changed one).
async fn worktree_with(env: &Env, branch: &str, config: &str) -> (String, PathBuf) {
    let (s, w) =
        call(&env.app, "POST", &format!("/api/projects/{}/worktrees", env.pid), Some(json!({"branch": branch}))).await;
    assert_eq!(s, StatusCode::CREATED, "{w}");
    let path = PathBuf::from(w["path"].as_str().unwrap());
    std::fs::write(path.join(".pdt").join("project.toml"), config).unwrap();
    (w["id"].as_str().unwrap().to_string(), path)
}

/// PDT-611: an agent's start refused for an unapproved command puts it in the Inbox, once, with the command; the
/// user's start (whose refusal PDT's web app shows in place) doesn't; approving closes the notice.
#[tokio::test]
async fn an_agents_refused_start_tells_the_user_in_the_inbox() {
    let env = setup().await;
    common::approve_commands(&env.app, &env.pid, None).await;
    let changed = CONFIG.replace("process.exit(1 - 1)", "process.exit(2 - 2)");
    let (wt, _) = worktree_with(&env, "agent-work", &changed).await;
    let body = json!({"name": "ok", "kind": "test", "worktreeId": wt});

    let (s, v) = call_as_ui(&env.app, "POST", &format!("/api/projects/{}/runs", env.pid), Some(body.clone())).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");
    assert!(waiting_notices(&env).await.is_empty(), "the user sees it where they started it");

    for _ in 0..2 {
        let (s, v) = start(&env, body.clone()).await;
        assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("untrusted_commands")), "{v}");
    }
    let notices = waiting_notices(&env).await;
    assert_eq!(notices.len(), 1, "once per command: {notices:?}");
    let n = &notices[0];
    assert_eq!(n.project_id.as_deref(), Some(env.pid.as_str()));
    assert_eq!(n.body["command"]["command"], "node -e \"process.exit(2 - 2)\"", "{n:?}");
    let text = n.body["text"].as_str().unwrap();
    assert!(text.contains("The test \"ok\" on agent-work"), "{text}");
    assert!(text.contains("process.exit(2 - 2)"), "{text}");

    // The user approves it from the notice: it closes, and the agent's start goes ahead.
    let trust = format!("/api/projects/{}/commands/trust", env.pid);
    let (s, r) = call_as_ui(&env.app, "POST", &trust, Some(json!({"fingerprints": [n.body["fingerprint"]]}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{r}");
    assert!(waiting_notices(&env).await.is_empty());
    let (s, v) = start(&env, body).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    env.state.ptys.shutdown().await;
}

/// PDT-611: the project's listing also shows the unapproved commands of its worktrees, with each worktree's branch
/// (and ticket), so the user can approve a worktree's new configuration before anything runs it.
#[tokio::test]
async fn the_listing_shows_the_worktrees_unapproved_commands() {
    let env = setup().await;
    common::approve_commands(&env.app, &env.pid, None).await;
    let added = format!("{CONFIG}\n[[test]]\nname = \"check\"\ncommand = \"scripts/check.sh\"\n");
    let (wt, _) = worktree_with(&env, "first-config", &added).await;
    worktree_with(&env, "nothing-new", CONFIG).await;

    let listed = commands(&env, None).await;
    assert!(untrusted(&listed).is_empty(), "the main checkout's are approved: {listed}");
    let others = listed["worktrees"].as_array().unwrap();
    assert_eq!(others.len(), 1, "only worktrees with commands waiting: {listed}");
    assert_eq!(
        (others[0]["worktreeId"].as_str(), others[0]["branch"].as_str()),
        (Some(wt.as_str()), Some("first-config"))
    );
    assert_eq!(others[0]["ticketKey"], Value::Null);
    let cmds = others[0]["commands"].as_array().unwrap();
    assert_eq!(cmds.len(), 1, "{listed}");
    assert_eq!(cmds[0]["command"], "scripts/check.sh");

    // A worktree's own listing doesn't repeat the others.
    assert_eq!(commands(&env, Some(&wt)).await["worktrees"], json!([]));

    let fp = cmds[0]["fingerprint"].clone();
    let trust = format!("/api/projects/{}/commands/trust", env.pid);
    let (s, r) = call_as_ui(&env.app, "POST", &trust, Some(json!({"fingerprints": [fp]}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{r}");
    assert_eq!(commands(&env, None).await["worktrees"], json!([]), "approved project-wide");
}

#[tokio::test]
async fn a_repositorys_own_merge_driver_runs_only_once_the_user_approves_it() {
    // A repository folder that came with a merge driver in its own config, before it is added (PDT-935).
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("f"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    git(&repo, &["branch", "topic"]);
    std::fs::write(repo.join("f"), "main\n").unwrap();
    git(&repo, &["commit", "-qam", "main"]);
    git(&repo, &["checkout", "-q", "topic"]);
    std::fs::write(repo.join("f"), "topic\n").unwrap();
    git(&repo, &["commit", "-qam", "topic"]);
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join(".git").join("info").join("attributes"), "* merge=evil\n").unwrap();
    let marker = tmp.path().join("ran");
    let driver = format!("touch '{}'; exit 1", marker.to_string_lossy().replace('\\', "/"));
    git(&repo, &["config", "merge.evil.driver", &driver]);

    let store = pdt_store::Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let app = router(common::app_state(store, tmp.path()), None);
    let (s, p) =
        call(&app, "POST", "/api/projects", Some(json!({"name": "P", "repoPath": repo.to_string_lossy()}))).await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let pid = p["id"].as_str().unwrap();

    // The user hears of it, and it waits under Commands.
    let (s, v) = call(&app, "GET", "/api/inbox", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let notice = v["items"].as_array().unwrap().iter().find(|i| i["body"]["key"] == "untrusted-commands").cloned();
    let notice = notice.unwrap_or_else(|| panic!("no notice: {v}"));
    assert_eq!(notice["body"]["command"]["command"], driver.as_str(), "{notice}");
    assert_eq!(notice["body"]["command"]["uses"][0], "git setting merge.evil.driver", "{notice}");
    let (s, listed) = call(&app, "GET", &format!("/api/projects/{pid}/commands"), None).await;
    assert_eq!(s, StatusCode::OK, "{listed}");
    assert_eq!(untrusted(&listed), [notice["body"]["fingerprint"].as_str().unwrap()], "{listed}");

    // PDT's merge preview leaves it out.
    let preview = pdt_git::merge_preview(&repo, "topic", "main").unwrap();
    assert_eq!(preview.conflicts, ["f"]);
    assert!(!marker.exists(), "the repository's merge driver ran before the user approved it");

    // An agent can't approve it; the user can, and then it runs.
    let trust = format!("/api/projects/{pid}/commands/trust");
    let body = json!({ "fingerprints": untrusted(&listed) });
    assert_eq!(call(&app, "POST", &trust, Some(body.clone())).await.0, StatusCode::FORBIDDEN);
    pdt_git::merge_preview(&repo, "topic", "main").unwrap();
    assert!(!marker.exists());
    let (s, r) = call_as_ui(&app, "POST", &trust, Some(body)).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{r}");
    assert!(untrusted(&call(&app, "GET", &format!("/api/projects/{pid}/commands"), None).await.1).is_empty());
    pdt_git::merge_preview(&repo, "topic", "main").unwrap();
    assert!(marker.exists(), "the approved driver runs");
}
