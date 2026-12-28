use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use pdt_api::router;
use pdt_store::Store;
use serde_json::{Value, json};
use std::path::Path;
use tower::ServiceExt;

async fn call(app: &axum::Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// Router plus a registered project whose repo has one commit on main. Returns (app, project id, repo path).
async fn setup(tmp: &Path) -> (axum::Router, String, std::path::PathBuf) {
    let repo = tmp.join("my repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "--allow-empty", "-m", "init", "-q"]);
    let store = Store::open(&tmp.join("pdt.db")).await.unwrap();
    let app = router(crate::common::app_state(store, tmp), None);
    let (s, p) =
        call(&app, "POST", "/api/projects", Some(json!({"name": "P", "repoPath": repo.to_string_lossy()}))).await;
    assert_eq!(s, StatusCode::CREATED);
    (app, p["id"].as_str().unwrap().to_string(), repo)
}

#[tokio::test]
async fn create_and_list_worktrees_inside_the_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, pid, repo) = setup(tmp.path()).await;
    let (s, wt) =
        call(&app, "POST", &format!("/api/projects/{pid}/worktrees"), Some(json!({"branch": "feature/x"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{wt}");
    let path = std::path::PathBuf::from(wt["path"].as_str().unwrap());
    assert!(path.is_dir());
    assert!(path.ends_with(Path::new(".worktrees").join("feature-x")));
    assert_eq!(
        std::fs::canonicalize(path.parent().unwrap().parent().unwrap()).unwrap(),
        std::fs::canonicalize(&repo).unwrap()
    );
    assert_eq!(wt["branch"], "feature/x");
    assert_eq!(wt["baseCommit"].as_str().unwrap().len(), 40);

    let status = std::process::Command::new("git").current_dir(&repo).args(["status", "--porcelain"]).output().unwrap();
    assert!(status.stdout.is_empty(), "main checkout stays clean: {}", String::from_utf8_lossy(&status.stdout));

    let (_, list) = call(&app, "GET", &format!("/api/projects/{pid}/worktrees"), None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn worktree_errors_have_codes() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, pid, _) = setup(tmp.path()).await;
    let uri = format!("/api/projects/{pid}/worktrees");
    for (body, status, code) in [
        (json!({"branch": "  "}), StatusCode::BAD_REQUEST, "invalid_input"),
        (json!({"branch": "a b"}), StatusCode::BAD_REQUEST, "invalid_input"),
        (json!({"branch": "main"}), StatusCode::CONFLICT, "branch_exists"),
        (json!({"branch": "x", "base": "nope"}), StatusCode::BAD_REQUEST, "unknown_ref"),
    ] {
        let (s, v) = call(&app, "POST", &uri, Some(body.clone())).await;
        assert_eq!((s, v["code"].as_str().unwrap()), (status, code), "{body}");
    }
    let (s, v) = call(&app, "GET", "/api/projects/nope/worktrees", None).await;
    assert_eq!((s, v["code"].as_str().unwrap()), (StatusCode::NOT_FOUND, "not_found"));
}

#[tokio::test]
async fn a_worktree_that_cannot_be_recorded_is_removed_again() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, pid, repo) = setup(tmp.path()).await;
    let uri = format!("/api/projects/{pid}/worktrees");
    let (s, wt) = call(&app, "POST", &uri, Some(json!({"branch": "again"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{wt}");
    let path = std::path::PathBuf::from(wt["path"].as_str().unwrap());
    // The folder and branch go behind PDT's back, so git makes them again but PDT's record of the branch is in the way.
    git(&repo, &["worktree", "remove", "--force", &path.to_string_lossy()]);
    git(&repo, &["branch", "-D", "again"]);

    let (s, v) = call(&app, "POST", &uri, Some(json!({"branch": "again"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("conflict")), "{v}");
    assert!(!path.exists(), "the new worktree folder was cleaned up");
    let out =
        std::process::Command::new("git").current_dir(&repo).args(["branch", "--list", "again"]).output().unwrap();
    assert!(out.stdout.is_empty(), "the new branch was deleted");
    let list = std::process::Command::new("git").current_dir(&repo).args(["worktree", "list"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&list.stdout).lines().count(), 1, "git forgot the worktree");
}

// PDT-643: a repository that commits `.worktrees` as a symlink out of itself gets no worktree there.
#[cfg(unix)]
#[tokio::test]
async fn a_committed_worktrees_symlink_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, pid, repo) = setup(tmp.path()).await;
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink("../outside", repo.join(".worktrees")).unwrap();
    git(&repo, &["add", ".worktrees"]);
    git(&repo, &["commit", "-m", "link", "-q"]);
    let (s, v) = call(&app, "POST", &format!("/api/projects/{pid}/worktrees"), Some(json!({"branch": "git"}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("worktree_path_unsafe")), "{v}");
    assert!(!outside.join("git").exists());
    let (_, list) = call(&app, "GET", &format!("/api/projects/{pid}/worktrees"), None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(0), "{list}");
}

/// Makes the worktree `branch` and commits once in it: (worktree id, folder).
async fn committed(app: &axum::Router, pid: &str, branch: &str) -> (String, std::path::PathBuf) {
    let (s, wt) = call(app, "POST", &format!("/api/projects/{pid}/worktrees"), Some(json!({"branch": branch}))).await;
    assert_eq!(s, StatusCode::CREATED, "{wt}");
    let path = std::path::PathBuf::from(wt["path"].as_str().unwrap());
    git(&path, &["commit", "--allow-empty", "-m", "work", "-q"]);
    (wt["id"].as_str().unwrap().to_string(), path)
}

fn has_branch(repo: &Path, branch: &str) -> bool {
    pdt_git::branch_exists(repo, branch)
}

/// Also delete the branch, in a project with no remote: commits only the branch holds stop the removal before
/// anything goes, until the user confirms with `forceBranch`; a branch with nothing of its own just goes.
#[tokio::test]
async fn deleting_a_branch_with_commits_nowhere_else_needs_force_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, pid, repo) = setup(tmp.path()).await;
    let (id, path) = committed(&app, &pid, "local").await;

    let (s, v) = call(&app, "DELETE", &format!("/api/worktrees/{id}?deleteBranch=true"), None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("branch_unpushed")), "{v}");
    assert!(path.is_dir() && has_branch(&repo, "local"), "nothing removed");
    let (_, list) = call(&app, "GET", &format!("/api/projects/{pid}/worktrees"), None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");

    let (s, v) = call(&app, "DELETE", &format!("/api/worktrees/{id}?deleteBranch=true&forceBranch=true"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert!(!path.exists() && !has_branch(&repo, "local"));

    // Merged into main: nothing would be lost.
    let (id, _) = committed(&app, &pid, "merged").await;
    git(&repo, &["merge", "-q", "--ff-only", "merged"]);
    let (s, v) = call(&app, "DELETE", &format!("/api/worktrees/{id}?deleteBranch=true"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert!(!has_branch(&repo, "merged"));
}

/// Two branches holding the same commit that nowhere else has, removed at once with their branches: the check and the
/// delete are one step per repository, so the second sees the first gone and is refused (PDT-1038).
#[tokio::test(flavor = "multi_thread")]
async fn branches_sharing_commits_removed_at_once_do_not_both_go() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, pid, repo) = setup(tmp.path()).await;
    let (a, _) = committed(&app, &pid, "a").await;
    let (s, wt) = call(&app, "POST", &format!("/api/projects/{pid}/worktrees"), Some(json!({"branch": "b"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{wt}");
    git(Path::new(wt["path"].as_str().unwrap()), &["merge", "-q", "--ff-only", "a"]);
    let b = wt["id"].as_str().unwrap().to_string();

    let removed = futures_util::future::join_all(
        [a, b].map(async |id| call(&app, "DELETE", &format!("/api/worktrees/{id}?deleteBranch=true"), None).await),
    )
    .await;
    let refused = removed.iter().filter(|(s, v)| *s == StatusCode::CONFLICT && v["code"] == "branch_unpushed").count();
    assert_eq!(refused, 1, "{removed:?}");
    assert!(has_branch(&repo, "a") || has_branch(&repo, "b"), "the commit is still on a branch");
}

/// A branch that was never pushed to the project's remote is refused; once pushed it deletes without asking.
#[tokio::test]
async fn deleting_a_never_pushed_branch_needs_force_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, pid, repo) = setup(tmp.path()).await;
    let remote = tmp.path().join("remote.git");
    git(tmp.path(), &["init", "-q", "--bare", &remote.to_string_lossy()]);
    git(&repo, &["remote", "add", "origin", &remote.to_string_lossy()]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let (id, path) = committed(&app, &pid, "feat").await;

    let (s, v) = call(&app, "DELETE", &format!("/api/worktrees/{id}?deleteBranch=true"), None).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::CONFLICT, Some("branch_unpushed")), "{v}");
    assert!(path.is_dir() && has_branch(&repo, "feat"), "nothing removed");

    git(&path, &["push", "-q", "origin", "feat"]);
    let (s, v) = call(&app, "DELETE", &format!("/api/worktrees/{id}?deleteBranch=true"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert!(!path.exists() && !has_branch(&repo, "feat"));
}
