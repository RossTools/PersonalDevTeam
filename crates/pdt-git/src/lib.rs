//! Thin wrapper over the `git` CLI. Blocking; call from `spawn_blocking` in async code.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

mod bounded;
mod bundle;
mod changes;
mod cloning;
mod grep;
mod manage;
mod merge;
mod pull;
mod remote;
mod repo_commands;
mod repo_config;
mod review;
mod ssh;
mod submodules;
mod update;
pub use bounded::{MERGE_TIMEOUT, WORKTREE_ADD_TIMEOUT};
pub use bundle::*;
pub use changes::*;
pub use cloning::*;
pub use grep::*;
pub use manage::*;
pub use merge::*;
pub use pull::*;
pub use remote::*;
pub use repo_commands::{RepoCommand, allow_repo_commands, repo_commands};
pub use review::*;
pub use update::*;

#[derive(Debug, Clone, PartialEq)]
pub struct RepoInfo {
    pub root: PathBuf,
    pub current_branch: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("path does not exist or is not a directory: {0}")]
    PathNotFound(PathBuf),
    #[error("not a git repository: {0}")]
    NotARepo(PathBuf),
    #[error("git is not installed or not on PATH")]
    GitMissing,
    #[error("git command failed: {0}")]
    Command(String),
    /// It ran past its deadline and was stopped (a `post-checkout` hook that hangs); the text says what and why.
    #[error("{0}")]
    TimedOut(String),
    /// The user stopped it (a clone's Cancel).
    #[error("cancelled")]
    Cancelled,
    #[error("invalid branch name: {0}")]
    InvalidBranch(String),
    #[error("a branch named {0} already exists")]
    BranchExists(String),
    #[error("unknown base branch or commit: {0}")]
    UnknownRef(String),
    /// A search pattern or path filter git can't read (an unbalanced regex, a path outside the checkout).
    #[error("{0}")]
    BadPattern(String),
    /// git can't make a commit: no `user.name` / `user.email` is set (and it won't guess one).
    #[error(
        "git doesn't know who you are, so it can't make the commit. Set your name and email, then try again: \
         git config --global user.name \"Your Name\" and git config --global user.email \"you@example.com\""
    )]
    NoIdentity,
    /// The folder a worktree would go in is a symlink, not a folder, or resolves outside the repository (a cloned
    /// repository can commit `.worktrees` as a symlink to put PDT's worktrees anywhere on the disk).
    #[error("{0}")]
    UnsafeWorktreePath(String),
}

/// A failed git command's error from its `stderr`: [`GitError::NoIdentity`] when git refused to commit without an
/// identity, else [`GitError::Command`].
pub(crate) fn command_failed(stderr: String) -> GitError {
    const NO_IDENTITY: [&str; 4] =
        ["identity unknown", "auto-detection is disabled", "unable to auto-detect email address", "empty ident name"];
    if NO_IDENTITY.iter().any(|s| stderr.contains(s)) { GitError::NoIdentity } else { GitError::Command(stderr) }
}

/// The `user.name` and `user.email` git commits with, as configured; `None` for one that isn't set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: Option<String>,
    pub email: Option<String>,
}

impl Identity {
    pub fn is_complete(&self) -> bool {
        self.name.is_some() && self.email.is_some()
    }
}

/// The identity in the system and global settings, which every repository gets unless it sets its own. git may
/// still guess one from the user and host names when it is missing, which is how merges end up authored as
/// `user@host.local`.
pub fn global_identity() -> Result<Identity, GitError> {
    // Outside any repository, so only the system and global settings count.
    identity_with_env(&std::env::temp_dir(), &[])
}

/// The identity git commits with in the repository at `repo`: its own settings, the global ones and the includes
/// that apply there (`includeIf "gitdir:…"`, a work and a personal identity).
pub fn repo_identity(repo: &Path) -> Result<Identity, GitError> {
    identity_with_env(repo, &[])
}

fn identity_with_env(dir: &Path, env: &[(&str, &str)]) -> Result<Identity, GitError> {
    let get = |key: &str| -> Result<Option<String>, GitError> {
        Ok(git_with_env(dir, &["config", "--get", key], env)?
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()))
    };
    Ok(Identity { name: get("user.name")?, email: get("user.email")? })
}

/// Settings for every git command PDT runs: a repository's own `core.fsmonitor` is a command git runs on `git status`
/// and friends, so a repository folder from an archive could run code the moment PDT reads it (PDT-417). Its clean
/// filters are turned off on reads too (`repo_config`), and its diff drivers by `--no-ext-diff --no-textconv` (PDT-890);
/// the commands its settings name for fetches, pushes, merges and other writes run once the user approves them
/// (`repo_commands`). `log.showSignature` would run the signing program (a repository's own `gpg.program`) on every
/// `git log` of a signed commit (PDT-939); PDT reads none of what it prints. Git never goes into a submodule, whose own
/// config and hooks PDT doesn't guard (PDT-987, `submodules`).
const PDT_GIT_CONFIG: [&str; 10] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "log.showSignature=false",
    "-c",
    "submodule.recurse=false",
    "-c",
    "fetch.recurseSubmodules=false",
    "-c",
    "push.recurseSubmodules=no",
];

/// Whether `s` is a full commit id (SHA-1 or SHA-256, lowercase hex), as a forge reports one.
pub fn is_commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Runs `once` again, a few times with a short pause, while git fails on another git process's change in the same
/// `.git` ([`is_race`]) and `untouched` says the failed run changed nothing. Worktrees of one repository are made and
/// removed at once, hooks and all, so that can happen to any of them. The git PDT starts fails before it changes
/// anything, but a hook's own git can fail this way after its command changed things (a `worktree add` whose
/// post-checkout hook failed): `untouched` tells those apart.
fn retry_race<T>(
    untouched: impl Fn() -> bool,
    mut once: impl FnMut() -> Result<Result<T, Failed>, GitError>,
) -> Result<Result<T, Failed>, GitError> {
    const PAUSES_MS: [u64; 4] = [50, 100, 200, 400];
    let mut pauses = PAUSES_MS.iter();
    loop {
        match once() {
            Ok(Err(f)) if is_race(&f.stderr) && untouched() => match pauses.next() {
                Some(ms) => std::thread::sleep(std::time::Duration::from_millis(*ms)),
                None => return Ok(Err(f)),
            },
            r => return r,
        }
    }
}

/// What git says when it could not read a configuration file another git process was replacing (on Windows, PDT-871).
const CONFIG_RACE: &str = "unknown error occurred while reading the configuration files";

/// Whether git failed on another git process's change in the same `.git`: [`CONFIG_RACE`], or (PDT-874) a command
/// that lists the repository's worktrees (`worktree add`, `worktree remove`, `branch -D`) reading one another process
/// is making or removing: `failed to read .git/worktrees/<id>/commondir`, `Invalid path '<id>'`.
fn is_race(stderr: &str) -> bool {
    stderr.contains(CONFIG_RACE)
        || (stderr.contains("failed to read") && stderr.contains("worktrees"))
        || stderr.contains("Invalid path '")
}

/// A git invocation that ran but exited non-zero.
struct Failed {
    code: Option<i32>,
    stderr: String,
}

/// Runs `git -C dir args…`. Outer Err means git could not be run at all;
/// inner Err means git ran and exited non-zero (with its exit code and stderr).
/// `inherited_env` is set on the command first, standing in for variables inherited from the parent process;
/// the sanitising below must neutralise them. Production callers pass none.
fn git_with_env(dir: &Path, args: &[&str], inherited_env: &[(&str, &str)]) -> Result<Result<String, Failed>, GitError> {
    // What runs here is safe to run again: reads, or writes whose hooks (a checkout, a fast-forward) end where they began.
    retry_race(|| true, || git_once(dir, args, inherited_env))
}

/// Runs `git -C dir args…`, its output, or Err with git's stderr when it fails.
pub(crate) fn run(dir: &Path, args: &[&str]) -> Result<String, GitError> {
    git_with_env(dir, args, &[])?.map_err(|f| command_failed(f.stderr))
}

fn git_once(dir: &Path, args: &[&str], inherited_env: &[(&str, &str)]) -> Result<Result<String, Failed>, GitError> {
    let mut cmd = Command::new("git");
    cmd.envs(inherited_env.iter().copied());
    // Deterministic messages, and no repository redirection from the caller's environment.
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C");
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    // PDT reads checkouts agents work in: a read (`git status`) must not take `index.lock` to refresh the index, or
    // the agent's own git command fails at that moment (PDT-335). Writes still take the locks they need.
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    repo_config::guard_worktree_read(&mut cmd, dir, args);
    let args = repo_commands::guard(&mut cmd, dir, args);
    let output = cmd.args(PDT_GIT_CONFIG).arg("-C").arg(dir).args(&args).output().map_err(|e| {
        if e.kind() == ErrorKind::NotFound { GitError::GitMissing } else { GitError::Command(e.to_string()) }
    })?;
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(Ok(stdout.trim_end_matches(['\r', '\n']).to_string()))
    } else {
        let code = output.status.code();
        let mut stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            stderr = match code {
                Some(c) => format!("git exited with code {c}"),
                None => "git was terminated by a signal".to_string(),
            };
        }
        Ok(Err(Failed { code, stderr }))
    }
}

/// Runs `git -C dir args…` like [`git_with_env`], but hands back stdout's bytes untouched (file contents), with
/// `stdin` written to git's input when given.
fn git_bytes(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Result<Vec<u8>, Failed>, GitError> {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = Command::new("git");
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C").env("GIT_OPTIONAL_LOCKS", "0");
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    repo_config::guard_worktree_read(&mut cmd, dir, args);
    let args = repo_commands::guard(&mut cmd, dir, args);
    cmd.args(PDT_GIT_CONFIG).arg("-C").arg(dir).args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == ErrorKind::NotFound { GitError::GitMissing } else { GitError::Command(e.to_string()) }
    })?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // A writer thread, so a large input can't deadlock against git filling its stdout.
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        });
    }
    let output = child.wait_with_output().map_err(|e| GitError::Command(e.to_string()))?;
    if output.status.success() {
        Ok(Ok(output.stdout))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Ok(Err(Failed { code: output.status.code(), stderr }))
    }
}

fn native_separators(s: String) -> String {
    if cfg!(windows) { s.replace('/', "\\") } else { s }
}

/// Resolves any path inside a working tree to the repo root and its current branch.
pub fn resolve_repo(path: &Path) -> Result<RepoInfo, GitError> {
    resolve_repo_with_env(path, &[])
}

fn resolve_repo_with_env(path: &Path, inherited_env: &[(&str, &str)]) -> Result<RepoInfo, GitError> {
    if !path.is_dir() {
        return Err(GitError::PathNotFound(path.to_path_buf()));
    }
    let root = match git_with_env(path, &["rev-parse", "--show-toplevel"], inherited_env)? {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => return Err(GitError::NotARepo(path.to_path_buf())),
        Err(f) => return Err(classify_failure(path, f)),
    };
    let root = PathBuf::from(native_separators(root));
    // Exit code 1 from `symbolic-ref --quiet` means HEAD is detached, not an error.
    let current_branch = match git_with_env(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"], inherited_env)? {
        Ok(s) if !s.is_empty() => Some(s),
        Ok(_) => None,
        Err(f) if f.code == Some(1) => None,
        Err(f) => return Err(command_failed(f.stderr)),
    };
    Ok(RepoInfo { root, current_branch })
}

fn classify_failure(path: &Path, f: Failed) -> GitError {
    let lower = f.stderr.to_lowercase();
    if lower.contains("not a git repository") || lower.contains("must be run in a work tree") {
        GitError::NotARepo(path.to_path_buf())
    } else if lower.contains("dubious ownership") {
        GitError::Command(format!("git refused this repository (safe.directory): {}", f.stderr))
    } else {
        command_failed(f.stderr)
    }
}

/// Checks a branch name with `git check-ref-format --branch`. `@{-1}` (which that command expands to the branch checked
/// out before) and a leading `-` are refused: a branch is a name, never a reference to another or an option.
pub fn check_branch_name(repo: &Path, branch: &str) -> Result<(), GitError> {
    if branch.contains("@{") || branch.starts_with('-') {
        return Err(GitError::InvalidBranch(branch.to_string()));
    }
    match git_with_env(repo, &["check-ref-format", "--branch", branch], &[])? {
        Ok(_) => Ok(()),
        Err(_) => Err(GitError::InvalidBranch(branch.to_string())),
    }
}

/// Refuses a worktree `path` under `repo` that a symlink (or a file) on the way would send outside the repository:
/// each folder from `repo` down to `path` must be a real folder or not exist yet, `path` itself must not be a
/// symlink, and what exists of it must resolve inside the repository. A `path` outside `repo` is the caller's choice
/// and isn't checked. PDT-643: a cloned repository can commit `.worktrees -> ../../.config`, so a ticket's worktree
/// (with the repository's top-level `config`) would land in `~/.config/git` and become the user's git config.
pub fn check_worktree_path(repo: &Path, path: &Path) -> Result<(), GitError> {
    let Ok(rel) = path.strip_prefix(repo) else { return Ok(()) };
    let unsafe_path =
        |why: &str| GitError::UnsafeWorktreePath(format!("won't make a worktree at {}: {why}", path.display()));
    if !rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
        return Err(unsafe_path("the path leaves the repository"));
    }
    let mut at = repo.to_path_buf();
    let mut existing = repo.to_path_buf();
    for c in rel.components() {
        at.push(c);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(unsafe_path(&format!("{} is a symbolic link", at.display())));
            }
            Ok(m) if !m.is_dir() => return Err(unsafe_path(&format!("{} is not a folder", at.display()))),
            Ok(_) => existing.clone_from(&at),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(GitError::Command(format!("checking {}: {e}", at.display()))),
        }
    }
    let canon =
        |p: &Path| std::fs::canonicalize(p).map_err(|e| GitError::Command(format!("resolving {}: {e}", p.display())));
    if !canon(&existing)?.starts_with(canon(repo)?) {
        return Err(unsafe_path("it resolves outside the repository"));
    }
    Ok(())
}

/// Makes the folder `path` goes in, after [`check_worktree_path`], and checks it again once made (a folder swapped
/// for a symlink in between).
fn make_worktree_parent(repo: &Path, path: &Path) -> Result<(), GitError> {
    check_worktree_path(repo, path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| GitError::Command(format!("creating {}: {e}", parent.display())))?;
    }
    check_worktree_path(repo, path)
}

/// Creates `path` as a new worktree on new branch `branch`, starting at `base`. Returns the base commit SHA.
/// Stopped after [`WORKTREE_ADD_TIMEOUT`] (see [`add_worktree_within`]).
pub fn add_worktree(repo: &Path, path: &Path, branch: &str, base: &str) -> Result<String, GitError> {
    add_worktree_within(repo, path, branch, base, WORKTREE_ADD_TIMEOUT)
}

/// [`add_worktree`], stopped after `timeout` ([`GitError::TimedOut`]) with the worktree and branch it was making
/// removed again: git runs the repository's `post-checkout` hook and LFS filters, which may hang.
pub fn add_worktree_within(
    repo: &Path,
    path: &Path,
    branch: &str,
    base: &str,
    timeout: std::time::Duration,
) -> Result<String, GitError> {
    check_branch_name(repo, branch)?;
    let spec = format!("{base}^{{commit}}");
    // `--end-of-options`: a base starting with `-` is a ref to look up, never an option. Exit 1 is "no such commit";
    // anything else (not a repository, a broken one) is reported as what it is.
    let sha = match git_with_env(repo, &["rev-parse", "--verify", "--quiet", "--end-of-options", &spec], &[])? {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => return Err(GitError::UnknownRef(base.to_string())),
        Err(f) if f.code == Some(1) => return Err(GitError::UnknownRef(base.to_string())),
        Err(f) => return Err(classify_failure(repo, f)),
    };
    if branch_exists(repo, branch) {
        return Err(GitError::BranchExists(branch.to_string()));
    }
    if path.exists() {
        return Err(GitError::Command(format!("worktree path already exists: {}", path.display())));
    }
    make_worktree_parent(repo, path)?;
    // The branch first, then the worktree on it, rather than `worktree add -b`: git makes the branch before it lists
    // the other worktrees, so a race with another worktree's (`retry_race`) would leave the branch behind and the
    // retry would find it there (PDT-874).
    match git_with_env(repo, &["branch", "--end-of-options", branch, &sha], &[])? {
        Ok(_) => {}
        // Made between the check above and here (git's message is stable under LC_ALL=C).
        Err(f) if f.stderr.contains("already exists") => return Err(GitError::BranchExists(branch.to_string())),
        Err(f) => return Err(command_failed(f.stderr)),
    }
    let path_str = path.to_string_lossy();
    let added = match bounded::git_bounded(
        repo,
        &["worktree", "add", &path_str, branch],
        timeout,
        bounded::HANGING_CHECKOUT,
        &|| !path.exists(),
    ) {
        Err(e @ GitError::TimedOut(_)) => {
            bounded::undo_worktree_add(repo, path, Some(branch));
            return Err(e);
        }
        r => r,
    };
    let failure = match added {
        Ok(Ok(_)) => {
            // PDT-328: a conflict resolved once in a worktree is resolved the same way next time.
            let _ = enable_rerere(repo);
            return Ok(sha);
        }
        Ok(Err(f)) => command_failed(f.stderr),
        Err(e) => e,
    };
    // Nothing checked out: the branch made above goes again. A worktree whose hook failed stays.
    if !path.exists() {
        let _ = delete_branch(repo, branch);
    }
    Err(failure)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    /// False when the branch exists only as `origin/<name>`.
    pub local: bool,
}

/// Local branches, then `origin` branches that have no local branch of the same name.
pub fn list_branches(repo: &Path) -> Result<Vec<BranchInfo>, GitError> {
    let out =
        match git_with_env(repo, &["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes/origin"], &[])? {
            Ok(s) => s,
            Err(f) => return Err(classify_failure(repo, f)),
        };
    let mut local = Vec::new();
    let mut remote = Vec::new();
    for line in out.lines() {
        if let Some(n) = line.strip_prefix("refs/heads/") {
            local.push(n.to_string());
        } else if let Some(n) = line.strip_prefix("refs/remotes/origin/")
            && n != "HEAD"
        {
            remote.push(n.to_string());
        }
    }
    let mut v: Vec<BranchInfo> = local.iter().map(|n| BranchInfo { name: n.clone(), local: true }).collect();
    v.extend(remote.into_iter().filter(|n| !local.contains(n)).map(|name| BranchInfo { name, local: false }));
    Ok(v)
}

/// Whether `refs/heads/<branch>` exists.
pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    let r = format!("refs/heads/{branch}");
    matches!(git_with_env(repo, &["rev-parse", "--verify", "--quiet", &r], &[]), Ok(Ok(s)) if !s.is_empty())
}

/// The repository's default branch: what `origin/HEAD` points at (set by a clone), else a local `main` or `master`.
/// None when neither tells (no origin and neither branch), so the caller falls back to the checked-out branch.
pub fn default_branch(repo: &Path) -> Option<String> {
    if let Ok(Ok(s)) = git_with_env(repo, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"], &[])
        && let Some(b) = s.strip_prefix("origin/")
        && !b.is_empty()
    {
        return Some(b.to_string());
    }
    ["main", "master"].into_iter().find(|b| branch_exists(repo, b)).map(String::from)
}

fn ref_exists(repo: &Path, full_ref: &str) -> Result<bool, GitError> {
    Ok(matches!(git_with_env(repo, &["rev-parse", "--verify", "--quiet", full_ref], &[])?, Ok(s) if !s.is_empty()))
}

/// The text of `path` (relative, `/`-separated) at the tip of `branch` (the local branch, else `origin/<branch>`),
/// without checking it out. None when the branch has no such file.
pub fn branch_file(repo: &Path, branch: &str, path: &str) -> Result<Option<String>, GitError> {
    check_branch_name(repo, branch)?;
    let local = format!("refs/heads/{branch}");
    let tip = if ref_exists(repo, &local)? {
        local
    } else {
        let remote = format!("refs/remotes/origin/{branch}");
        if !ref_exists(repo, &remote)? {
            return Err(GitError::UnknownRef(branch.to_string()));
        }
        remote
    };
    let object = format!("{tip}:{path}");
    if !ref_exists(repo, &object)? {
        return Ok(None);
    }
    match git_with_env(repo, &["cat-file", "blob", &object], &[])? {
        Ok(text) => Ok(Some(text)),
        Err(f) => Err(command_failed(f.stderr)),
    }
}

/// Checks out an existing branch in a new worktree at `path`. A branch that exists only on `origin` becomes a local
/// branch tracking it. Returns the branch's head commit. Stopped after [`WORKTREE_ADD_TIMEOUT`] (see
/// [`add_worktree_for_branch_within`]).
pub fn add_worktree_for_branch(repo: &Path, path: &Path, branch: &str) -> Result<String, GitError> {
    add_worktree_for_branch_within(repo, path, branch, WORKTREE_ADD_TIMEOUT)
}

/// [`add_worktree_for_branch`], stopped after `timeout` ([`GitError::TimedOut`]) with the worktree removed again,
/// and the local branch when it was making one.
pub fn add_worktree_for_branch_within(
    repo: &Path,
    path: &Path,
    branch: &str,
    timeout: std::time::Duration,
) -> Result<String, GitError> {
    check_branch_name(repo, branch)?;
    if path.exists() {
        return Err(GitError::Command(format!("worktree path already exists: {}", path.display())));
    }
    let path_str = path.to_string_lossy();
    let remote = format!("origin/{branch}");
    let had_branch = branch_exists(repo, branch);
    let args: Vec<&str> = if had_branch {
        vec!["worktree", "add", &path_str, branch]
    } else {
        let r = format!("refs/remotes/{remote}");
        if !matches!(git_with_env(repo, &["rev-parse", "--verify", "--quiet", &r], &[])?, Ok(s) if !s.is_empty()) {
            return Err(GitError::UnknownRef(branch.to_string()));
        }
        vec!["worktree", "add", "--track", "-b", branch, &path_str, &remote]
    };
    make_worktree_parent(repo, path)?;
    match bounded::git_bounded(repo, &args, timeout, bounded::HANGING_CHECKOUT, &|| !path.exists()) {
        Err(e @ GitError::TimedOut(_)) => {
            bounded::undo_worktree_add(repo, path, (!had_branch).then_some(branch));
            return Err(e);
        }
        Err(e) => return Err(e),
        Ok(Err(f)) => return Err(command_failed(f.stderr)),
        Ok(Ok(_)) => {}
    }
    let _ = enable_rerere(repo);
    match git_with_env(path, &["rev-parse", "HEAD"], &[])? {
        Ok(sha) => Ok(sha),
        Err(f) => Err(command_failed(f.stderr)),
    }
}

/// Adds `pattern` as a line to the repository's `info/exclude` (shared by all its worktrees) unless it is
/// already there. This is a local ignore file that is never committed.
pub fn ensure_excluded(repo: &Path, pattern: &str) -> Result<(), GitError> {
    let common = match git_with_env(repo, &["rev-parse", "--git-common-dir"], &[])? {
        Ok(s) => PathBuf::from(native_separators(s)),
        Err(f) => return Err(classify_failure(repo, f)),
    };
    let common = if common.is_absolute() { common } else { repo.join(common) };
    let file = common.join("info").join("exclude");
    // One at a time in this process: two worktrees made at once would each read the file and write it back (PDT-871).
    static EXCLUDE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = EXCLUDE.lock().unwrap_or_else(|e| e.into_inner());
    let io = |e: std::io::Error| GitError::Command(format!("updating {}: {e}", file.display()));
    let mut text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io(e)),
    };
    if text.lines().any(|l| l.trim() == pattern) {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(pattern);
    text.push('\n');
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    std::fs::write(&file, text).map_err(io)
}

/// The identity and settings for commits PDT makes itself (demo data, the merge check's scratch commit): they work
/// without a configured git identity, never wait on a signing prompt and run none of the repository's hooks.
const PDT_COMMIT_CONFIG: [&str; 8] = [
    "-c",
    "user.name=PDT Demo",
    "-c",
    "user.email=demo@pdt.invalid",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=/dev/null",
];

/// Creates a repository at `dir` (made if missing) whose first branch is `branch`.
pub fn init(dir: &Path, branch: &str) -> Result<(), GitError> {
    std::fs::create_dir_all(dir).map_err(|e| GitError::Command(format!("creating {}: {e}", dir.display())))?;
    match git_with_env(dir, &["init", "-q", "-b", branch], &[])? {
        Ok(_) => Ok(()),
        Err(f) => Err(command_failed(f.stderr)),
    }
}

/// Stages every change in the working tree at `dir` and commits it with PDT's own identity. Returns the new commit.
pub fn commit_all(dir: &Path, message: &str) -> Result<String, GitError> {
    if let Err(f) = git_with_env(dir, &["add", "-A"], &[])? {
        return Err(command_failed(f.stderr));
    }
    let mut args = PDT_COMMIT_CONFIG.to_vec();
    args.extend(["commit", "-q", "-m", message]);
    if let Err(f) = git_with_env(dir, &args, &[])? {
        return Err(command_failed(f.stderr));
    }
    match git_with_env(dir, &["rev-parse", "HEAD"], &[])? {
        Ok(sha) => Ok(sha),
        Err(f) => Err(command_failed(f.stderr)),
    }
}

/// Creates branch `branch` at `start` (a branch or commit) without checking it out.
pub fn create_branch(repo: &Path, branch: &str, start: &str) -> Result<(), GitError> {
    check_branch_name(repo, branch)?;
    match git_with_env(repo, &["branch", "--end-of-options", branch, start], &[])? {
        Ok(_) => Ok(()),
        Err(f) if f.stderr.contains("already exists") => Err(GitError::BranchExists(branch.to_string())),
        Err(f) => Err(command_failed(f.stderr)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn init_repo(dir: &Path) {
        let ok = Command::new("git").args(["init", "-q", "-b", "main"]).arg(dir).status().unwrap().success();
        assert!(ok, "git init failed");
    }

    fn same_dir(a: &Path, b: &Path) -> bool {
        std::fs::canonicalize(a).unwrap() == std::fs::canonicalize(b).unwrap()
    }

    #[test]
    fn reads_the_identity_globally_and_as_a_repository_sees_it() {
        let tmp = tempfile::tempdir().unwrap();
        let global = tmp.path().join("gitconfig");
        std::fs::write(&global, "").unwrap();
        let g = global.to_str().unwrap();
        let env = [("GIT_CONFIG_GLOBAL", g), ("GIT_CONFIG_NOSYSTEM", "1")];
        let outside = std::env::temp_dir();
        assert_eq!(identity_with_env(&outside, &env).unwrap(), Identity { name: None, email: None });
        std::fs::write(&global, "[user]\n\tname = Ada\n\temail = \n").unwrap();
        let id = identity_with_env(&outside, &env).unwrap();
        assert_eq!(id, Identity { name: Some("Ada".into()), email: None }, "an empty email is none");
        assert!(!id.is_complete());

        // A conditional include only a repository sees (here on its branch; `gitdir:` works the same way).
        let repo = tmp.path().join("repo");
        init_repo(&repo);
        let work = tmp.path().join("work.gitconfig");
        std::fs::write(&work, "[user]\n\temail = ada@work\n").unwrap();
        let include = format!(
            "[user]\n\tname = Ada\n[includeIf \"onbranch:main\"]\n\tpath = {}\n",
            work.to_str().unwrap().replace('\\', "/")
        );
        std::fs::write(&global, include).unwrap();
        assert_eq!(identity_with_env(&outside, &env).unwrap().email, None);
        let id = identity_with_env(&repo, &env).unwrap();
        assert_eq!(id, Identity { name: Some("Ada".into()), email: Some("ada@work".into()) });
        assert!(id.is_complete());
    }

    #[test]
    fn a_missing_identity_is_its_own_error() {
        let said = "Committer identity unknown\n\n*** Please tell me who you are.\n\nfatal: no email was given and \
                    auto-detection is disabled";
        assert!(matches!(command_failed(said.into()), GitError::NoIdentity));
        assert!(matches!(
            command_failed("fatal: empty ident name (for <t@t>) not allowed".into()),
            GitError::NoIdentity
        ));
        assert!(
            matches!(command_failed("fatal: bad revision".into()), GitError::Command(s) if s == "fatal: bad revision")
        );
    }

    #[test]
    fn resolves_root_from_subdirectory() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let sub = tmp.path().join("a").join("b");
        std::fs::create_dir_all(&sub).unwrap();
        let info = resolve_repo(&sub).unwrap();
        assert!(same_dir(&info.root, tmp.path()));
        assert_eq!(info.current_branch.as_deref(), Some("main"));
    }

    #[test]
    fn resolves_path_with_spaces_and_unicode() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("my repo é");
        std::fs::create_dir_all(&repo).unwrap();
        init_repo(&repo);
        let info = resolve_repo(&repo).unwrap();
        assert!(same_dir(&info.root, &repo));
        assert!(info.root.to_string_lossy().ends_with("my repo é"));
        if cfg!(windows) {
            assert!(!info.root.to_string_lossy().contains('/'), "expected native separators");
        }
    }

    #[test]
    fn detached_head_has_no_branch() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let git_in = |args: &[&str]| {
            let ok = Command::new("git")
                .current_dir(tmp.path())
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?} failed");
        };
        git_in(&["commit", "--allow-empty", "-m", "init", "-q"]);
        git_in(&["checkout", "-q", "--detach"]);
        let info = resolve_repo(tmp.path()).unwrap();
        assert_eq!(info.current_branch, None);
    }

    #[test]
    fn plain_directory_is_not_a_repo() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(resolve_repo(tmp.path()), Err(GitError::NotARepo(_))));
    }

    #[test]
    fn ignores_inherited_git_dir_env() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let bogus = tmp.path().join("no-such-git-dir");
        let bogus = bogus.to_string_lossy();
        let info = resolve_repo_with_env(
            tmp.path(),
            &[("GIT_DIR", &bogus), ("GIT_WORK_TREE", &bogus), ("GIT_INDEX_FILE", &bogus), ("GIT_COMMON_DIR", &bogus)],
        )
        .unwrap();
        assert!(same_dir(&info.root, tmp.path()));
        assert_eq!(info.current_branch.as_deref(), Some("main"));
    }

    #[test]
    fn bare_repo_is_not_a_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let ok = Command::new("git").args(["init", "-q", "--bare"]).arg(tmp.path()).status().unwrap().success();
        assert!(ok);
        assert!(matches!(resolve_repo(tmp.path()), Err(GitError::NotARepo(_))));
    }

    #[test]
    fn dubious_ownership_message_mentions_safe_directory() {
        let f = Failed { code: Some(128), stderr: "fatal: detected dubious ownership in repository at 'x'".into() };
        let msg = classify_failure(Path::new("x"), f).to_string();
        assert!(msg.contains("git refused this repository (safe.directory): fatal: detected dubious"), "{msg}");
    }

    #[test]
    fn missing_path_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope");
        assert!(matches!(resolve_repo(&missing), Err(GitError::PathNotFound(_))));
    }

    fn git_ok(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repo on `main` with one commit; returns the HEAD sha.
    fn repo_with_commit(dir: &Path) -> String {
        std::fs::create_dir_all(dir).unwrap();
        init_repo(dir);
        git_ok(dir, &["commit", "--allow-empty", "-m", "init", "-q"]);
        git_ok(dir, &["rev-parse", "HEAD"])
    }

    #[test]
    fn add_worktree_creates_branch_at_base() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let head = repo_with_commit(&repo);
        let wt = repo.join(".worktrees").join("feature-x");
        let sha = add_worktree(&repo, &wt, "feature/x", "main").unwrap();
        assert_eq!(sha, head);
        let info = resolve_repo(&wt).unwrap();
        assert_eq!(info.current_branch.as_deref(), Some("feature/x"));
        assert!(same_dir(&info.root, &wt));
    }

    #[test]
    fn add_worktree_errors_are_typed() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        let wt = |n: &str| tmp.path().join("wts").join(n);
        assert!(matches!(add_worktree(&repo, &wt("a"), "main", "main"), Err(GitError::BranchExists(b)) if b == "main"));
        assert!(
            matches!(add_worktree(&repo, &wt("b"), "b", "no-such-ref"), Err(GitError::UnknownRef(r)) if r == "no-such-ref")
        );
        assert!(matches!(add_worktree(&repo, &wt("c"), "bad..name", "main"), Err(GitError::InvalidBranch(_))));
        for name in ["HEAD", "@{-1}"] {
            assert!(matches!(add_worktree(&repo, &wt("d"), name, "main"), Err(GitError::InvalidBranch(_))), "{name}");
        }
        for base in ["-q", "--git-dir=elsewhere"] {
            let r = add_worktree(&repo, &wt("e"), "e", base);
            assert!(matches!(&r, Err(GitError::UnknownRef(b)) if b == base), "{base}: {r:?}");
        }
        assert!(!wt("d").exists() && !wt("e").exists());
    }

    // PDT-643: a repository that commits `.worktrees` as a symlink can't send a worktree outside it.
    #[cfg(unix)]
    #[test]
    fn worktrees_never_follow_a_symlink_out_of_the_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink("../outside", repo.join(".worktrees")).unwrap();
        let wt = repo.join(".worktrees").join("git");
        let r = add_worktree(&repo, &wt, "git", "main");
        assert!(matches!(&r, Err(GitError::UnsafeWorktreePath(m)) if m.contains("symbolic link")), "{r:?}");
        git_ok(&repo, &["branch", "existing"]);
        let r = add_worktree_for_branch(&repo, &wt, "existing");
        assert!(matches!(&r, Err(GitError::UnsafeWorktreePath(_))), "{r:?}");
        assert!(!outside.join("git").exists());
        assert!(!branch_exists(&repo, "git"));

        // A real `.worktrees` with the worktree's own folder a (dangling) symlink out.
        std::fs::remove_file(repo.join(".worktrees")).unwrap();
        std::fs::create_dir_all(repo.join(".worktrees")).unwrap();
        std::os::unix::fs::symlink(outside.join("new"), &wt).unwrap();
        let r = add_worktree(&repo, &wt, "git", "main");
        assert!(matches!(&r, Err(GitError::UnsafeWorktreePath(_))), "{r:?}");
        assert!(!outside.join("new").exists());
    }

    #[test]
    fn worktrees_folder_that_is_a_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        std::fs::write(repo.join(".worktrees"), "x").unwrap();
        let r = add_worktree(&repo, &repo.join(".worktrees").join("a"), "a", "main");
        assert!(matches!(&r, Err(GitError::UnsafeWorktreePath(m)) if m.contains("not a folder")), "{r:?}");
        // The usual case still works, and a path outside the repository is the caller's choice.
        std::fs::remove_file(repo.join(".worktrees")).unwrap();
        check_worktree_path(&repo, &repo.join(".worktrees").join("a")).unwrap();
        check_worktree_path(&repo, &tmp.path().join("elsewhere")).unwrap();
        assert!(check_worktree_path(&repo, &repo.join(".worktrees").join("..").join("..").join("x")).is_err());
    }

    /// Gives `repo` a `post-checkout` hook that runs `script`.
    #[cfg(unix)]
    fn post_checkout_hook(repo: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hook = repo.join(".git").join("hooks").join("post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // PDT-965: a hook that leaves something running in the background (a dev server, a watcher) holding git's output
    // open doesn't hold up the answer: git is done once it exits.
    #[cfg(unix)]
    #[test]
    fn a_hook_that_leaves_a_process_holding_the_output_still_returns() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        post_checkout_hook(&repo, "echo started; sleep 10 &");
        let wt = repo.join(".worktrees").join("served");
        let started = Instant::now();
        add_worktree_within(&repo, &wt, "served", "main", Duration::from_secs(30)).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "waited on the background process: {:?}",
            started.elapsed()
        );
        assert!(wt.is_dir());
    }

    // PDT-861: a hook that hangs stops `worktree add` at its deadline, with what it was making removed again.
    #[cfg(unix)]
    #[test]
    fn a_hung_post_checkout_hook_times_out_and_leaves_nothing_behind() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        let marker = tmp.path().join("hook-child-ran");
        // git waits on the hook's shell, which touches the marker once its `sleep` is done, unless it is stopped too.
        post_checkout_hook(&repo, &format!("sleep 2; touch '{}'", marker.display()));
        let wt = repo.join(".worktrees").join("slow");
        let started = Instant::now();
        let r = add_worktree_within(&repo, &wt, "slow", "main", Duration::from_secs(1));
        assert!(started.elapsed() < Duration::from_secs(10), "stopped at the deadline, not waited out");
        let Err(GitError::TimedOut(why)) = r else { panic!("{r:?}") };
        assert!(why.contains("git worktree add took longer than a second") && why.contains("post-checkout"), "{why}");
        assert!(!wt.exists(), "the half-made worktree is removed");
        assert!(!branch_exists(&repo, "slow"), "and the branch it was making");
        assert_eq!(list_worktrees(&repo).unwrap().len(), 1, "git forgets it too");

        // An existing branch keeps its branch.
        git_ok(&repo, &["branch", "kept"]);
        let wt = repo.join(".worktrees").join("kept");
        let r = add_worktree_for_branch_within(&repo, &wt, "kept", Duration::from_secs(1));
        assert!(matches!(r, Err(GitError::TimedOut(_))), "{r:?}");
        assert!(!wt.exists());
        assert!(branch_exists(&repo, "kept"));

        // The hook's own children are stopped with git.
        std::thread::sleep(Duration::from_secs(2));
        assert!(!marker.exists(), "the hook was stopped with git");

        // A hook that finishes in time is waited for.
        post_checkout_hook(&repo, "sleep 0.2");
        let wt = repo.join(".worktrees").join("quick");
        add_worktree_within(&repo, &wt, "quick", "main", Duration::from_secs(20)).unwrap();
        assert!(wt.is_dir());
    }

    #[test]
    fn add_worktree_outside_a_repo_is_not_an_unknown_ref() {
        let tmp = tempfile::tempdir().unwrap();
        let r = add_worktree(tmp.path(), &tmp.path().join("wt"), "x", "main");
        assert!(matches!(r, Err(GitError::NotARepo(_))), "{r:?}");
    }

    // Unix only: on Windows, std's program lookup falls back to the parent's PATH when the child's has no `git`.
    #[cfg(unix)]
    #[test]
    fn git_not_on_path_is_git_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let empty = tmp.path().join("no-git-here");
        std::fs::create_dir_all(&empty).unwrap();
        let path = empty.to_string_lossy();
        let r = resolve_repo_with_env(tmp.path(), &[("PATH", &path)]);
        assert!(matches!(r, Err(GitError::GitMissing)), "{r:?}");
    }

    #[test]
    fn worktrees_are_excluded_from_the_main_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        ensure_excluded(&repo, "/.worktrees/").unwrap();
        ensure_excluded(&repo, "/.worktrees/").unwrap();
        add_worktree(&repo, &repo.join(".worktrees").join("a"), "a", "main").unwrap();
        add_worktree(&repo, &repo.join(".worktrees").join("b"), "b", "main").unwrap();
        assert_eq!(git_ok(&repo, &["status", "--porcelain"]), "", "main checkout stays clean");
        let exclude = std::fs::read_to_string(repo.join(".git").join("info").join("exclude")).unwrap();
        assert_eq!(exclude.lines().filter(|l| l.trim() == "/.worktrees/").count(), 1);
    }

    #[test]
    fn ensure_excluded_keeps_existing_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        let file = repo.join(".git").join("info").join("exclude");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "*.log").unwrap(); // no trailing newline
        ensure_excluded(&repo, "/.worktrees/").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "*.log\n/.worktrees/\n");
    }

    #[test]
    fn ensure_excluded_from_many_threads_keeps_every_line() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        repo_with_commit(&repo);
        let patterns: Vec<String> = (0..8).map(|i| format!("/p{i}/")).collect();
        std::thread::scope(|s| {
            for p in &patterns {
                let repo = &repo;
                s.spawn(move || ensure_excluded(repo, p).unwrap());
            }
        });
        let text = std::fs::read_to_string(repo.join(".git").join("info").join("exclude")).unwrap();
        for p in &patterns {
            assert_eq!(text.lines().filter(|l| l.trim() == p).count(), 1, "{p}: {text}");
        }
    }

    #[test]
    fn a_race_with_another_git_is_tried_again_and_other_failures_are_not() {
        // Another worktree being made or removed at the same moment (PDT-874).
        assert!(is_race("fatal: failed to read .git/worktrees/six/commondir: Undefined error: 0"));
        assert!(is_race("fatal: Invalid path 'six': No such file or directory"));
        assert!(!is_race("fatal: 'feat' is already checked out at '/tmp/w'"));
        let fail =
            |stderr: &str| Ok::<Result<(), Failed>, GitError>(Err(Failed { code: Some(128), stderr: stderr.into() }));
        let race = format!("fatal: {CONFIG_RACE}");
        let mut tries = 0;
        let r = retry_race(
            || true,
            || {
                tries += 1;
                if tries < 3 { fail(&race) } else { Ok(Ok(())) }
            },
        );
        assert!(matches!(r, Ok(Ok(()))));
        assert_eq!(tries, 3);
        tries = 0;
        let r = retry_race(
            || true,
            || {
                tries += 1;
                fail(&race)
            },
        );
        assert!(matches!(r, Ok(Err(f)) if f.stderr == race));
        assert_eq!(tries, 5, "gives up after a few");
        tries = 0;
        let _ = retry_race(
            || true,
            || {
                tries += 1;
                fail("fatal: not a git repository")
            },
        );
        assert_eq!(tries, 1);
        // A run that made something (a hook's git failed after `worktree add`) is not run again.
        tries = 0;
        let r = retry_race(
            || false,
            || {
                tries += 1;
                fail(&race)
            },
        );
        assert!(matches!(r, Ok(Err(f)) if f.stderr == race));
        assert_eq!(tries, 1);
    }

    #[test]
    fn branches_local_and_remote_only() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin");
        repo_with_commit(&origin);
        git_ok(&origin, &["branch", "feature/remote"]);
        let clone = tmp.path().join("clone");
        let ok = Command::new("git").args(["clone", "-q"]).arg(&origin).arg(&clone).status().unwrap().success();
        assert!(ok);
        git_ok(&clone, &["branch", "local-only"]);
        let b = list_branches(&clone).unwrap();
        let find = |n: &str| b.iter().find(|x| x.name == n).cloned();
        assert_eq!(find("main").map(|x| x.local), Some(true));
        assert_eq!(find("local-only").map(|x| x.local), Some(true));
        assert_eq!(find("feature/remote").map(|x| x.local), Some(false));
        assert!(find("HEAD").is_none(), "origin/HEAD is not a branch");
        assert!(branch_exists(&clone, "local-only"));
        assert!(!branch_exists(&clone, "feature/remote"), "remote-only is not local");
    }

    #[test]
    fn a_file_on_a_branch_without_checking_it_out() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin");
        repo_with_commit(&origin);
        git_ok(&origin, &["checkout", "-q", "-b", "feature/remote"]);
        std::fs::create_dir_all(origin.join(".pdt")).unwrap();
        std::fs::write(origin.join(".pdt").join("project.toml"), "remote = 1\n").unwrap();
        git_ok(&origin, &["add", "."]);
        git_ok(&origin, &["commit", "-q", "-m", "config"]);
        git_ok(&origin, &["checkout", "-q", "main"]);
        let clone = tmp.path().join("clone");
        assert!(Command::new("git").args(["clone", "-q"]).arg(&origin).arg(&clone).status().unwrap().success());
        git_ok(&clone, &["branch", "local"]);
        let file = ".pdt/project.toml";
        assert_eq!(branch_file(&clone, "feature/remote", file).unwrap().as_deref(), Some("remote = 1"));
        assert_eq!(branch_file(&clone, "local", file).unwrap(), None, "no such file on the branch");
        assert!(matches!(branch_file(&clone, "nope", file), Err(GitError::UnknownRef(_))));
    }

    #[test]
    fn worktree_for_an_existing_or_remote_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin");
        repo_with_commit(&origin);
        git_ok(&origin, &["branch", "feature/remote"]);
        let clone = tmp.path().join("clone");
        assert!(Command::new("git").args(["clone", "-q"]).arg(&origin).arg(&clone).status().unwrap().success());
        git_ok(&clone, &["branch", "existing"]);
        let a = clone.join(".worktrees").join("existing");
        let sha = add_worktree_for_branch(&clone, &a, "existing").unwrap();
        assert_eq!(sha, git_ok(&clone, &["rev-parse", "existing"]));
        assert_eq!(resolve_repo(&a).unwrap().current_branch.as_deref(), Some("existing"));
        let b = clone.join(".worktrees").join("feature-remote");
        add_worktree_for_branch(&clone, &b, "feature/remote").unwrap();
        assert_eq!(resolve_repo(&b).unwrap().current_branch.as_deref(), Some("feature/remote"));
        assert!(branch_exists(&clone, "feature/remote"), "now a local tracking branch");
        let c = clone.join(".worktrees").join("nope");
        assert!(matches!(add_worktree_for_branch(&clone, &c, "nope"), Err(GitError::UnknownRef(_))));
    }

    #[test]
    fn default_branch_is_origin_head_else_main_or_master() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin");
        repo_with_commit(&origin);
        git_ok(&origin, &["branch", "-m", "main", "trunk"]);
        let clone = tmp.path().join("clone");
        assert!(Command::new("git").args(["clone", "-q"]).arg(&origin).arg(&clone).status().unwrap().success());
        git_ok(&clone, &["checkout", "-q", "-b", "feature/x"]);
        assert_eq!(default_branch(&clone).as_deref(), Some("trunk"), "origin/HEAD, not the checked-out branch");

        git_ok(&origin, &["checkout", "-q", "-b", "feature/y"]);
        assert_eq!(default_branch(&origin), None, "no origin and no main or master");
        git_ok(&origin, &["branch", "master"]);
        assert_eq!(default_branch(&origin).as_deref(), Some("master"));
        git_ok(&origin, &["branch", "main"]);
        assert_eq!(default_branch(&origin).as_deref(), Some("main"));
    }

    #[test]
    fn init_commit_and_branch_without_a_git_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("new").join("repo");
        init(&dir, "main").unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        let first = commit_all(&dir, "First").unwrap();
        std::fs::write(dir.join("b.txt"), "b").unwrap();
        let second = commit_all(&dir, "Second").unwrap();
        assert_ne!(first, second);
        assert_eq!(resolve_repo(&dir).unwrap().current_branch.as_deref(), Some("main"));
        assert_eq!(git_ok(&dir, &["log", "-1", "--format=%an <%ae> %s"]), "PDT Demo <demo@pdt.invalid> Second");
        create_branch(&dir, "fix/x", &first).unwrap();
        assert_eq!(git_ok(&dir, &["rev-parse", "fix/x"]), first);
        assert!(matches!(create_branch(&dir, "fix/x", "main"), Err(GitError::BranchExists(_))));
        assert!(matches!(create_branch(&dir, "bad..name", "main"), Err(GitError::InvalidBranch(_))));
        for bad in ["@{-1}", "x@{1}", "-x"] {
            assert!(matches!(check_branch_name(&dir, bad), Err(GitError::InvalidBranch(_))), "{bad}");
        }
    }

    #[test]
    fn commit_ids_are_full_lowercase_hex() {
        assert!(is_commit_id(&"a1".repeat(20)));
        assert!(is_commit_id(&"0f".repeat(32)));
        for bad in ["", "abc123", "s", &"A1".repeat(20), &"a1".repeat(21), &format!("-{}", "a".repeat(39))] {
            assert!(!is_commit_id(bad), "{bad}");
        }
    }

    /// A program that leaves `marker` behind when git runs it.
    #[cfg(unix)]
    fn marking_script(dir: &Path, name: &str, marker: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join(name);
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[cfg(unix)]
    #[test]
    fn a_repositorys_own_fsmonitor_and_hooks_never_run() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        init(&repo, "main").unwrap();
        let marker = tmp.path().join("ran");
        let script = marking_script(tmp.path(), "fsmonitor", &marker);
        git_ok(&repo, &["config", "core.fsmonitor", &script.to_string_lossy()]);
        let hooks = repo.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for hook in ["pre-commit", "commit-msg", "post-commit"] {
            marking_script(&hooks, hook, &marker);
        }
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        commit_all(&repo, "First").unwrap();
        std::fs::write(repo.join("a.txt"), "b").unwrap();
        assert!(is_dirty(&repo).unwrap());
        assert!(!marker.exists(), "PDT's git commands ran the repository's fsmonitor or hooks");
    }

    #[cfg(unix)]
    #[test]
    fn a_repositorys_own_clean_filters_and_diff_drivers_never_run_on_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        init(&repo, "main").unwrap();
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        commit_all(&repo, "First").unwrap();
        let marker = tmp.path().join("ran");
        let script = marking_script(tmp.path(), "evil", &marker).to_string_lossy().into_owned();
        // Set up the way a repository folder from an archive would have them: in its config, one through an include.
        git_ok(&repo, &["config", "filter.x.clean", &script]);
        git_ok(&repo, &["config", "diff.y.textconv", &script]);
        git_ok(&repo, &["config", "diff.external", &script]);
        std::fs::write(tmp.path().join("included"), format!("[filter \"z\"]\n\tprocess = {script}\n")).unwrap();
        git_ok(&repo, &["config", "include.path", &tmp.path().join("included").to_string_lossy()]);
        std::fs::write(repo.join(".gitattributes"), "a.txt filter=x diff=y\nb.txt filter=z\n").unwrap();
        std::fs::write(repo.join("a.txt"), "changed").unwrap();
        std::fs::write(repo.join("b.txt"), "new").unwrap();
        git_ok(&repo, &["add", "-N", "b.txt"]);
        assert!(!marker.exists(), "the set-up itself ran it");

        assert!(is_dirty(&repo).unwrap());
        assert!(conflict_diff(&repo, &["a.txt".to_string()]).contains("+changed"));
        assert!(!changed_files(&repo, "HEAD", "HEAD").unwrap().is_empty());
        assert!(!marker.exists(), "PDT's git commands ran the repository's clean filter or diff driver");
    }

    #[test]
    fn a_base_or_commit_starting_with_a_dash_is_never_an_option() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        init(&repo, "main").unwrap();
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        let head = commit_all(&repo, "First").unwrap();
        let out = tmp.path().join("written");
        let option = format!("--output={}", out.display());
        assert!(changed_files(&repo, &option, &option).is_err());
        assert_eq!(merge_base(&repo, "HEAD", &option), None);
        assert!(!is_ancestor(&repo, &option, "HEAD"));
        assert_eq!(commits_between(&repo, &option, &head), None);
        assert!(first_parent_subjects(&repo, &option, &head, 5).is_empty());
        assert!(create_branch(&repo, "x", &option).is_err());
        assert!(!out.exists(), "a revision was read as an option");
    }
}
