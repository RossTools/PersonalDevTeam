//! Starting an agent process with pipes (no PTY): every adapter's process starts here, so they all get the same
//! environment, their own process group (so `proc::kill_group` ends what the agent started too) and no console
//! window on Windows.

use super::AdapterError;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;

/// The agent process to start.
pub(crate) struct AgentProcess<'a> {
    /// A name or path, resolved on `search_path` (default: pdtd's PATH).
    pub program: &'a str,
    pub args: &'a [String],
    pub search_path: Option<&'a str>,
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub env_remove: &'a [String],
}

/// Which of the process's standard streams are pipes; the rest are null.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pipes {
    All,
    /// Only stderr (Codex's app server talks over a socket).
    Stderr,
}

/// Starts `p` with `extra_env` set after its own environment. It is killed when the `Child` is dropped, and leads its
/// own process group on unix.
pub(crate) async fn spawn_agent(
    p: AgentProcess<'_>,
    extra_env: impl IntoIterator<Item = (String, String)>,
    pipes: Pipes,
) -> Result<Child, AdapterError> {
    let resolved = crate::launch::find_launch(p.program, p.args, p.search_path)
        .await
        .map_err(|_| AdapterError::ProgramNotFound(p.program.to_string()))?;
    let piped = || if pipes == Pipes::All { Stdio::piped() } else { Stdio::null() };
    let mut cmd = tokio::process::Command::new(&resolved.program);
    cmd.args(&resolved.args)
        .current_dir(p.cwd)
        .stdin(piped())
        .stdout(piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in p.env_remove {
        cmd.env_remove(k);
    }
    cmd.envs(p.env.iter().map(|(k, v)| (k, v)));
    cmd.envs(extra_env);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    crate::launch::spawn_child(cmd).await.map_err(|e| AdapterError::Spawn(e.to_string()))
}

/// What a one-shot process wrote before it exited.
pub(crate) struct Output {
    pub status: std::process::ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Writes `input` to the stdin of `child` (from [`spawn_agent`] with [`Pipes::All`]), closes it, and collects its
/// output until it exits and its pipes close. One `timeout` covers all of it: an agent that never reads its stdin, or
/// something it started that keeps its stdout open after it exits (a stdio MCP server), can't hang the caller. On a
/// timeout the whole process group is killed, not just the agent: what it started would otherwise keep running.
pub(crate) async fn run_to_end(mut child: Child, input: &[u8], timeout: Duration) -> Result<Output, AdapterError> {
    // Taken now: `id()` is gone once the child has been waited for, and the group can outlive it.
    let pid = child.id();
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let write = async move {
        if let Some(mut stdin) = stdin {
            use tokio::io::AsyncWriteExt;
            stdin.write_all(input).await?;
            // Dropped here: stdin closes, so the agent reads the whole input.
        }
        Ok::<_, std::io::Error>(())
    };
    // All at once, so neither side waits on a full pipe.
    let run = async { tokio::join!(write, read_all(stdout), read_all(stderr), child.wait()) };
    match tokio::time::timeout(timeout, run).await {
        Ok((written, stdout, stderr, status)) => {
            written.map_err(|e| AdapterError::Spawn(e.to_string()))?;
            let status = status.map_err(|e| AdapterError::Spawn(e.to_string()))?;
            Ok(Output { status, stdout, stderr })
        }
        Err(_) => {
            // While `child` is still held, so Windows' taskkill can find the tree under it.
            if let Some(pid) = pid {
                let _ = tokio::task::spawn_blocking(move || crate::proc::kill_group_now(pid)).await;
            }
            Err(AdapterError::Timeout)
        }
    }
}

async fn read_all(from: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Some(mut from) = from {
        let _ = from.read_to_end(&mut buf).await;
    }
    buf
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh<'a>(args: &'a [String], cwd: &'a Path) -> AgentProcess<'a> {
        AgentProcess { program: "/bin/sh", args, search_path: None, cwd, env: &[], env_remove: &[] }
    }

    /// Waits for the process whose id is in `pid_file` to end (signal 0 fails once it is reaped).
    fn assert_gone(pid_file: &Path) {
        let pid: libc::pid_t = std::fs::read_to_string(pid_file).unwrap().trim().parse().unwrap();
        let start = std::time::Instant::now();
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(start.elapsed() < Duration::from_secs(5), "the agent's child outlived the timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[tokio::test]
    async fn run_to_end_hands_the_input_over_and_collects_the_output() {
        let args = vec!["-c".to_string(), "cat; echo oops >&2; exit 3".to_string()];
        let cwd = std::env::temp_dir();
        let child = spawn_agent(sh(&args, &cwd), [], Pipes::All).await.unwrap();
        let out = run_to_end(child, b"hello", Duration::from_secs(10)).await.unwrap();
        assert_eq!(out.stdout, b"hello");
        assert_eq!(out.stderr, b"oops\n");
        assert_eq!(out.status.code(), Some(3));
    }

    #[tokio::test]
    async fn spawn_agent_sets_the_environment() {
        let args = vec!["-c".to_string(), "printf '%s %s' \"$A\" \"${HOME-unset}\"".to_string()];
        let cwd = std::env::temp_dir();
        let env = [("A".to_string(), "one".to_string())];
        let remove = ["HOME".to_string()];
        let p = AgentProcess { env: &env, env_remove: &remove, ..sh(&args, &cwd) };
        // `env_remove` drops what the process would inherit, and `extra_env` wins over `env`.
        let child = spawn_agent(p, [("A".to_string(), "extra".to_string())], Pipes::All).await.unwrap();
        let out = run_to_end(child, b"", Duration::from_secs(10)).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "extra unset");
    }

    #[tokio::test]
    async fn a_pipe_held_open_after_the_agent_exits_still_times_out() {
        let dir = std::env::temp_dir().join(format!("pdt-spawn-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("grandchild");
        // The agent exits at once, but its background child keeps stdout open.
        let script = format!("sleep 60 & echo $! > '{}'; exit 0", pid_file.display());
        let args = vec!["-c".to_string(), script];
        let child = spawn_agent(sh(&args, &dir), [], Pipes::All).await.unwrap();
        let start = std::time::Instant::now();
        let r = run_to_end(child, b"", Duration::from_millis(500)).await;
        assert!(matches!(r, Err(AdapterError::Timeout)));
        assert!(start.elapsed() < Duration::from_secs(5), "run_to_end waited past its timeout");
        // The group outlived its leader, and is ended all the same.
        assert_gone(&pid_file);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_agent_that_never_reads_its_input_still_times_out() {
        let args = vec!["-c".to_string(), "sleep 60".to_string()];
        let cwd = std::env::temp_dir();
        let child = spawn_agent(sh(&args, &cwd), [], Pipes::All).await.unwrap();
        // Far more than a pipe holds.
        let input = vec![b'x'; 4 * 1024 * 1024];
        let start = std::time::Instant::now();
        let r = run_to_end(child, &input, Duration::from_millis(500)).await;
        assert!(matches!(r, Err(AdapterError::Timeout)));
        assert!(start.elapsed() < Duration::from_secs(5), "run_to_end waited past its timeout");
    }

    #[tokio::test]
    async fn a_timeout_ends_what_the_agent_started() {
        let dir = std::env::temp_dir().join(format!("pdt-spawn-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("grandchild");
        // A grandchild that outlives the agent unless its group is killed.
        let script = format!("sleep 60 & echo $! > '{}'; wait", pid_file.display());
        let args = vec!["-c".to_string(), script];
        let child = spawn_agent(sh(&args, &dir), [], Pipes::All).await.unwrap();
        let r = run_to_end(child, b"", Duration::from_millis(500)).await;
        assert!(matches!(r, Err(AdapterError::Timeout)));
        assert_gone(&pid_file);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
