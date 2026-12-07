//! Cloning a repository (PDT-712): no prompts, git's progress as it goes, killed when it stalls or is cancelled.

use crate::{GitError, PDT_GIT_CONFIG, command_failed};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a clone may go without a word of progress before it counts as stalled and is killed. git reports
/// progress every second or so while it transfers, so only a host that stopped answering goes this long.
pub const CLONE_STALL_TIMEOUT: Duration = Duration::from_secs(300);

/// How a clone is watched: when it counts as stalled, the flag that cancels it, and who hears its progress.
pub struct CloneWatch<'a> {
    pub stall: Duration,
    pub cancel: &'a AtomicBool,
    /// Each line git reports (`Receiving objects:  45% (450/1000)`), as it comes.
    pub progress: &'a mut dyn FnMut(&str),
}

/// Clones `url` into `dest`, which must not exist yet, killed after [`CLONE_STALL_TIMEOUT`] without progress. Git
/// never prompts (a credential or host-key question fails the clone instead of hanging); the host's own credential
/// helper and SSH agent still work. A failed clone leaves no folder behind.
pub fn clone(url: &str, dest: &Path) -> Result<(), GitError> {
    let cancel = AtomicBool::new(false);
    clone_watched(url, dest, dest, CloneWatch { stall: CLONE_STALL_TIMEOUT, cancel: &cancel, progress: &mut |_| {} })
}

/// [`clone`], reporting git's progress, killed when it goes `watch.stall` without any or `watch.cancel` is set
/// ([`GitError::Cancelled`]). A clone that fails, stalls or is cancelled leaves no folder behind.
///
/// Git writes into `staging` (a folder beside `dest`, or `dest` itself), which is renamed to `dest` once the clone is
/// complete: a clone cut short (the process stopped) is never left at `dest`. A `staging` left by an earlier clone
/// is removed first.
pub fn clone_watched(url: &str, dest: &Path, staging: &Path, watch: CloneWatch<'_>) -> Result<(), GitError> {
    let ssh = match std::env::var("GIT_SSH_COMMAND") {
        Ok(own) => batch_mode(&own),
        Err(_) => "ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new".to_string(),
    };
    clone_with_ssh(url, dest, staging, &ssh, watch)
}

/// A user's own `GIT_SSH_COMMAND` with `-o BatchMode=yes` added, so ssh fails rather than asks for a passphrase or
/// password. Only when it runs ssh itself: a wrapper script or plink may not take ssh's options.
fn batch_mode(own: &str) -> String {
    let program = own.split_whitespace().next().unwrap_or("");
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).trim_matches(['"', '\'']);
    let is_ssh = name.eq_ignore_ascii_case("ssh") || name.eq_ignore_ascii_case("ssh.exe");
    if is_ssh && !own.contains("BatchMode") { format!("{own} -o BatchMode=yes") } else { own.to_string() }
}

fn clone_with_ssh(url: &str, dest: &Path, staging: &Path, ssh: &str, watch: CloneWatch<'_>) -> Result<(), GitError> {
    if dest.exists() {
        return Err(GitError::Command(format!("{} already exists", dest.display())));
    }
    let parent = dest.parent().ok_or_else(|| GitError::Command(format!("no parent folder for {}", dest.display())))?;
    std::fs::create_dir_all(parent).map_err(|e| GitError::Command(format!("creating {}: {e}", parent.display())))?;
    if staging != dest && staging.exists() {
        remove_soon(staging);
    }
    let result = run_clone(url, staging, parent, ssh, watch)
        .and_then(|()| if staging == dest { Ok(()) } else { rename_soon(staging, dest) });
    if result.is_err() {
        remove_soon(staging);
    }
    result
}

/// Removes what a failed clone left. A killed git's transport helper (ssh, git-remote-https) can still hold a file
/// open for a moment, which on Windows stops the removal: try again for a few seconds.
fn remove_soon(dest: &Path) {
    for _ in 0..20 {
        if std::fs::remove_dir_all(dest).is_ok() || !dest.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Moves a finished clone into place, trying again for a few seconds for the same reason as [`remove_soon`].
fn rename_soon(from: &Path, to: &Path) -> Result<(), GitError> {
    let mut tries = 0;
    loop {
        if to.exists() {
            return Err(GitError::Command(format!("{} already exists", to.display())));
        }
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(_) if tries < 20 => tries += 1,
            Err(e) => return Err(GitError::Command(format!("moving the clone to {}: {e}", to.display()))),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn run_clone(url: &str, dest: &Path, parent: &Path, ssh: &str, watch: CloneWatch<'_>) -> Result<(), GitError> {
    let mut cmd = Command::new("git");
    cmd.env("LC_ALL", "C")
        .env("LANGUAGE", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", ssh)
        // Git Credential Manager shows its own window, which `GIT_TERMINAL_PROMPT=0` doesn't stop.
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    cmd.args(PDT_GIT_CONFIG).args(["-c", "credential.interactive=never"]).arg("-C").arg(parent);
    cmd.args(["clone", "--progress", "--", url]).arg(dest);
    // Its own process group, so a kill ends its transport helpers too (`git-remote-https`, `index-pack`, ssh),
    // which would otherwise go on downloading into the removed folder.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { GitError::GitMissing } else { GitError::Command(e.to_string()) }
    })?;
    // git rewrites a progress line in place with `\r`: each piece between `\r`s and `\n`s is one report. Read on a
    // thread of its own, which is left behind when git is killed (a hung ssh may hold the pipe open).
    let (tx, rx) = mpsc::channel::<String>();
    if let Some(mut pipe) = child.stderr.take() {
        std::thread::spawn(move || {
            let (mut buf, mut line) = ([0u8; 4096], Vec::new());
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for &b in &buf[..n] {
                    if b == b'\r' || b == b'\n' {
                        if !line.is_empty() && tx.send(String::from_utf8_lossy(&line).trim().to_string()).is_err() {
                            return;
                        }
                        line.clear();
                    } else {
                        line.push(b);
                    }
                }
            }
            if !line.is_empty() {
                let _ = tx.send(String::from_utf8_lossy(&line).trim().to_string());
            }
        });
    }
    let mut said: Vec<String> = Vec::new();
    let mut heard = |line: String, said: &mut Vec<String>| {
        if line.is_empty() {
            return;
        }
        (watch.progress)(&line);
        // Progress lines are noise in an error; git's own words (`fatal: …`) are kept, the last of them.
        if !is_progress(&line) {
            keep_last(said, line, SAID_KEPT);
        }
    };
    let mut last_heard = Instant::now();
    let status = loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                last_heard = Instant::now();
                heard(line, &mut said);
            }
            Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {}
        }
        if watch.cancel.load(Ordering::Relaxed) {
            kill_tree(&mut child);
            return Err(GitError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if last_heard.elapsed() >= watch.stall => {
                kill_tree(&mut child);
                return Err(GitError::Command(format!("git clone stalled: no progress for {}", in_words(watch.stall))));
            }
            Ok(None) => {}
            Err(e) => {
                kill_tree(&mut child);
                return Err(GitError::Command(e.to_string()));
            }
        }
    };
    // What git said last, up to the moment it exited (the reader may still hold a line or two).
    let until = Instant::now() + Duration::from_millis(500);
    while let Ok(line) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        heard(line, &mut said);
    }
    if status.success() {
        return Ok(());
    }
    let mut why = said.join("\n");
    if why.is_empty() {
        why = match status.code() {
            Some(c) => format!("git exited with code {c}"),
            None => "git was terminated by a signal".to_string(),
        };
    }
    Err(command_failed(why))
}

/// How many of git's own lines an error keeps (the last ones: `fatal: …` comes at the end).
const SAID_KEPT: usize = 50;

fn keep_last(said: &mut Vec<String>, line: String, max: usize) {
    if said.len() >= max {
        said.drain(..=said.len() - max);
    }
    said.push(line);
}

/// Ends git and what it started along with it, and waits for git. Killing git alone leaves its transport helpers
/// going: on Unix they keep downloading into the removed folder; on Windows the git it runs (Git for Windows'
/// launcher starts the real one) and the helpers hold the staging folder's files open so it can't be removed.
pub(crate) fn kill_tree(child: &mut std::process::Child) {
    kill_group(child);
    let _ = child.kill();
    let _ = child.wait();
}

/// Signals the process group git leads (started with `process_group(0)`).
#[cfg(unix)]
fn kill_group(child: &std::process::Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: signals a process group; no memory is involved.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}

/// Ends the process tree under git.
#[cfg(windows)]
fn kill_group(child: &std::process::Child) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // The system copy, not whatever `taskkill` the PATH would find first.
    let program = std::env::var_os("SystemRoot")
        .map(|root| std::path::PathBuf::from(root).join("System32").join("taskkill.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| std::path::PathBuf::from("taskkill.exe"));
    let _ = Command::new(program)
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// Whether `line` is one of git's progress reports (`Receiving objects:  45% (450/1000)`, `…, done.`) rather than
/// something it has to say.
fn is_progress(line: &str) -> bool {
    line.starts_with("Cloning into") || line.contains('%') || line.ends_with("done.")
}

/// `300s` as `5 minutes`, `2s` as `2 seconds`.
pub(crate) fn in_words(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        60 => "a minute".to_string(),
        s if s >= 60 && s % 60 == 0 => format!("{} minutes", s / 60),
        1 => "a second".to_string(),
        s if s >= 1 => format!("{s} seconds"),
        _ => format!("{}ms", d.as_millis()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_url;
    use std::path::PathBuf;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    fn repo(tmp: &Path) -> PathBuf {
        let src = tmp.join("src repo");
        std::fs::create_dir_all(&src).unwrap();
        git(&src, &["init", "-q", "-b", "main"]);
        std::fs::write(src.join("README.md"), "hi\n").unwrap();
        git(&src, &["add", "."]);
        git(&src, &["commit", "-q", "-m", "init"]);
        src
    }

    #[test]
    fn clones_a_local_repository_and_cleans_up_after_a_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let src = repo(tmp.path());
        let dest = tmp.path().join("out").join("copy");
        clone(&src.to_string_lossy(), &dest).unwrap();
        assert!(dest.join("README.md").is_file());
        assert!(remote_url(&dest, "origin").is_some());
        assert_eq!(remote_url(&dest, "nope"), None);
        assert!(clone(&src.to_string_lossy(), &dest).is_err(), "an existing folder is refused");

        let bad = tmp.path().join("out").join("bad");
        let missing = tmp.path().join("no such repo");
        let Err(GitError::Command(why)) = clone(&missing.to_string_lossy(), &bad) else { panic!("cloned nothing") };
        assert!(why.contains("does not exist") || why.contains("fatal"), "git's own words: {why}");
        assert!(!bad.exists(), "a failed clone leaves no folder");
    }

    #[test]
    fn reports_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let src = repo(tmp.path());
        let cancel = AtomicBool::new(false);
        let mut lines = Vec::new();
        let mut progress = |l: &str| lines.push(l.to_string());
        // `file://` makes git transfer (and report) objects rather than copy the folder.
        let url = format!("file://{}", src.to_string_lossy().replace('\\', "/"));
        let watch = CloneWatch { stall: CLONE_STALL_TIMEOUT, cancel: &cancel, progress: &mut progress };
        clone_watched(&url, &tmp.path().join("copy"), &tmp.path().join("copy"), watch).unwrap();
        assert!(lines.iter().any(|l| l.starts_with("Cloning into")), "{lines:?}");
    }

    /// An ssh "host" that never answers.
    const SILENT_SSH: &str = "sh -c 'sleep 20'";

    #[test]
    fn a_stalled_clone_is_killed_and_leaves_no_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("stalled");
        let cancel = AtomicBool::new(false);
        let watch = CloneWatch { stall: Duration::from_secs(1), cancel: &cancel, progress: &mut |_| {} };
        let started = Instant::now();
        let r = clone_with_ssh("ssh://example.invalid/o/r.git", &dest, &dest, SILENT_SSH, watch);
        assert!(matches!(&r, Err(GitError::Command(m)) if m.contains("stalled")), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(10), "killed, not waited out");
        assert!(!dest.exists());
    }

    #[test]
    fn a_cancelled_clone_is_killed_and_leaves_no_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("cancelled");
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let r = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Relaxed);
            });
            let watch = CloneWatch { stall: CLONE_STALL_TIMEOUT, cancel: &cancel, progress: &mut |_| {} };
            clone_with_ssh("ssh://example.invalid/o/r.git", &dest, &dest, SILENT_SSH, watch)
        });
        assert!(matches!(r, Err(GitError::Cancelled)), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!dest.exists());
    }

    /// Cancelling ends what git started too: the transport helper (here the ssh stand-in, which notes its pid and
    /// waits) is gone, not left downloading into the removed folder.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_clone_leaves_no_helper_running() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("cancelled");
        let pid_file = tmp.path().join("ssh.pid");
        let ssh = format!("sh -c 'echo $$ > \"{}\"; exec sleep 30'", pid_file.display());
        let cancel = AtomicBool::new(false);
        let r = std::thread::scope(|s| {
            s.spawn(|| {
                let until = Instant::now() + Duration::from_secs(10);
                while !pid_file.is_file() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
                std::thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Relaxed);
            });
            let watch = CloneWatch { stall: CLONE_STALL_TIMEOUT, cancel: &cancel, progress: &mut |_| {} };
            clone_with_ssh("ssh://example.invalid/o/r.git", &dest, &dest, &ssh, watch)
        });
        assert!(matches!(r, Err(GitError::Cancelled)), "{r:?}");
        let pid: libc::pid_t = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        // Killed, then reaped by init: give it a moment to stop being a zombie.
        let until = Instant::now() + Duration::from_secs(5);
        // SAFETY: signal 0 only checks that the process exists.
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        // SAFETY: as above.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if alive {
            // SAFETY: ends the stand-in this test started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(!alive, "the ssh helper outlived the cancelled clone");
        assert!(!dest.exists());
    }

    #[test]
    fn a_users_ssh_command_never_prompts() {
        assert_eq!(batch_mode("ssh -i ~/.ssh/work"), "ssh -i ~/.ssh/work -o BatchMode=yes");
        assert_eq!(batch_mode("/usr/bin/ssh"), "/usr/bin/ssh -o BatchMode=yes");
        assert_eq!(batch_mode("ssh -o BatchMode=no"), "ssh -o BatchMode=no", "the user's own choice stands");
        assert_eq!(batch_mode("plink -batch"), "plink -batch", "not ssh: left as is");
    }

    #[test]
    fn keeps_only_the_last_of_what_git_says() {
        let mut said = Vec::new();
        for i in 0..120 {
            keep_last(&mut said, i.to_string(), SAID_KEPT);
        }
        assert_eq!(said.len(), SAID_KEPT);
        assert_eq!(said.first().map(String::as_str), Some("70"));
        assert_eq!(said.last().map(String::as_str), Some("119"));
    }

    #[test]
    fn a_staged_clone_lands_at_dest_only_when_done() {
        let tmp = tempfile::tempdir().unwrap();
        let src = repo(tmp.path());
        let (dest, staging) = (tmp.path().join("copy"), tmp.path().join(".copy.cloning"));
        // What a clone cut short by a restart left: it is replaced, not in the way.
        std::fs::create_dir_all(staging.join(".git")).unwrap();
        let cancel = AtomicBool::new(false);
        let mut seen_dest = false;
        let mut progress = |_: &str| seen_dest |= dest.exists();
        let url = format!("file://{}", src.to_string_lossy().replace('\\', "/"));
        let watch = CloneWatch { stall: CLONE_STALL_TIMEOUT, cancel: &cancel, progress: &mut progress };
        clone_watched(&url, &dest, &staging, watch).unwrap();
        assert!(!seen_dest, "nothing is at dest while git works");
        assert!(dest.join("README.md").is_file());
        assert!(!staging.exists());

        let (dest, staging) = (tmp.path().join("cut"), tmp.path().join(".cut.cloning"));
        let watch = CloneWatch { stall: Duration::from_secs(1), cancel: &cancel, progress: &mut |_| {} };
        let r = clone_with_ssh("ssh://example.invalid/o/r.git", &dest, &staging, SILENT_SSH, watch);
        assert!(r.is_err());
        assert!(!dest.exists() && !staging.exists());
    }

    #[test]
    fn tells_progress_from_what_git_has_to_say() {
        assert!(is_progress("Receiving objects:  45% (450/1000), 1.20 MiB | 600.00 KiB/s"));
        assert!(is_progress("remote: Enumerating objects: 5, done."));
        assert!(!is_progress("fatal: repository 'x' not found"));
        assert_eq!(in_words(Duration::from_secs(300)), "5 minutes");
        assert_eq!(in_words(Duration::from_secs(2)), "2 seconds");
    }
}
