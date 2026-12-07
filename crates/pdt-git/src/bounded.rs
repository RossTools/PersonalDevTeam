//! git commands that run the repository's own code (PDT-861): `git worktree add` runs the `post-checkout` hook (a
//! husky or lefthook `pnpm install`) and Git LFS's smudge filter (a download), which may take any time or hang. They
//! run with no prompts and no input, and are killed, with what they started, after a deadline.

use crate::{Failed, GitError, PDT_GIT_CONFIG};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long `git worktree add` may take, hooks and LFS downloads included, before it is stopped.
pub const WORKTREE_ADD_TIMEOUT: Duration = Duration::from_secs(180);

/// Runs `git -C dir args…` like [`crate::git_with_env`], with no prompts (`GIT_TERMINAL_PROMPT=0`) and no input,
/// killed with everything it started after `timeout`: then [`GitError::TimedOut`]. Run again on git's config race only
/// while `untouched` says the failed run made nothing (`crate::retry_config_race`).
pub(crate) fn git_bounded(
    dir: &Path,
    args: &[&str],
    timeout: Duration,
    untouched: &dyn Fn() -> bool,
) -> Result<Result<String, Failed>, GitError> {
    crate::retry_config_race(untouched, || bounded_once(dir, args, timeout))
}

fn bounded_once(dir: &Path, args: &[&str], timeout: Duration) -> Result<Result<String, Failed>, GitError> {
    let mut cmd = Command::new("git");
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C").env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    cmd.args(PDT_GIT_CONFIG).arg("-C").arg(dir).args(args);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own process group, so a timeout ends the hook's children too (a `pnpm install` outlives a killed git).
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { GitError::GitMissing } else { GitError::Command(e.to_string()) }
    })?;
    // Each pipe on its own thread, so a chatty hook can't fill one and stall the wait; left behind on a timeout.
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut s);
            }
            s
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                kill_all(&mut child);
                let what = args.iter().take(2).copied().collect::<Vec<_>>().join(" ");
                return Err(GitError::TimedOut(format!(
                    "git {what} took longer than {}, so PDT stopped it: a post-checkout hook or a Git LFS download \
                     may be hanging",
                    crate::cloning::in_words(timeout)
                )));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                kill_all(&mut child);
                return Err(GitError::Command(e.to_string()));
            }
        }
    };
    let stdout = stdout.join().unwrap_or_default();
    let mut stderr = stderr.join().unwrap_or_default().trim().to_string();
    if status.success() {
        return Ok(Ok(stdout.trim_end_matches(['\r', '\n']).to_string()));
    }
    let code = status.code();
    if stderr.is_empty() {
        stderr = match code {
            Some(c) => format!("git exited with code {c}"),
            None => "git was terminated by a signal".to_string(),
        };
    }
    Ok(Err(Failed { code, stderr }))
}

/// Ends git and what it started: its process group, or on Windows its process tree.
fn kill_all(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: signals the process group git leads (made above); no memory is involved.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    crate::cloning::kill_tree(child);
    let _ = child.kill();
    let _ = child.wait();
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
