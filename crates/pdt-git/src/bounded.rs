//! git commands that run the repository's own code (PDT-861, PDT-965): `git worktree add` runs the `post-checkout`
//! hook (a husky or lefthook `pnpm install`) and Git LFS's smudge filter (a download); a merge or a commit runs hooks,
//! merge drivers and commit signing (gpg or ssh, which may wait on a passphrase); a fetch or push runs ssh and
//! credential helpers. Any of them may take any time or hang. They run with no prompts and no input, in a process
//! group of their own, and are stopped, with what they started, after a deadline: asked to end first (SIGTERM), so git
//! removes its lock files itself, then killed. What a killed git still left (`index.lock`, a ref's lock) is removed
//! after (PDT-997), or every later git in the checkout fails with "Another git process seems to be running".

use crate::{Failed, GitError, PDT_GIT_CONFIG};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

/// How long `git worktree add` may take, hooks and LFS downloads included, before it is stopped.
pub const WORKTREE_ADD_TIMEOUT: Duration = Duration::from_secs(180);
/// How long a merge, a commit or a fast-forward of a checkout may take, its hooks, merge drivers and signing
/// included, before it is stopped.
pub const MERGE_TIMEOUT: Duration = Duration::from_secs(180);
/// How long `git merge-tree` may take working out what a merge would do (the repository's merge drivers run in it).
/// Previews are asked for again and again, so a stuck one is given up on sooner.
pub const MERGE_PREVIEW_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the output is waited for once git has exited. A hook that started something in the background (a dev
/// server, a watcher) leaves it holding git's stdout and stderr open: what came before git exited is all there is.
const AFTER_EXIT: Duration = Duration::from_secs(1);

/// How long git is given at its deadline to end on SIGTERM (removing its lock files) before it is killed.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(2);

/// What a git that ran to the end said.
pub(crate) struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Starts `cmd` with no input, in a process group of its own, and waits for it until `timeout`: `None` when it ran
/// past it and was stopped with everything it started (a hook's children, ssh, a credential helper, a merge driver).
/// What it left in `cleans`'s repository is removed then ([`remove_left_behind`]).
pub(crate) fn wait_bounded(
    cmd: &mut Command,
    timeout: Duration,
    cleans: Option<&Path>,
) -> Result<Option<Finished>, GitError> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own process group, so a timeout ends the hook's children too (a `pnpm install` outlives a killed git).
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let deadline = Instant::now() + timeout;
    let started = SystemTime::now();
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { GitError::GitMissing } else { GitError::Command(e.to_string()) }
    })?;
    // Each pipe on its own thread, so a chatty hook can't fill one and stall the wait; what they read comes over a
    // channel, so a pipe something else still holds open never holds up the answer. Left behind when they block.
    let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
    let read = |pipe: Option<Box<dyn Read + Send>>, is_err: bool| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let Some(mut p) = pipe else { return };
            let mut buf = [0u8; 8192];
            while let Ok(n) = p.read(&mut buf) {
                if n == 0 || tx.send((is_err, buf[..n].to_vec())).is_err() {
                    return;
                }
            }
        });
    };
    read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), false);
    read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>), true);
    drop(tx);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut keep = |(is_err, bytes): (bool, Vec<u8>)| if is_err { stderr.extend(bytes) } else { stdout.extend(bytes) };
    let mut open = true;
    let status = loop {
        if open {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(chunk) => keep(chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => open = false,
            }
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let killed = stop(&mut child);
                if let Some(dir) = cleans {
                    remove_left_behind(dir, started, killed);
                }
                return Ok(None);
            }
            Ok(None) => {}
            Err(e) => {
                crate::cloning::kill_tree(&mut child);
                return Err(GitError::Command(e.to_string()));
            }
        }
    };
    let until = deadline.min(Instant::now() + AFTER_EXIT);
    while open {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(chunk) => keep(chunk),
            Err(_) => open = false,
        }
    }
    Ok(Some(Finished { status, stdout, stderr }))
}

/// Asks git's process group to end (SIGTERM: git removes its lock files on it), gives it [`GRACE`], then kills what
/// is left of the group. Whether git itself had to be killed, so its locks may be left: on Windows always, the tree
/// is killed at once (`taskkill /F`).
fn stop(child: &mut Child) -> bool {
    #[cfg(unix)]
    let killed = match libc::pid_t::try_from(child.id()) {
        Ok(pid) => {
            // SAFETY: signals a process group; no memory is involved.
            unsafe {
                libc::kill(-pid, libc::SIGTERM);
            }
            let until = Instant::now() + GRACE;
            loop {
                match child.try_wait() {
                    Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
                    Ok(Some(_)) => break false,
                    _ => break true,
                }
            }
        }
        Err(_) => true,
    };
    #[cfg(not(unix))]
    let killed = true;
    // Also when git has ended: a hook's child that ignores SIGTERM still holds the group.
    crate::cloning::kill_tree(child);
    killed
}

/// Removes what a git stopped at its deadline in `dir` left behind, made since `since` (when it started): the merge's
/// temporary files at the top of the worktree (`.merge_file_*`, left even on SIGTERM), and, when it was `killed`, the
/// locks it could have held: the top-level ones in its own git folder (`index.lock`, `HEAD.lock`, `ORIG_HEAD.lock`),
/// the repository's `packed-refs.lock` and refs' (`refs/heads/main.lock`). A git that ended on SIGTERM removed its
/// own; older ones aren't its own; and a linked worktree's command never takes the main checkout's (its
/// `index.lock`, `config.lock`), which a git running there now may hold. Best effort: the error the caller reports is
/// the timeout.
pub(crate) fn remove_left_behind(dir: &Path, since: SystemTime, killed: bool) {
    // A second's leeway for file systems that keep times in whole seconds.
    let since = since - Duration::from_secs(1);
    let made_since = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|t| t >= since);
    let mut left = Vec::new();
    let dirs = if killed {
        crate::run(dir, &["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"]).unwrap_or_default()
    } else {
        String::new()
    };
    let dirs: Vec<PathBuf> = dirs.lines().map(PathBuf::from).collect();
    if let Some(own) = dirs.first() {
        left.extend(files_in(own).into_iter().filter(|p| has_name(p, |n| n.ends_with(".lock"))));
    }
    if let Some(common) = dirs.get(1) {
        left.push(common.join("packed-refs.lock"));
        locks_under(&common.join("refs"), &mut left);
    }
    if let Ok(top) = crate::run(dir, &["rev-parse", "--path-format=absolute", "--show-toplevel"]) {
        let top = PathBuf::from(top);
        left.extend(files_in(&top).into_iter().filter(|p| has_name(p, |n| n.starts_with(".merge_file_"))));
    }
    for p in left.into_iter().filter(|p| made_since(p)) {
        let _ = std::fs::remove_file(&p);
    }
}

/// The files (not folders) right in `dir`.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path()).collect()
}

fn has_name(p: &Path, f: impl Fn(&str) -> bool) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(f)
}

/// The `*.lock` files anywhere under `dir`.
fn locks_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => locks_under(&e.path(), out),
            Ok(t) if t.is_file() && has_name(&e.path(), |n| n.ends_with(".lock")) => out.push(e.path()),
            _ => {}
        }
    }
}

/// The error for a git that ran past `timeout`: what it was (`git merge`), and what may have been `hanging`.
pub(crate) fn timed_out(args: &[&str], timeout: Duration, hanging: &str) -> GitError {
    GitError::TimedOut(format!(
        "git {} took longer than {}, so PDT stopped it: {hanging}",
        what(args),
        crate::cloning::in_words(timeout)
    ))
}

/// The git command in `args` (`merge`, `worktree add`), past any `-c key=value` and without its options.
fn what(args: &[&str]) -> String {
    let at = crate::repo_config::subcommand(args).and_then(|s| args.iter().position(|a| *a == s)).unwrap_or(0);
    args[at..].iter().take_while(|a| !a.starts_with('-')).take(2).copied().collect::<Vec<_>>().join(" ")
}

/// What a worktree add waits on.
pub(crate) const HANGING_CHECKOUT: &str = "a post-checkout hook or a Git LFS download may be hanging";
/// What a merge or a commit waits on.
pub(crate) const HANGING_MERGE: &str =
    "a hook, a merge driver or commit signing (a gpg or ssh passphrase) may be hanging";

/// Runs `git -C dir args…` like [`crate::git_with_env`], with no prompts (`GIT_TERMINAL_PROMPT=0`) and no input,
/// killed with everything it started after `timeout`: then [`GitError::TimedOut`], saying what may be `hanging`. Run
/// again on a race with another git only while `untouched` says the failed run made nothing (`crate::retry_race`).
pub(crate) fn git_bounded(
    dir: &Path,
    args: &[&str],
    timeout: Duration,
    hanging: &str,
    untouched: &dyn Fn() -> bool,
) -> Result<Result<String, Failed>, GitError> {
    crate::retry_race(untouched, || bounded_once(dir, args, timeout, hanging))
}

/// [`git_bounded`], its output, or Err with git's stderr when it fails.
pub(crate) fn run_bounded(dir: &Path, args: &[&str], timeout: Duration, hanging: &str) -> Result<String, GitError> {
    git_bounded(dir, args, timeout, hanging, &|| true)?.map_err(|f| crate::command_failed(f.stderr))
}

fn bounded_once(
    dir: &Path,
    args: &[&str],
    timeout: Duration,
    hanging: &str,
) -> Result<Result<String, Failed>, GitError> {
    let mut cmd = Command::new("git");
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C").env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    // As `git_once` does: the repository's merge drivers run once the user approves them (PDT-935).
    crate::repo_config::guard_worktree_read(&mut cmd, dir, args);
    let guarded = crate::repo_commands::guard(&mut cmd, dir, args);
    cmd.args(PDT_GIT_CONFIG).arg("-C").arg(dir).args(&guarded);
    let Some(done) = wait_bounded(&mut cmd, timeout, Some(dir))? else { return Err(timed_out(args, timeout, hanging)) };
    if done.status.success() {
        let stdout = String::from_utf8_lossy(&done.stdout);
        return Ok(Ok(stdout.trim_end_matches(['\r', '\n']).to_string()));
    }
    let code = done.status.code();
    let mut stderr = String::from_utf8_lossy(&done.stderr).trim().to_string();
    if stderr.is_empty() {
        stderr = match code {
            Some(c) => format!("git exited with code {c}"),
            None => "git was terminated by a signal".to_string(),
        };
    }
    Ok(Err(Failed { code, stderr }))
}

/// Removes what a `git worktree add` cut short left: the worktree's folder and git's record of it, and `branch` when
/// the command was making it. Best effort: the error the caller reports is the timeout.
pub(crate) fn undo_worktree_add(repo: &Path, path: &Path, branch: Option<&str>) {
    // `--force` twice: git keeps a worktree it is still making locked ("initializing").
    let p = path.to_string_lossy();
    let removed =
        matches!(crate::git_with_env(repo, &["worktree", "remove", "--force", "--force", &p], &[]), Ok(Ok(_)));
    if !removed && path.exists() {
        let _ = std::fs::remove_dir_all(path);
    }
    let _ = crate::prune_worktrees(repo);
    if let Some(b) = branch {
        let _ = crate::delete_branch(repo, b);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// An approved merge driver that hangs stops the merge at its deadline, with the driver's own children.
    #[test]
    fn a_hung_merge_driver_times_out() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "user.email", "t@t"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("f"), "base\n").unwrap();
        git(&repo, &["add", "f"]);
        git(&repo, &["commit", "-qm", "base"]);
        git(&repo, &["branch", "topic"]);
        std::fs::write(repo.join("f"), "main\n").unwrap();
        git(&repo, &["commit", "-qam", "main"]);
        git(&repo, &["checkout", "-q", "topic"]);
        std::fs::write(repo.join("f"), "topic\n").unwrap();
        git(&repo, &["commit", "-qam", "topic"]);
        git(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join(".git/info/attributes"), "* merge=slow\n").unwrap();
        let marker = tmp.path().join("driver-finished");
        git(&repo, &["config", "merge.slow.driver", &format!("sleep 2; touch '{}'", marker.display())]);
        crate::allow_repo_commands(&repo, crate::repo_commands(&repo));

        let started = Instant::now();
        let r = run_bounded(&repo, &["merge", "--no-edit", "topic"], Duration::from_secs(1), HANGING_MERGE);
        assert!(started.elapsed() < Duration::from_secs(2), "stopped at the deadline: {:?}", started.elapsed());
        let Err(GitError::TimedOut(why)) = r else { panic!("{r:?}") };
        assert!(why.starts_with("git merge took longer than a second") && why.contains("merge driver"), "{why}");
        std::thread::sleep(Duration::from_secs(2));
        assert!(!marker.exists(), "the driver was stopped with git");
    }

    /// What a git killed at its deadline left is removed; locks from before it started, and other files, stay.
    #[test]
    fn removes_the_locks_a_killed_git_left() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
        let old = repo.join(".git/HEAD.lock");
        std::fs::File::create(&old).unwrap().set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
        let started = SystemTime::now();
        let left = [".git/index.lock", ".git/refs/heads/main.lock", ".git/packed-refs.lock", ".merge_file_a1b2c3"]
            .map(|p| repo.join(p));
        let kept = ["keep.lock", ".git/config"].map(|p| repo.join(p));
        for p in left.iter().chain(&kept) {
            std::fs::write(p, "").unwrap();
        }

        remove_left_behind(&repo, started, true);
        for p in &left {
            assert!(!p.exists(), "removed {}", p.display());
        }
        for p in kept.iter().chain([&old]) {
            assert!(p.exists(), "kept {}", p.display());
        }
    }

    /// A git that ended on SIGTERM removed its own locks: only its merge files are left to remove.
    #[test]
    fn a_git_that_ended_leaves_only_its_merge_files() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        let started = SystemTime::now();
        let (lock, merge_file) = (repo.join(".git/index.lock"), repo.join(".merge_file_a1b2c3"));
        for p in [&lock, &merge_file] {
            std::fs::write(p, "").unwrap();
        }

        remove_left_behind(&repo, started, false);
        assert!(lock.exists() && !merge_file.exists());
    }

    /// A linked worktree's command never takes the main checkout's locks: a git running there keeps them.
    #[test]
    fn a_linked_worktree_leaves_the_main_checkouts_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
        git(&repo, &["worktree", "add", "-q", "-b", "topic", wt.to_str().unwrap()]);
        let started = SystemTime::now();
        let own = repo.join(".git/worktrees/wt/index.lock");
        let ref_lock = repo.join(".git/refs/heads/topic.lock");
        let main_checkouts = ["index.lock", "config.lock", "HEAD.lock"].map(|p| repo.join(".git").join(p));
        for p in [&own, &ref_lock].into_iter().chain(&main_checkouts) {
            std::fs::write(p, "").unwrap();
        }

        remove_left_behind(&wt, started, true);
        assert!(!own.exists() && !ref_lock.exists());
        for p in &main_checkouts {
            assert!(p.exists(), "kept {}", p.display());
        }
    }

    #[test]
    fn names_the_command_without_its_options() {
        assert_eq!(what(&["-c", "core.quotepath=off", "merge-tree", "--write-tree", "a", "b"]), "merge-tree");
        assert_eq!(what(&["worktree", "add", "/p", "b"]), "worktree add");
        assert_eq!(what(&["commit", "-m", "x"]), "commit");
    }
}
