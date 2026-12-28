//! Talking to a remote (PDT-245): fetch and push with no prompts, killed after a timeout. Credentials are the user's
//! own (ssh keys, a credential helper); a question for them fails the command instead of waiting. The repository's own
//! credential helper, askpass, proxy and upload or receive pack run once the user approves them (`repo_commands`).

use crate::{GitError, PDT_GIT_CONFIG};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// How long a fetch may take when a failure just means using the local refs and someone waits on it (Start).
pub const QUICK_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a fetch or push may take while someone waits on it (a pull, Stop deleting the remote branch).
pub const REMOTE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a fetch or push may take in background work (a workflow's conflict step, the local forge).
pub const BACKGROUND_REMOTE_TIMEOUT: Duration = Duration::from_secs(120);

/// How a command against a remote ended.
pub(crate) struct RemoteOutput {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `git -C repo args…` with no prompts (`GIT_TERMINAL_PROMPT=0`, ssh in batch mode, no credential window), killed
/// with what it started (ssh, a credential helper) after `timeout`: then [`GitError::TimedOut`].
pub(crate) fn run_remote(repo: &Path, args: &[&str], timeout: Duration) -> Result<RemoteOutput, GitError> {
    let mut cmd = remote_command(repo, args, &crate::ssh::ssh_command(Some(repo)));
    let started = std::time::SystemTime::now();
    let Some(done) = crate::bounded::wait_bounded(&mut cmd, timeout)? else {
        crate::bounded::remove_left_locks(repo, started);
        let args: Vec<&str> = args.iter().take_while(|a| **a != "--end-of-options").copied().collect();
        return Err(crate::bounded::timed_out(&args, timeout, "the remote or a credential helper isn't answering"));
    };
    Ok(RemoteOutput {
        ok: done.status.success(),
        stdout: String::from_utf8_lossy(&done.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&done.stderr).into_owned(),
    })
}

/// `git -C repo args…` against a remote, with no prompts and `ssh` as `GIT_SSH_COMMAND`.
fn remote_command(repo: &Path, args: &[&str], ssh: &str) -> Command {
    let mut cmd = Command::new("git");
    cmd.env("LC_ALL", "C")
        .env("LANGUAGE", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        // Git Credential Manager shows its own window, which `GIT_TERMINAL_PROMPT=0` doesn't stop (as a clone).
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Always set: without it git takes the repository's own `core.sshCommand` before `GIT_SSH`.
        .env("GIT_SSH_COMMAND", ssh);
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    let guarded = crate::repo_commands::guard(&mut cmd, repo, args);
    cmd.args(PDT_GIT_CONFIG).args(["-c", "credential.interactive=never"]).arg("-C").arg(repo).args(&guarded);
    cmd
}

/// What [`push`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushOutcome {
    Pushed,
    /// The remote has commits the push would lose (it moved on): fetch, catch up and push again. The text is git's.
    Rejected(String),
}

/// `git push <remote> <refspecs…>` with no prompts, killed after `timeout`. A push the remote refuses as not a
/// fast-forward is [`PushOutcome::Rejected`]; any other failure (no such remote, no access, a hook said no) is an Err.
pub fn push(repo: &Path, remote: &str, refspecs: &[&str], timeout: Duration) -> Result<PushOutcome, GitError> {
    let mut args = vec!["push", "--porcelain", "--end-of-options", remote];
    args.extend(refspecs);
    let out = run_remote(repo, &args, timeout)?;
    if out.ok {
        return Ok(PushOutcome::Pushed);
    }
    // `--porcelain`: a ref the remote refused is `!\t<from>:<to>\t[rejected] (fetch first)` (or `(non-fast-forward)`);
    // `[remote rejected]` is a hook's no, which fetching can't fix.
    let rejected: Vec<&str> = out.stdout.lines().filter(|l| l.starts_with('!') && l.contains("\t[rejected]")).collect();
    if !rejected.is_empty() {
        return Ok(PushOutcome::Rejected(rejected.join("\n")));
    }
    let why = [out.stderr.trim(), out.stdout.trim()].into_iter().find(|s| !s.is_empty()).unwrap_or("git push failed");
    Err(GitError::Command(why.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, file: &str) -> String {
        std::fs::write(dir.join(file), file).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", file]);
        git(dir, &["rev-parse", "HEAD"])
    }

    /// A bare remote and two clones of it on `main`. Returns (remote, mine, theirs).
    fn setup(tmp: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let remote = tmp.join("remote.git");
        git(tmp, &["init", "-q", "--bare", "-b", "main", remote.to_str().unwrap()]);
        let mine = tmp.join("mine");
        git(tmp, &["init", "-q", "-b", "main", mine.to_str().unwrap()]);
        commit(&mine, "a.txt");
        git(&mine, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&mine, &["push", "-q", "origin", "main"]);
        let theirs = tmp.join("theirs");
        git(tmp, &["clone", "-q", remote.to_str().unwrap(), theirs.to_str().unwrap()]);
        (remote, mine, theirs)
    }

    #[test]
    fn pushes_and_tells_a_rejected_push_from_a_failed_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (remote, mine, theirs) = setup(tmp.path());
        let t = REMOTE_TIMEOUT;
        let b = commit(&mine, "b.txt");
        assert_eq!(push(&mine, "origin", &["refs/heads/main:refs/heads/main"], t).unwrap(), PushOutcome::Pushed);
        assert_eq!(git(&remote, &["rev-parse", "main"]), b);

        // The remote moves on: the next push is refused, and a fetch catches up.
        git(&theirs, &["pull", "-q", "--ff-only"]);
        let c = commit(&theirs, "c.txt");
        git(&theirs, &["push", "-q", "origin", "main"]);
        commit(&mine, "e.txt");
        match push(&mine, "origin", &["refs/heads/main:refs/heads/main"], t).unwrap() {
            PushOutcome::Rejected(why) => assert!(why.contains("refs/heads/main"), "{why}"),
            other => panic!("{other:?}"),
        }
        crate::fetch(&mine, "origin", "main", t).unwrap();
        assert_eq!(crate::rev_parse(&mine, "refs/remotes/origin/main").as_deref(), Some(c.as_str()));

        assert!(push(&mine, "nowhere", &["refs/heads/main:refs/heads/main"], t).is_err(), "no such remote");
        assert!(push(&mine, "--upload-pack=x", &["main"], t).is_err(), "a remote is never an option");
    }

    /// An ssh that never answers stops the fetch at its deadline, with what git started (PDT-965).
    #[cfg(unix)]
    #[test]
    fn a_hung_ssh_is_stopped_with_the_fetch() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ssh-finished");
        let ssh = tmp.path().join("ssh");
        std::fs::write(&ssh, format!("#!/bin/sh\nsleep 2\ntouch '{}'\nexit 1\n", marker.display())).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", repo.to_str().unwrap()]);
        git(&repo, &["remote", "add", "origin", "ssh://git@example.invalid/o/r.git"]);

        let mut cmd = remote_command(&repo, &["fetch", "origin"], ssh.to_str().unwrap());
        let started = Instant::now();
        let done = crate::bounded::wait_bounded(&mut cmd, Duration::from_secs(1)).unwrap();
        assert!(done.is_none(), "timed out");
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        std::thread::sleep(Duration::from_secs(2));
        assert!(!marker.exists(), "ssh was stopped with git");

        let args = ["fetch", "--quiet"];
        let e = crate::bounded::timed_out(&args, Duration::from_secs(1), "the remote isn't answering");
        assert_eq!(e.to_string(), "git fetch took longer than a second, so PDT stopped it: the remote isn't answering");
    }

    /// A repository's own `core.sshCommand` is never run (PDT-919), with PDT's ssh or the user's `GIT_SSH`: one in a
    /// repository from an archive would run a command on a fetch. The stand-ins note that they ran.
    #[cfg(unix)]
    #[test]
    fn a_fetch_never_runs_the_repositorys_core_ssh_command() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let said = tmp.path().join("said");
        let ssh = bin.join("ssh");
        std::fs::write(&ssh, format!("#!/bin/sh\necho \"$@\" > '{}'\nexit 1\n", said.display())).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", repo.to_str().unwrap()]);
        git(&repo, &["remote", "add", "origin", "ssh://git@example.invalid/o/r.git"]);
        git(&repo, &["config", "core.sshCommand", &format!("{} -i work_key", ssh.display())]);

        assert!(crate::fetch(&repo, "origin", "main", REMOTE_TIMEOUT).is_err());
        assert!(!said.exists(), "the repository's core.sshCommand ran");

        // The user's `GIT_SSH` names a program that isn't ssh (plink): it runs, still not the repository's command
        // (git takes `core.sshCommand` before `GIT_SSH`, so `GIT_SSH_COMMAND` is set to the program).
        let plink = bin.join("plink");
        let plink_said = tmp.path().join("plink-said");
        std::fs::write(&plink, format!("#!/bin/sh\necho \"$@\" > '{}'\nexit 1\n", plink_said.display())).unwrap();
        std::fs::set_permissions(&plink, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = plink.to_str().unwrap().to_string();
        let ssh_command = crate::ssh::choose(None, || None, Some(program.clone()));
        let out = remote_command(&repo, &["fetch", "origin"], &ssh_command).env("GIT_SSH", &program).output().unwrap();
        assert!(!out.status.success());
        assert!(!said.exists(), "the repository's core.sshCommand ran");
        let plink_said = std::fs::read_to_string(&plink_said).expect("the user's GIT_SSH ran");
        assert!(plink_said.contains("example.invalid"), "{plink_said}");
    }
}
