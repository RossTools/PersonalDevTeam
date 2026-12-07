use crate::common;

use axum::http::StatusCode;
use common::wait::wait_until;
use common::{call, git};
use pdt_api::{AppState, router};
use pdt_store::Store;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

struct Env {
    app: axum::Router,
    state: AppState,
    repo: PathBuf,
    pid: String,
    tmp: tempfile::TempDir,
}

fn init_repo(repo: &Path) {
    std::fs::create_dir_all(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", "init"]);
}

async fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let state = common::app_state(store, tmp.path());
    let app = router(state.clone(), None);
    let (s, p) = call(
        &app,
        "POST",
        "/api/projects",
        Some(json!({"name": "Personal Dev Team", "repoPath": repo.to_string_lossy()})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    Env { pid: p["id"].as_str().unwrap().into(), app, state, repo, tmp }
}

#[tokio::test]
async fn projects_get_keys_that_can_be_changed() {
    let env = setup().await;
    let (_, list) = call(&env.app, "GET", "/api/projects", None).await;
    assert_eq!(list[0]["key"], "PDT");
    assert_eq!(list[0]["githubRepo"], Value::Null);

    let other = env.tmp.path().join("other");
    init_repo(&other);
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects",
        Some(json!({"name": "x", "repoPath": other.to_string_lossy(), "key": "pdt"})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("key_taken")));
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects",
        Some(json!({"name": "x", "repoPath": other.to_string_lossy(), "key": "no good"})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_input")));
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects",
        Some(json!({"name": "x", "repoPath": other.to_string_lossy(), "key": "oth"})),
    )
    .await;
    assert_eq!((s, v["key"].as_str()), (StatusCode::CREATED, Some("OTH")));

    let uri = format!("/api/projects/{}", env.pid);
    let (s, v) = call(&env.app, "PATCH", &uri, Some(json!({"name": " PDT ", "key": "core"}))).await;
    assert_eq!((s, v["name"].as_str(), v["key"].as_str()), (StatusCode::OK, Some("PDT"), Some("CORE")));
    let (s, v) = call(&env.app, "PATCH", &uri, Some(json!({"key": "OTH"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("key_taken")));
    let (s, _) = call(&env.app, "PATCH", &uri, Some(json!({"name": " "}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(&env.app, "PATCH", "/api/projects/nope", Some(json!({"name": "x"}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, ws) = call(&env.app, "GET", "/api/workspaces", None).await;
    assert_eq!(ws[0]["name"], "PDT", "the project's workspace is renamed with it");
}

#[tokio::test]
async fn base_branch_defaults_to_the_default_branch_and_can_be_changed() {
    let env = setup().await;
    // A clone checked out on a feature branch: the base is origin's default branch, not the checked-out one.
    let clone = env.tmp.path().join("clone");
    git(env.tmp.path(), &["clone", "-q", &env.repo.to_string_lossy(), &clone.to_string_lossy()]);
    git(&clone, &["checkout", "-q", "-b", "feature/x"]);
    let (s, p) =
        call(&env.app, "POST", "/api/projects", Some(json!({"name": "c", "repoPath": clone.to_string_lossy()}))).await;
    assert_eq!((s, p["baseBranch"].as_str()), (StatusCode::CREATED, Some("main")), "{p}");
    // A base given when the project is added is checked as a change is.
    let other = env.tmp.path().join("other");
    git(env.tmp.path(), &["clone", "-q", &env.repo.to_string_lossy(), &other.to_string_lossy()]);
    git(&other, &["branch", "-q", "trunk"]);
    for (base, code) in [("nope", "unknown_branch"), ("-x", "invalid_branch"), ("--output=x", "invalid_branch")] {
        let body = json!({"name": "r", "repoPath": other.to_string_lossy(), "baseBranch": base});
        let (s, v) = call(&env.app, "POST", "/api/projects", Some(body)).await;
        assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some(code)), "{base} {v}");
    }
    let body = json!({"name": "r", "repoPath": other.to_string_lossy(), "baseBranch": " trunk "});
    let (s, v) = call(&env.app, "POST", "/api/projects", Some(body)).await;
    assert_eq!((s, v["baseBranch"].as_str()), (StatusCode::CREATED, Some("trunk")), "{v}");

    // Any local branch or one only on origin; nothing else.
    git(&env.repo, &["branch", "release"]);
    git(&clone, &["fetch", "-q"]);
    let uri = format!("/api/projects/{}", p["id"].as_str().unwrap());
    let (s, v) = call(&env.app, "PATCH", &uri, Some(json!({"baseBranch": " feature/x "}))).await;
    assert_eq!((s, v["baseBranch"].as_str()), (StatusCode::OK, Some("feature/x")), "{v}");
    let (s, v) = call(&env.app, "PATCH", &uri, Some(json!({"baseBranch": "release"}))).await;
    assert_eq!((s, v["baseBranch"].as_str()), (StatusCode::OK, Some("release")), "{v}");
    let (s, v) = call(&env.app, "PATCH", &uri, Some(json!({"baseBranch": "nope"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("unknown_branch")));
    let (s, _) = call(&env.app, "PATCH", &uri, Some(json!({"baseBranch": " "}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(&env.app, "PATCH", &uri, Some(json!({"baseBranch": "-x"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, v) = call(&env.app, "GET", &uri, None).await;
    assert_eq!(v["baseBranch"], "release");
}

#[tokio::test]
async fn github_origins_are_recognised() {
    let env = setup().await;
    git(&env.repo, &["remote", "add", "origin", "git@github.com:example-org/PersonalDevTeam.git"]);
    let (_, p) = call(&env.app, "GET", &format!("/api/projects/{}", env.pid), None).await;
    let f = &p["forge"];
    assert_eq!((f["kind"].as_str(), f["repo"].as_str()), (Some("github"), Some("example-org/PersonalDevTeam")), "{p}");
    assert_eq!(f["repoUrl"], "https://github.com/example-org/PersonalDevTeam");
    assert_eq!(f["branchUrl"], "https://github.com/example-org/PersonalDevTeam/tree/{branch}");
}

#[tokio::test]
async fn removing_a_project_stops_its_sessions_and_keeps_its_files() {
    let env = setup().await;
    let (s, sess) = call(
        &env.app,
        "POST",
        "/api/sessions",
        Some(json!({"projectId": env.pid, "kind": "shell", "cols": 80, "rows": 24})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{sess}");
    let sid = sess["id"].as_str().unwrap().to_string();
    let (s, _) = call(&env.app, "DELETE", &format!("/api/projects/{}", env.pid), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(!env.state.ptys.is_running(&sid));
    let (_, list) = call(&env.app, "GET", "/api/projects", None).await;
    assert_eq!(list, json!([]));
    let (_, ws) = call(&env.app, "GET", "/api/workspaces", None).await;
    assert_eq!(ws, json!([]));
    assert!(env.repo.join("README.md").is_file(), "files are never touched");
    let (s, _) = call(&env.app, "DELETE", &format!("/api/projects/{}", env.pid), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn clone_by_url_adds_the_project() {
    let env = setup().await;
    let parent = env.tmp.path().join("projects");
    let (s, p) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": env.repo.to_string_lossy(), "parentDir": parent.to_string_lossy()})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    assert_eq!(p["name"], "repo");
    assert_eq!(p["key"], "REPO");
    assert!(parent.join("repo").join("README.md").is_file());

    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": env.repo.to_string_lossy(), "parentDir": parent.to_string_lossy()})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("path_exists")));
    let missing = env.tmp.path().join("nothing-here");
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": missing.to_string_lossy(), "parentDir": parent.to_string_lossy()})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_GATEWAY, Some("clone_failed")), "{v}");
    assert!(!parent.join("nothing-here").exists());
    let typo = env.tmp.path().join("no-such-dir").join("work");
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": env.repo.to_string_lossy(), "parentDir": typo.to_string_lossy()})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::NOT_FOUND, Some("folder_missing")), "{v}");
    assert!(!typo.exists(), "a mistyped folder is not created");
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": env.repo.to_string_lossy(), "parentDir": "relative/dir"})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_folder")), "{v}");
    let fresh = env.tmp.path().join("fresh");
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": env.repo.to_string_lossy(), "parentDir": fresh.to_string_lossy(), "name": "Second"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "a missing folder whose parent exists is created: {v}");
    let second = v["id"].clone();
    // A key in use is refused before git starts: nothing is downloaded, and the job id is the client's.
    let elsewhere = env.tmp.path().join("elsewhere");
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": env.repo.to_string_lossy(), "parentDir": elsewhere.to_string_lossy(), "key": "repo"})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("key_taken")), "{v}");
    assert!(!elsewhere.join("repo").exists() && !elsewhere.join(".pdt-cloning-repo").exists());
    // An empty repository is cloned, refused and removed; the message names the URL, not the deleted folder.
    let empty = env.tmp.path().join("src").join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    let (s, v) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": empty.to_string_lossy(), "parentDir": elsewhere.to_string_lossy(), "id": "job-empty"})),
    )
    .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("no_commits")), "{v}");
    let message = v["message"].as_str().unwrap();
    assert!(message.starts_with(&*empty.to_string_lossy()) && !message.contains("elsewhere"), "{message}");
    assert!(!elsewhere.join("empty").exists());
    // Finished clones stay listed with how they ended, for a page that reloaded meanwhile.
    let (s, v) = call(&env.app, "GET", "/api/projects/clones", None).await;
    assert_eq!(s, StatusCode::OK);
    let results: Vec<&Value> = v.as_array().unwrap().iter().map(|j| &j["result"]).collect();
    assert_eq!(results.len(), 4, "the two added and the two that failed once git started: {v}");
    assert!(results.iter().any(|r| r["ok"] == json!(true) && r["projectId"] == second), "{v}");
    let job = v.as_array().unwrap().iter().find(|j| j["id"] == "job-empty").unwrap();
    assert_eq!(
        (job["result"]["ok"].as_bool(), job["result"]["error"]["code"].as_str()),
        (Some(false), Some("no_commits"))
    );
    // DELETE dismisses a finished one.
    let (s, _) = call(&env.app, "DELETE", "/api/projects/clones/job-empty", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = call(&env.app, "GET", "/api/projects/clones", None).await;
    assert!(v.as_array().unwrap().iter().all(|j| j["id"] != "job-empty"), "{v}");
    let (s, _) = call(&env.app, "DELETE", "/api/projects/clones/nope", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v) = call(&env.app, "POST", "/api/projects/clone", Some(json!({"url": "x/r", "id": "../x"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_input")), "{v}");
    let (s, v) = call(&env.app, "POST", "/api/projects/clone", Some(json!({"url": "--upload-pack=x"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_input")));
}

/// A `git://` host that takes each connection and never answers: a clone into it hangs until it is stopped. Each
/// connection is dropped after 30 s, so a git the test leaves behind (it failed) ends instead of holding up its exit.
fn silent_git_host() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("git://{}/o/hang.git", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in listener.incoming().flatten() {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(30));
                drop(c);
            });
        }
    });
    url
}

#[tokio::test]
async fn a_restart_mid_clone_leaves_nothing_in_the_way() {
    let env = setup().await;
    let parent = env.tmp.path().join("projects");
    std::fs::create_dir_all(&parent).unwrap();
    let url = silent_git_host();
    let (dest, staging) = (parent.join("hang"), parent.join(".pdt-cloning-hang"));
    let start = |app: axum::Router| {
        let body = json!({"url": url, "parentDir": parent.to_string_lossy()});
        tokio::spawn(async move { call(&app, "POST", "/api/projects/clone", Some(body)).await })
    };

    // pdtd stops while git hangs: the clone is cancelled and its staging folder removed.
    let request = start(env.app.clone());
    wait_until("git to start the clone", async || staging.exists()).await;
    let (_, list) = call(&env.app, "GET", "/api/projects/clones", None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    assert!(!dest.exists(), "nothing is at the destination until the clone is complete");
    // Added by path meanwhile, it is told for what it is.
    let (s, v) =
        call(&env.app, "POST", "/api/projects", Some(json!({"name": "h", "repoPath": staging.to_string_lossy()})))
            .await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("clone_unfinished")), "{v}");
    pdt_api::shutdown_clones(&env.state).await;
    let (s, v) = request.await.unwrap();
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("clone_cancelled")), "{v}");
    assert!(!staging.exists() && !dest.exists());
    let records = env.state.data_dir.join("clones");
    assert_eq!(std::fs::read_dir(&records).map(|r| r.count()).unwrap_or(0), 0, "the record goes with the clone");

    // pdtd is killed while git hangs: the next start finds the record and removes the staging folder. Its git is
    // gone too; a running one would hold files in the folder, which on Windows can't be removed. So the record the
    // clone wrote is kept, the clone stopped, and the record and a half-made staging folder put back as a kill leaves
    // them.
    let request = start(env.app.clone());
    wait_until("git to start the clone", async || staging.exists()).await;
    let kept: Vec<(PathBuf, Vec<u8>)> =
        std::fs::read_dir(&records).unwrap().flatten().map(|e| (e.path(), std::fs::read(e.path()).unwrap())).collect();
    assert_eq!(kept.len(), 1, "the clone under way is recorded");
    pdt_api::shutdown_clones(&env.state).await;
    let _ = request.await.unwrap();
    for (file, bytes) in &kept {
        std::fs::write(file, bytes).unwrap();
    }
    std::fs::create_dir_all(staging.join(".git")).unwrap();
    std::fs::write(staging.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let next = common::app_state(Store::open(&env.tmp.path().join("pdt.db")).await.unwrap(), env.tmp.path());
    assert_eq!(next.data_dir, env.state.data_dir);
    pdt_api::remove_unfinished_clones(&next).await;
    assert!(!staging.exists(), "the unfinished clone is removed at startup");
    assert_eq!(std::fs::read_dir(&records).map(|r| r.count()).unwrap_or(0), 0);

    // The retry is not in the way of anything.
    let hang = env.tmp.path().join("src").join("hang");
    init_repo(&hang);
    let (s, p) = call(
        &env.app,
        "POST",
        "/api/projects/clone",
        Some(json!({"url": hang.to_string_lossy(), "parentDir": parent.to_string_lossy()})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    assert!(dest.join("README.md").is_file());
    assert!(!staging.exists());
}

async fn worktree(env: &Env, branch: &str) -> Value {
    let (s, w) =
        call(&env.app, "POST", &format!("/api/projects/{}/worktrees", env.pid), Some(json!({"branch": branch}))).await;
    assert_eq!(s, StatusCode::CREATED, "{w}");
    w
}

#[tokio::test]
async fn worktrees_made_outside_pdt_are_adopted() {
    let env = setup().await;
    let path = env.repo.join(".worktrees").join("by-hand");
    git(&env.repo, &["worktree", "add", "-q", "-b", "by-hand", &path.to_string_lossy()]);
    let w = worktree(&env, "by-hand").await;
    assert_eq!(w["baseCommit"].as_str().unwrap().len(), 40);
    // A folder that is not a worktree for that branch still fails.
    std::fs::create_dir_all(env.repo.join(".worktrees").join("junk")).unwrap();
    let (s, _) =
        call(&env.app, "POST", &format!("/api/projects/{}/worktrees", env.pid), Some(json!({"branch": "junk"}))).await;
    assert_ne!(s, StatusCode::CREATED);
}

#[tokio::test(flavor = "multi_thread")]
async fn worktrees_asked_for_at_once_are_all_made() {
    let env = setup().await;
    let branches = ["one", "two", "three", "four", "five", "six"];
    let made = futures_util::future::join_all(branches.map(|b| worktree(&env, b))).await;
    for (b, w) in branches.iter().zip(&made) {
        assert!(pdt_git::rev_parse(Path::new(w["path"].as_str().unwrap()), "HEAD").is_some(), "{b}");
    }
    let ids: Vec<String> = made.iter().map(|w| w["id"].as_str().unwrap().to_string()).collect();
    let removed = futures_util::future::join_all(
        ids.iter()
            .map(async |id| call(&env.app, "DELETE", &format!("/api/worktrees/{id}?deleteBranch=true"), None).await),
    )
    .await;
    assert!(removed.iter().all(|(s, _)| *s == StatusCode::NO_CONTENT), "{removed:?}");
    assert!(branches.iter().all(|b| !pdt_git::branch_exists(&env.repo, b)));
}

#[tokio::test]
async fn removing_worktrees() {
    let env = setup().await;
    let w = worktree(&env, "feat").await;
    let (id, path) = (w["id"].as_str().unwrap().to_string(), PathBuf::from(w["path"].as_str().unwrap()));
    let uri = format!("/api/worktrees/{id}");

    // Busy while a session runs in it.
    let (_, sess) = call(
        &env.app,
        "POST",
        "/api/sessions",
        Some(json!({"projectId": env.pid, "worktreeId": id, "kind": "shell", "cols": 80, "rows": 24})),
    )
    .await;
    let sid = sess["id"].as_str().unwrap().to_string();
    let (s, v) = call(&env.app, "DELETE", &uri, None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("worktree_busy")));
    call(&env.app, "POST", &format!("/api/sessions/{sid}/kill"), None).await;
    wait_until("the killed shell to exit", async || !env.state.ptys.is_running(&sid)).await;

    // Dirty: refused without force.
    std::fs::write(path.join("wip.txt"), "x").unwrap();
    let (s, v) = call(&env.app, "DELETE", &uri, None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("worktree_dirty")));
    let (s, _) = call(&env.app, "DELETE", &format!("{uri}?force=true&deleteBranch=true"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(!path.exists());
    assert!(!pdt_git::branch_exists(&env.repo, "feat"));
    let (_, list) = call(&env.app, "GET", &format!("/api/projects/{}/worktrees", env.pid), None).await;
    assert_eq!(list, json!([]));
    let (s, _) = call(&env.app, "GET", &format!("/api/sessions/{sid}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "its sessions go with it");

    // A worktree deleted outside PDT shows as missing and is just forgotten; its branch stays by default.
    let w = worktree(&env, "gone").await;
    let path = PathBuf::from(w["path"].as_str().unwrap());
    std::fs::remove_dir_all(&path).unwrap();
    let (_, list) = call(&env.app, "GET", &format!("/api/projects/{}/worktrees", env.pid), None).await;
    assert_eq!(list[0]["missing"], true);
    let (s, _) = call(&env.app, "DELETE", &format!("/api/worktrees/{}", w["id"].as_str().unwrap()), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(pdt_git::branch_exists(&env.repo, "gone"));
    env.state.ptys.shutdown().await;
}

#[tokio::test]
async fn the_folder_view_lists_files_and_reads_them() {
    let env = setup().await;
    std::fs::create_dir_all(env.repo.join("src")).unwrap();
    std::fs::create_dir_all(env.repo.join("build")).unwrap();
    std::fs::write(env.repo.join(".gitignore"), "build/\n").unwrap();
    std::fs::write(env.repo.join("src").join("main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(env.repo.join("build").join("out"), "x").unwrap();
    std::fs::write(env.repo.join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
    std::fs::write(env.repo.join("big.txt"), "x".repeat(1024 * 1024 + 1)).unwrap();
    let base = format!("/api/projects/{}/files", env.pid);

    let (s, list) = call(&env.app, "GET", &base, None).await;
    assert_eq!(s, StatusCode::OK, "{list}");
    let names: Vec<&str> = list.as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["src", ".gitignore", "README.md", "big.txt", "blob.bin"]);
    assert_eq!(list[0]["dir"], true);
    assert_eq!(list[0]["status"], "M");
    let (_, src) = call(&env.app, "GET", &format!("{base}?path=src"), None).await;
    assert_eq!(src[0]["path"], "src/main.rs");
    assert_eq!(src[0]["status"], "??");

    let (s, f) = call(&env.app, "GET", &format!("{base}/content?path=src/main.rs"), None).await;
    assert_eq!((s, f["text"].as_str()), (StatusCode::OK, Some("fn main() {}\n")));
    let (_, f) = call(&env.app, "GET", &format!("{base}/content?path=blob.bin"), None).await;
    assert_eq!((f["binary"].as_bool(), f["text"].clone()), (Some(true), Value::Null));
    let (_, f) = call(&env.app, "GET", &format!("{base}/content?path=big.txt"), None).await;
    assert_eq!((f["tooLarge"].as_bool(), f["text"].clone()), (Some(true), Value::Null));

    for bad in ["../repo/README.md", ".git/config", "src/../../x"] {
        let (s, v) = call(&env.app, "GET", &format!("{base}/content?path={bad}"), None).await;
        assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("path_outside")), "{bad}");
    }
    let (s, _) = call(&env.app, "GET", &format!("{base}/content?path=nope.txt"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(&env.app, "GET", &format!("{base}?worktreeId=nope"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // A symlink out of the checkout is refused.
    #[cfg(unix)]
    {
        let outside = env.tmp.path().join("secret.txt");
        std::fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, env.repo.join("link.txt")).unwrap();
        let (s, v) = call(&env.app, "GET", &format!("{base}/content?path=link.txt"), None).await;
        assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("path_outside")));
    }
}

/// Saves `text` over the file opened with `hash` (none: a new file).
async fn save(env: &Env, wt: Option<&str>, path: &str, text: &str, hash: Option<&str>) -> (StatusCode, Value) {
    let body = json!({"worktreeId": wt, "path": path, "text": text, "baseHash": hash});
    call(&env.app, "PUT", &format!("/api/projects/{}/files/content", env.pid), Some(body)).await
}

#[tokio::test]
async fn the_files_view_saves_files_and_refuses_stale_saves() {
    let env = setup().await;
    let base = format!("/api/projects/{}/files", env.pid);
    let (_, f) = call(&env.app, "GET", &format!("{base}/content?path=README.md"), None).await;
    let opened = f["hash"].as_str().unwrap().to_string();

    let (s, f) = save(&env, None, "README.md", "hello, edited\n", Some(&opened)).await;
    assert_eq!(
        (s, f["text"].as_str(), f["status"].as_str()),
        (StatusCode::OK, Some("hello, edited\n"), Some("M")),
        "{f}"
    );
    assert_eq!(std::fs::read_to_string(env.repo.join("README.md")).unwrap(), "hello, edited\n");
    let saved = f["hash"].as_str().unwrap().to_string();
    assert_ne!(saved, opened);

    // Saving again from the old text: the file changed since, so nothing is written.
    let (s, v) = save(&env, None, "README.md", "stale", Some(&opened)).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("file_changed")));
    assert_eq!(std::fs::read_to_string(env.repo.join("README.md")).unwrap(), "hello, edited\n");
    // Changed underneath (an agent wrote it): refused too.
    std::fs::write(env.repo.join("README.md"), "by the agent\n").unwrap();
    let (s, _) = save(&env, None, "README.md", "mine", Some(&saved)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    // A file that exists can't be "created".
    let (s, v) = save(&env, None, "README.md", "mine", None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("file_exists")));

    // New files (with their folders), rename, delete.
    let (s, f) = save(&env, None, "notes/todo.md", "", None).await;
    assert_eq!((s, f["status"].as_str()), (StatusCode::OK, Some("??")), "{f}");
    assert_eq!(std::fs::read_to_string(env.repo.join("notes").join("todo.md")).unwrap(), "");
    let rename = |from: &str, to: &str| json!({"from": from, "to": to});
    let (s, _) =
        call(&env.app, "POST", &format!("{base}/rename"), Some(rename("notes/todo.md", "notes/done.md"))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(env.repo.join("notes").join("done.md").is_file() && !env.repo.join("notes").join("todo.md").exists());
    let (s, v) = call(&env.app, "POST", &format!("{base}/rename"), Some(rename("notes/done.md", "README.md"))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("file_exists")));
    let (s, _) = call(&env.app, "POST", &format!("{base}/rename"), Some(rename("nope.md", "x.md"))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(&env.app, "DELETE", &format!("{base}/content?path=notes/done.md"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(!env.repo.join("notes").join("done.md").exists());
    let (s, _) = call(&env.app, "DELETE", &format!("{base}/content?path=notes"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "folders are not deleted");

    // Binary and too-large files stay read-only.
    std::fs::write(env.repo.join("blob.bin"), [0u8, 1, 2]).unwrap();
    let (_, f) = call(&env.app, "GET", &format!("{base}/content?path=blob.bin"), None).await;
    let (s, v) = save(&env, None, "blob.bin", "text", f["hash"].as_str()).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("not_editable")));
    let (s, _) = save(&env, None, "big.txt", &"x".repeat(1024 * 1024 + 1), None).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(!env.repo.join("big.txt").exists());

    // In a worktree: written there, not in the main checkout.
    let w = worktree(&env, "edit").await;
    let wid = w["id"].as_str().unwrap();
    let wpath = PathBuf::from(w["path"].as_str().unwrap());
    let (_, f) = call(&env.app, "GET", &format!("{base}/content?path=README.md&worktreeId={wid}"), None).await;
    let (s, _) = save(&env, Some(wid), "README.md", "in the worktree\n", f["hash"].as_str()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(wpath.join("README.md")).unwrap(), "in the worktree\n");
    assert_eq!(std::fs::read_to_string(env.repo.join("README.md")).unwrap(), "by the agent\n");
    assert!(pdt_git::status(&wpath, "").unwrap().iter().any(|(p, c)| p == "README.md" && c == "M"));
}

/// Rename moves folders with what is in them, makes the folders a new path needs, refuses a folder into itself, and
/// in a worktree moves only the worktree's copy.
#[tokio::test]
async fn the_files_view_renames_folders_and_in_worktrees() {
    let env = setup().await;
    let base = format!("/api/projects/{}/files", env.pid);
    let rename = |wt: Option<&str>, from: &str, to: &str| json!({"worktreeId": wt, "from": from, "to": to});
    std::fs::create_dir_all(env.repo.join("docs").join("old")).unwrap();
    std::fs::write(env.repo.join("docs").join("old").join("a.md"), "a\n").unwrap();

    let (s, _) =
        call(&env.app, "POST", &format!("{base}/rename"), Some(rename(None, "docs/old", "archive/2026/old"))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let moved = env.repo.join("archive").join("2026").join("old").join("a.md");
    assert_eq!(std::fs::read_to_string(moved).unwrap(), "a\n");
    assert!(!env.repo.join("docs").join("old").exists());
    let (s, v) =
        call(&env.app, "POST", &format!("{base}/rename"), Some(rename(None, "archive", "archive/inside"))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(env.repo.join("archive").join("2026").is_dir(), "left as it was");

    let w = worktree(&env, "move").await;
    let wid = w["id"].as_str().unwrap();
    let wpath = PathBuf::from(w["path"].as_str().unwrap());
    let (s, _) =
        call(&env.app, "POST", &format!("{base}/rename"), Some(rename(Some(wid), "README.md", "READ.md"))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(wpath.join("READ.md").is_file() && !wpath.join("README.md").exists());
    assert!(env.repo.join("README.md").is_file(), "the main checkout keeps its copy");
}

#[tokio::test]
async fn the_files_view_never_writes_outside_the_checkout_or_into_git() {
    let env = setup().await;
    let base = format!("/api/projects/{}/files", env.pid);
    let w = worktree(&env, "edit").await;
    let wid = w["id"].as_str().unwrap();
    for (wt, bad) in [
        (None, "../escape.txt"),
        (None, "src/../../escape.txt"),
        (None, ".git/config"),
        (None, ".git/hooks/pre-commit"),
        (None, "vendor/.git/config"),
        (Some(wid), ".git"),
        (None, "C:\\escape.txt"),
    ] {
        let (s, v) = save(&env, wt, bad, "x", None).await;
        assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("path_outside")), "{bad}");
        let (s, _) = call(
            &env.app,
            "POST",
            &format!("{base}/rename"),
            Some(json!({"worktreeId": wt, "from": "README.md", "to": bad})),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "rename to {bad}");
    }
    let (s, _) = call(&env.app, "DELETE", &format!("{base}/content?path=.git/HEAD"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // Nor read from it, however the name is spelt (Windows drops trailing dots and spaces).
    for bad in [".git/HEAD", ".GIT/HEAD", ".git./HEAD", ".git%20/HEAD"] {
        let (s, _) = call(&env.app, "GET", &format!("{base}/content?path={bad}"), None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "read {bad}");
    }
    assert!(!env.tmp.path().join("escape.txt").exists());
    assert!(env.repo.join(".git").join("HEAD").is_file());

    // Symlinks that lead out: a linked file, and a linked folder for a new file.
    #[cfg(unix)]
    {
        let outside = env.tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), env.repo.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, env.repo.join("linkdir")).unwrap();
        for bad in ["link.txt", "linkdir/new.txt", "linkdir/deeper/new.txt"] {
            let (s, v) = save(&env, None, bad, "x", None).await;
            assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("path_outside")), "{bad}");
        }
        let (s, _) = call(&env.app, "DELETE", &format!("{base}/content?path=linkdir/secret.txt"), None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_to_string(outside.join("secret.txt")).unwrap(), "secret");
        assert!(!outside.join("new.txt").exists() && !outside.join("deeper").exists());
    }
}

#[tokio::test]
async fn an_agent_can_be_told_which_files_the_user_changed() {
    let env = setup().await;
    let (s, v) = call(
        &env.app,
        "POST",
        &format!("/api/projects/{}/files/tell", env.pid),
        Some(json!({"sessionId": "nope", "paths": ["README.md"]})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    let session = pdt_core::session::Session {
        id: "agent".into(),
        project_id: env.pid.clone(),
        worktree_id: None,
        kind: pdt_core::session::SessionKind::AgentTui,
        agent: Some(pdt_core::session::AgentKind::Claude),
        bypass_permissions: false,
        title: "Coder".into(),
        cwd: env.repo.to_string_lossy().into(),
        status: pdt_core::session::SessionStatus::Running,
        exit_code: None,
        created_at: 1,
        ended_at: None,
        external_session_id: None,
        fresh_started_at: None,
        activity: Some(pdt_core::activity::Activity::Working),
        attention_at: None,
        last_viewed_at: None,
        unseen: false,
        attempt_id: None,
        ticket: None,
        mode: pdt_core::conversation::SessionMode::Terminal,
        model: None,
        permission_mode: None,
        persona: None,
        background: vec![],
        instance: None,
    };
    env.state.store.insert_session(&session).await.unwrap();
    let (s, v) = call(
        &env.app,
        "POST",
        &format!("/api/projects/{}/files/tell", env.pid),
        Some(json!({"sessionId": "agent", "paths": ["README.md"]})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let waiting = env.state.store.waiting_session_messages().await.unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].session_id.as_deref(), Some("agent"));
    assert!(waiting[0].by_user);
    assert!(waiting[0].text.contains("`README.md`"), "{}", waiting[0].text);
}

#[tokio::test]
async fn pull_fast_forwards_the_base_branch_from_origin() {
    let env = setup().await;
    let uri = format!("/api/projects/{}/pull", env.pid);
    let (s, v) = call(&env.app, "POST", &uri, None).await;
    assert_eq!(
        (s, v["outcome"].as_str(), v["branch"].as_str()),
        (StatusCode::OK, Some("no_remote"), Some("main")),
        "{v}"
    );

    // The project's repo gets an origin that moves on (as after a PR merges).
    let upstream = env.tmp.path().join("upstream");
    git(env.tmp.path(), &["clone", "-q", "--bare", &env.repo.to_string_lossy(), &upstream.to_string_lossy()]);
    git(&env.repo, &["remote", "add", "origin", &upstream.to_string_lossy()]);
    let (s, v) = call(&env.app, "POST", &uri, Some(json!({}))).await;
    assert_eq!((s, v["outcome"].as_str()), (StatusCode::OK, Some("up_to_date")), "{v}");
    let other = env.tmp.path().join("other");
    git(env.tmp.path(), &["clone", "-q", &upstream.to_string_lossy(), &other.to_string_lossy()]);
    std::fs::write(other.join("merged.txt"), "merged\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "merged work"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let (s, v) = call(&env.app, "POST", &uri, Some(json!({"branch": "main"}))).await;
    assert_eq!((s, v["outcome"].as_str()), (StatusCode::OK, Some("updated")), "{v}");
    assert!(env.repo.join("merged.txt").exists());

    let (s, v) = call(&env.app, "POST", &uri, Some(json!({"branch": "nope"}))).await;
    assert_eq!((s, v["outcome"].as_str()), (StatusCode::OK, Some("no_branch")), "{v}");
    let (s, v) = call(&env.app, "POST", &uri, Some(json!({"branch": "--help"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_branch")), "{v}");
    let (s, _) = call(&env.app, "POST", "/api/projects/nope/pull", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_files_view_searches_inside_files() {
    let env = setup().await;
    std::fs::create_dir_all(env.repo.join("src")).unwrap();
    std::fs::write(env.repo.join(".gitignore"), "build/\n").unwrap();
    std::fs::create_dir_all(env.repo.join("build")).unwrap();
    std::fs::write(env.repo.join("build").join("out.txt"), "needle\n").unwrap();
    std::fs::write(env.repo.join("blob.bin"), b"needle\0\x01").unwrap();
    std::fs::write(env.repo.join("src").join("a.rs"), "fn needle() {}\nlet Needle = 1;\n").unwrap();
    let many: String = (0..60).map(|i| format!("needle {i}\n")).collect();
    std::fs::write(env.repo.join("many.txt"), many).unwrap();
    let base = format!("/api/projects/{}/files/search", env.pid);

    let (s, r) = call(&env.app, "GET", &format!("{base}?q=needle"), None).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let paths: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["many.txt", "src/a.rs"], "ignored and binary files are left out");
    assert_eq!(r["files"][0]["lines"].as_array().unwrap().len(), 50);
    assert_eq!(r["files"][0]["count"], 60);
    assert_eq!(r["capped"], true);
    assert_eq!(r["timedOut"], false);
    assert_eq!(
        r["files"][1]["lines"][0],
        json!({"line": 1, "text": "fn needle() {}", "offset": 0, "cutEnd": false, "ranges": [[3, 9]]})
    );

    let (_, r) = call(&env.app, "GET", &format!("{base}?q=Needle&case=true&glob=src"), None).await;
    assert_eq!(r["files"].as_array().unwrap().len(), 1);
    assert_eq!(r["files"][0]["lines"][0]["line"], 2);
    assert_eq!(r["capped"], false);

    let (_, r) = call(&env.app, "GET", &format!("{base}?q=needle%20%5B0-9%5D%24&regex=true&glob=*.txt"), None).await;
    assert_eq!(r["files"][0]["count"], 10);

    let (s, v) = call(&env.app, "GET", &format!("{base}?q=needle(&regex=true"), None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_pattern")), "{v}");
    let (s, v) = call(&env.app, "GET", &format!("{base}?q=needle&glob=../x"), None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_pattern")), "{v}");

    // The cap on all matches: 41 files of 50 matches each.
    for i in 0..41 {
        std::fs::write(env.repo.join(format!("f{i:02}.txt")), "needle\n".repeat(50)).unwrap();
    }
    let (_, r) = call(&env.app, "GET", &format!("{base}?q=needle"), None).await;
    let sent: usize = r["files"].as_array().unwrap().iter().map(|f| f["lines"].as_array().unwrap().len()).sum();
    assert_eq!(sent, 2000);
    assert_eq!(r["capped"], true);
}

#[tokio::test]
async fn the_palette_finds_files_by_name() {
    let env = setup().await;
    std::fs::create_dir_all(env.repo.join("web/src/palette")).unwrap();
    std::fs::create_dir_all(env.repo.join("build")).unwrap();
    std::fs::write(env.repo.join(".gitignore"), "build/\n").unwrap();
    std::fs::write(env.repo.join("build").join("palette.js"), "").unwrap();
    std::fs::write(env.repo.join("web/src/palette/CommandPalette.tsx"), "").unwrap();
    std::fs::write(env.repo.join("docs-palette-notes.md"), "").unwrap();
    for i in 0..30 {
        std::fs::write(env.repo.join(format!("pal{i:02}.txt")), "").unwrap();
    }
    let base = format!("/api/projects/{}/files/find", env.pid);

    let (s, r) = call(&env.app, "GET", &format!("{base}?q=palette"), None).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r, json!(["docs-palette-notes.md", "web/src/palette/CommandPalette.tsx"]), "ignored files are left out");
    let (_, r) = call(&env.app, "GET", &format!("{base}?q=command"), None).await;
    assert_eq!(r, json!(["web/src/palette/CommandPalette.tsx"]));
    let (_, r) = call(&env.app, "GET", &format!("{base}?q=pal"), None).await;
    let found = r.as_array().unwrap();
    assert_eq!(found.len(), 20, "capped");
    assert_eq!(found[0], "pal00.txt", "names that start with the query first");
    let (_, r) = call(&env.app, "GET", &format!("{base}?q=%20"), None).await;
    assert_eq!(r, json!([]));

    // A worktree's own files; the list is kept for a few seconds, so a file added now isn't found yet.
    let w = worktree(&env, "feature-find").await;
    let wt = std::path::PathBuf::from(w["path"].as_str().unwrap());
    let at = format!("{base}?q=readme&worktreeId={}", w["id"].as_str().unwrap());
    let (s, r) = call(&env.app, "GET", &at, None).await;
    assert_eq!((s, r.clone()), (StatusCode::OK, json!(["README.md"])), "{r}");
    std::fs::write(wt.join("readme-too.md"), "").unwrap();
    let (_, r) = call(&env.app, "GET", &at, None).await;
    assert_eq!(r, json!(["README.md"]), "the kept list");

    let (s, _) = call(&env.app, "GET", &format!("{base}?q=x&worktreeId=nope"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}
