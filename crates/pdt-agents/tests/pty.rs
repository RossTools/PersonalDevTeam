use crate::port_blocks;
use crate::wait::{still_after, wait_until, wait_within};

use pdt_agents::{Attachment, PtyError, PtyEvent, PtyManager, SpawnSpec};
use std::path::PathBuf;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

/// Runs a one-off command: `cmd.exe /d /c <win>` on Windows, `/bin/sh -c <unix>` elsewhere.
fn oneshot_cmd(id: &str, win: &str, unix: &str) -> SpawnSpec {
    let (program, args) = if cfg!(windows) {
        (PathBuf::from("cmd.exe"), vec!["/d".into(), "/c".into(), win.into()])
    } else {
        (PathBuf::from("/bin/sh"), vec!["-c".into(), unix.into()])
    };
    spec(id, program, args)
}

/// An interactive shell that waits for input.
fn interactive(id: &str) -> SpawnSpec {
    if cfg!(windows) {
        spec(id, "cmd.exe".into(), vec!["/d".into(), "/q".into()])
    } else {
        spec(id, "/bin/sh".into(), vec![])
    }
}

fn spec(id: &str, program: PathBuf, args: Vec<String>) -> SpawnSpec {
    SpawnSpec {
        id: id.into(),
        program,
        args,
        cwd: std::env::temp_dir(),
        env_remove: vec![],
        env: vec![("PDT_TEST_VAR".into(), "from-spec".into())],
        cols: 80,
        rows: 24,
        output_file: None,
    }
}

/// Collects output until the exit event (or the timeout).
async fn drain(att: Attachment) -> (String, Option<i32>) {
    let mut out = att.scrollback;
    if let Some(code) = att.exited {
        return (String::from_utf8_lossy(&out).into_owned(), Some(code));
    }
    let mut events = att.events;
    let result = tokio::time::timeout(WAIT, async {
        loop {
            match events.recv().await {
                Ok(PtyEvent::Output(b)) => out.extend_from_slice(&b),
                Ok(PtyEvent::Exit(code)) => return Some(code),
                Err(_) => return None,
            }
        }
    })
    .await
    .unwrap_or(None);
    (String::from_utf8_lossy(&out).into_owned(), result)
}

#[tokio::test]
async fn output_and_exit_code() {
    let m = PtyManager::new();
    let exit = m.spawn(oneshot_cmd("a", "echo hello-pty& exit /b 3", "echo hello-pty; exit 3")).unwrap();
    let att = m.attach("a").unwrap();
    let (out, code) = drain(att).await;
    assert!(out.contains("hello-pty"), "{out:?}");
    assert_eq!(code, Some(3));
    assert_eq!(tokio::time::timeout(WAIT, exit).await.unwrap().unwrap(), 3);
    assert!(!m.is_running("a"));
}

#[tokio::test]
async fn env_from_spec_is_applied() {
    let m = PtyManager::new();
    m.spawn(oneshot_cmd("a", "echo %PDT_TEST_VAR%", "echo \"$PDT_TEST_VAR\"")).unwrap();
    let (out, _) = drain(m.attach("a").unwrap()).await;
    assert!(out.contains("from-spec"), "{out:?}");
}

#[tokio::test]
async fn input_reaches_the_process() {
    let m = PtyManager::new();
    m.spawn(interactive("a")).unwrap();
    let att = m.attach("a").unwrap();
    // The typed text contains "4000+2000+21"; only the evaluated output contains "6021".
    let line: &[u8] = if cfg!(windows) { b"set /a 4000+2000+21 & exit\r" } else { b"echo $((4000+2000+21)); exit\r" };
    m.write("a", line).unwrap();
    let (out, code) = drain(att).await;
    assert!(out.contains("6021"), "{out:?}");
    assert!(code.is_some());
}

#[tokio::test]
async fn late_attach_gets_scrollback_and_exit() {
    let m = PtyManager::new();
    let exit = m.spawn(oneshot_cmd("a", "echo late-attach-ok", "echo late-attach-ok")).unwrap();
    tokio::time::timeout(WAIT, exit).await.unwrap().unwrap();
    let att = m.attach("a").unwrap();
    assert_eq!(att.exited, Some(0));
    assert!(String::from_utf8_lossy(&att.scrollback).contains("late-attach-ok"));
}

#[tokio::test]
async fn kill_ends_the_process() {
    let m = PtyManager::new();
    let exit = m.spawn(interactive("a")).unwrap();
    assert!(m.is_running("a"));
    m.resize("a", 100, 30).unwrap();
    m.kill("a").unwrap();
    tokio::time::timeout(WAIT, exit).await.expect("exit after kill").unwrap();
    assert!(matches!(m.write("a", b"x"), Err(PtyError::NotRunning(_))));
    assert!(matches!(m.kill("a"), Err(PtyError::NotRunning(_))));
}

/// Starts a session running `node server.js`, which starts the server (listening on `port`) as its own child, like dev
/// servers do, and waits until it listens. On Windows that child is detached from the console, so closing the pseudo
/// console does not end it.
///
/// Both node processes note in `server.log` what happened (the parent started, the child listened, or `listen` failed,
/// with the child's stderr), so a failed wait says which went wrong: node not starting, the shell ending early, or the
/// port being taken (PDT-802).
async fn start_grandchild_server(
    m: &PtyManager,
    port: u16,
) -> (tempfile::TempDir, tokio::sync::oneshot::Receiver<i32>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("server.js"),
        r#"const fs = require('fs');
const log = (line) => fs.appendFileSync('server.log', line + '\n');
if (process.argv[2] === 'child') {
  require('net').createServer()
    .on('error', (e) => { log('child: listen error: ' + e.message); process.exit(1); })
    .listen(Number(process.env.P), '127.0.0.1', () => log('child: listening'));
} else {
  log('parent: started');
  const stderr = fs.openSync('server.log', 'a');
  require('child_process')
    .spawn(process.execPath, [__filename, 'child'],
      { detached: process.platform === 'win32', stdio: ['ignore', 'ignore', stderr], windowsHide: true })
    .on('error', (e) => log('parent: spawn error: ' + e.message))
    .on('exit', (code, signal) => log('parent: child exited: ' + (signal || code)));
  setInterval(() => {}, 1000);
}
"#,
    )
    .unwrap();
    // The trailing echo keeps the shell from exec'ing node in its place.
    let mut s = oneshot_cmd("a", "node server.js & echo after", "node server.js; echo after");
    s.cwd = dir.path().to_path_buf();
    s.env.push(("P".into(), port.to_string()));
    let exit = m.spawn(s).unwrap();
    let log = dir.path().join("server.log");
    let seen = || {
        let att = m.attach("a").unwrap();
        let log = std::fs::read_to_string(&log).unwrap_or_else(|e| format!("({e})"));
        let output = String::from_utf8_lossy(&att.scrollback).into_owned();
        (att.exited, format!("server.log: {log:?}; terminal output: {output:?}"))
    };
    let what = format!("the server to listen on port {port}");
    wait_until(&what, async || {
        // Fail at once when the server can no longer come up, instead of waiting out the timeout.
        let (exited, seen) = seen();
        if let Some(code) = exited {
            panic!("the terminal exited ({code}) before the server listened on port {port}; {seen}");
        }
        if seen.contains("listen error") || seen.contains("spawn error") || seen.contains("child exited") {
            panic!("the server on port {port} failed; {seen}");
        }
        // Node's own word too: a connection alone could reach an orphan from an earlier test holding the port.
        if !seen.contains("child: listening") {
            return Err(seen);
        }
        tokio::net::TcpStream::connect(("127.0.0.1", port)).await.map(drop).map_err(|e| format!("{e}; {seen}"))
    })
    .await;
    (dir, exit)
}

async fn assert_port_freed(port: u16) {
    let what = format!("the grandchild server to free port {port}");
    wait_within(&what, Duration::from_secs(5), async || std::net::TcpListener::bind(("127.0.0.1", port))).await;
}

/// A run's server is a grandchild (`cmd.exe` → node, `sh` → node): killing the terminal must end it too, or it keeps
/// its port (Review Focus 2).
#[tokio::test]
async fn kill_ends_the_whole_process_tree() {
    // A claimed port, not a random free one: another test's socket could take that before node listens on it.
    let port = port_blocks::claim(31000, 100, 1);
    let m = PtyManager::new();
    let (_dir, exit) = start_grandchild_server(&m, port).await;
    m.kill("a").unwrap();
    tokio::time::timeout(WAIT, exit).await.expect("exit after kill").unwrap();
    assert_port_freed(port).await;
}

/// Windows: a session's tree is in a kill-on-close job held by the manager, so it ends with pdtd however pdtd ends,
/// with no kill (PDT-351).
#[cfg(windows)]
#[tokio::test]
async fn dropping_the_manager_ends_the_whole_process_tree() {
    let port = port_blocks::claim(31000, 100, 1);
    let m = PtyManager::new();
    let (_dir, _exit) = start_grandchild_server(&m, port).await;
    drop(m);
    assert_port_freed(port).await;
}

#[tokio::test]
async fn ids_are_checked() {
    let m = PtyManager::new();
    m.spawn(interactive("a")).unwrap();
    assert!(matches!(m.spawn(interactive("a")), Err(PtyError::AlreadyExists(_))));
    assert!(matches!(m.attach("nope"), Err(PtyError::NotFound(_))));
    assert!(matches!(m.write("nope", b"x"), Err(PtyError::NotFound(_))));
    m.remove("a");
    assert!(matches!(m.attach("a"), Err(PtyError::NotFound(_))));
}

/// A process starts outside the manager's lock, so two spawns of one id can overlap: the id is reserved, and only
/// one of them starts.
#[tokio::test]
async fn concurrent_spawns_of_one_id_start_one_process() {
    let m = PtyManager::new();
    let spawns: Vec<_> = (0..8)
        .map(|_| {
            let m = m.clone();
            std::thread::spawn(move || m.spawn(interactive("a")))
        })
        .collect();
    let results: Vec<_> = spawns.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "{results:?}");
    assert!(results.iter().all(|r| matches!(r, Ok(_) | Err(PtyError::AlreadyExists(_)))), "{results:?}");
    assert!(m.is_running("a"));
    tokio::time::timeout(WAIT, m.shutdown()).await.unwrap();
}

#[tokio::test]
async fn shutdown_kills_everything() {
    let m = PtyManager::new();
    let e1 = m.spawn(interactive("a")).unwrap();
    let e2 = m.spawn(interactive("b")).unwrap();
    tokio::time::timeout(WAIT, m.shutdown()).await.unwrap();
    assert!(!m.is_running("a") && !m.is_running("b"));
    e1.await.unwrap();
    e2.await.unwrap();
}

#[tokio::test]
async fn missing_working_directory_is_a_spawn_error() {
    let m = PtyManager::new();
    let mut s = interactive("a");
    s.cwd = std::env::temp_dir().join("pdt-no-such-dir-xyz");
    assert!(matches!(m.spawn(s), Err(PtyError::Spawn(_))));
    assert!(matches!(m.attach("a"), Err(PtyError::NotFound(_))));
}

#[tokio::test]
async fn spawn_after_shutdown_is_refused_and_starts_no_process() {
    let m = PtyManager::new();
    tokio::time::timeout(WAIT, m.shutdown()).await.unwrap();
    let marker = std::env::temp_dir().join(format!("pdt-no-spawn-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let (win, unix) = (format!("echo x> \"{}\"", marker.display()), format!("echo x > '{}'", marker.display()));
    let r = m.spawn(oneshot_cmd("late", &win, &unix));
    assert!(matches!(r, Err(PtyError::ShuttingDown)), "{r:?}");
    assert!(matches!(m.attach("late"), Err(PtyError::NotFound(_))), "nothing was registered");
    still_after("the refused command ran", Duration::from_millis(500), async || marker.exists()).await;
}

/// Input to a process that has gone is refused, not queued for a writer that leads nowhere (PDT-129): as soon as its
/// side of the terminal closes, before its exit is reported.
#[tokio::test]
async fn input_is_refused_once_the_process_is_gone() {
    let m = PtyManager::new();
    let exit = m.spawn(interactive("a")).unwrap();
    assert!(m.accepts_input("a"));
    m.write("a", b"exit\r").unwrap();
    wait_until("its input to close", async || !m.accepts_input("a")).await;
    assert!(matches!(m.write("a", b"x"), Err(PtyError::NotRunning(_))));
    tokio::time::timeout(WAIT, exit).await.unwrap().unwrap();
    assert!(!m.accepts_input("a") && !m.accepts_input("nobody"));
}

/// A terminal with an output file starts again (pdtd restarted: a new manager) showing what the earlier process printed,
/// above a divider and the new process's output (PDT-352).
#[tokio::test]
async fn a_restarted_terminal_shows_its_earlier_output_first() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sessions").join("s").join("output.log");
    let with_file = |s: SpawnSpec| SpawnSpec { output_file: Some(file.clone()), ..s };

    let before = PtyManager::new();
    let exit = before.spawn(with_file(oneshot_cmd("s", "echo before-restart", "echo before-restart"))).unwrap();
    tokio::time::timeout(WAIT, exit).await.unwrap().unwrap();
    before.shutdown().await;

    let after = PtyManager::new();
    assert!(after.attach("s").is_err(), "nothing runs until it starts again");
    after.spawn(with_file(oneshot_cmd("s", "echo after-restart", "echo after-restart"))).unwrap();
    let (out, code) = drain(after.attach("s").unwrap()).await;
    assert_eq!(code, Some(0));
    let at = |what: &str| out.find(what).unwrap_or_else(|| panic!("{what:?} missing from {out:?}"));
    assert!(at("before-restart") < at("earlier output above"), "{out:?}");
    assert!(at("earlier output above") < at("after-restart"), "{out:?}");
    after.shutdown().await;

    // Without a file, a terminal starts blank.
    let other = PtyManager::new();
    other.spawn(oneshot_cmd("s", "echo fresh", "echo fresh")).unwrap();
    let (out, _) = drain(other.attach("s").unwrap()).await;
    assert!(!out.contains("before-restart"), "{out:?}");
    other.shutdown().await;
}

/// A process that never reads its input can't make PDT hold any amount of it.
#[cfg(unix)]
#[tokio::test]
async fn input_a_process_never_reads_is_bounded() {
    let m = PtyManager::new();
    let exit = m.spawn(oneshot_cmd("a", "", "sleep 30")).unwrap();
    let chunk = vec![b'x'; 1024 * 1024];
    let full = (0..32).map(|_| m.write("a", &chunk)).find(Result::is_err);
    assert!(matches!(full, Some(Err(PtyError::InputFull(_)))), "{full:?}");
    m.kill("a").unwrap();
    tokio::time::timeout(WAIT, exit).await.expect("exit after kill").unwrap();
}
