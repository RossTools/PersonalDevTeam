//! PTY-backed terminal sessions owned by pdtd. Each session keeps a scrollback buffer and broadcasts its output
//! to any number of attached clients, so terminals outlive the windows that show them.

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, oneshot};

use crate::output_file::{self, OutputFile};

#[cfg(windows)]
mod job;

pub const SCROLLBACK_BYTES: usize = 512 * 1024;
/// After the child exits, give the reader a moment to flush the last output before announcing the exit.
const FLUSH_GRACE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub id: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Removed from the inherited environment before `env` is applied.
    pub env_remove: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    /// Keeps the output in this file too (its last `SCROLLBACK_BYTES`, see `output_file`), so a later process of the
    /// same terminal (after pdtd restarts, say) starts by showing it, above a divider.
    pub output_file: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum PtyEvent {
    Output(Arc<[u8]>),
    Exit(i32),
}

/// A consistent view for a new client: everything so far, then every later event.
pub struct Attachment {
    pub scrollback: Vec<u8>,
    pub exited: Option<i32>,
    pub events: broadcast::Receiver<PtyEvent>,
}

#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    #[error("{0} was not found on PATH")]
    ProgramNotFound(String),
    #[error("failed to start the terminal: {0}")]
    Spawn(String),
    #[error("terminal session {0} does not exist")]
    NotFound(String),
    #[error("terminal session {0} already exists")]
    AlreadyExists(String),
    #[error("terminal session {0} is not running")]
    NotRunning(String),
    #[error("the terminal manager is shutting down")]
    ShuttingDown,
    #[error("terminal I/O failed: {0}")]
    Io(String),
    #[error("terminal session {0} is not reading its input")]
    InputFull(String),
}

pub(crate) struct Scrollback {
    buf: VecDeque<u8>,
    cap: usize,
}

impl Scrollback {
    pub(crate) fn new(cap: usize) -> Self {
        Self { buf: VecDeque::with_capacity(cap.min(64 * 1024)), cap }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        let bytes = if bytes.len() > self.cap { &bytes[bytes.len() - self.cap..] } else { bytes };
        let overflow = (self.buf.len() + bytes.len()).saturating_sub(self.cap);
        self.buf.drain(..overflow);
        self.buf.extend(bytes);
    }

    pub(crate) fn snapshot(&self) -> Vec<u8> {
        self.buf.iter().copied().collect()
    }
}

/// Puts what the file at `path` kept from the terminal's earlier processes in `scrollback`, above the divider (also
/// added to the file, so it stays between them after the next restart), and opens the file to keep this process's
/// output. None if it can't be opened: the terminal then runs without it.
fn earlier_output(path: PathBuf, scrollback: &mut Scrollback) -> Option<OutputFile> {
    let earlier = output_file::last_output(&path, SCROLLBACK_BYTES);
    let opened = OutputFile::open(path, SCROLLBACK_BYTES);
    let mut file = match opened {
        Ok(f) => Some(f),
        Err(e) => {
            tracing::warn!(error = %e, "could not open the terminal's output file");
            None
        }
    };
    if !earlier.is_empty() {
        let divider = output_file::divider(&earlier);
        scrollback.push(&earlier);
        scrollback.push(&divider);
        if let Some(f) = file.as_mut()
            && f.write(&divider).is_err()
        {
            file = None;
        }
    }
    file
}

/// Device Status Report: "where is the cursor?".
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
/// Our answer to the query: row 1, column 1.
const CURSOR_REPLY: &[u8] = b"\x1b[1;1R";

/// Input waiting for a terminal that doesn't read it; past this, writes fail until it reads.
const MAX_QUEUED_INPUT: usize = 8 * 1024 * 1024;

/// ConPTY (opened by portable-pty with `PSEUDOCONSOLE_INHERIT_CURSOR`) starts every session with a cursor query
/// and holds back all output until it is answered. A session must run with no client attached, and a query
/// replayed from scrollback would make a later client answer it a second time, so the manager answers it itself
/// and keeps it out of the output. Returns the rest of `chunk` if it starts with the query.
fn strip_cursor_query(chunk: &[u8]) -> Option<&[u8]> {
    chunk.strip_prefix(CURSOR_QUERY)
}

struct State {
    scrollback: Scrollback,
    exited: Option<i32>,
}

struct Handle {
    state: Mutex<State>,
    events: broadcast::Sender<PtyEvent>,
    /// A process in a PTY, or None for a followed log ([`PtyManager::follow_log`]).
    proc: Option<Proc>,
    follow: Follow,
}

struct Proc {
    /// The writer thread's channel, taken once the process exits so that the thread ends: it holds the handle and a
    /// copy of the PTY master, which would otherwise outlive the session (PDT-651).
    input: Mutex<Option<std_mpsc::Sender<Vec<u8>>>>,
    /// Bytes sent to `input` and not written to the terminal yet (at most [`MAX_QUEUED_INPUT`]).
    queued: std::sync::atomic::AtomicUsize,
    /// The child's side is gone (its output ended, or a write failed), though its exit may not be reported yet: input
    /// sent now would go nowhere (PDT-129).
    closed: std::sync::atomic::AtomicBool,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pid: Option<u32>,
    /// The session's job ([`job`]), owned by the manager so that it closes (ending the tree) with the manager or
    /// once the session is removed, not when the last of the session's threads lets go.
    #[cfg(windows)]
    job: std::sync::Weak<job::Job>,
}

impl Proc {
    /// Queues `bytes` for the writer thread; fails once the process has exited.
    fn send(&self, bytes: Vec<u8>) -> Result<(), ()> {
        let input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        input.as_ref().ok_or(())?.send(bytes).map_err(|_| ())
    }
}

/// A followed log's controls.
#[derive(Default)]
struct Follow {
    /// Stop following (the entry is forgotten, or pdtd is shutting down).
    stop: std::sync::atomic::AtomicBool,
    /// The process behind the log ended: read what is left, then report this exit.
    end: Mutex<Option<i32>>,
}

impl Handle {
    fn exited(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).exited.is_some()
    }

    /// Asks the OS to end the process and everything it started; the waiter thread reports the exit.
    ///
    /// - Windows: the session's job is terminated, ending every process in it (with no job, `taskkill /T /F` ends the
    ///   tree, while the root is still alive: taskkill finds the tree through it), then portable-pty's killer ends
    ///   the root if it is somehow still there. A run's `cmd.exe /c script.cmd` (or an npm shim) otherwise leaves its
    ///   server running, holding ports and files.
    /// - unix: SIGHUP to the child's process group, which a shell can sit on (macOS's /bin/sh handles it only once
    ///   its read returns), so a group still there after `proc::KILL_GRACE` gets SIGKILL, and then so does the child
    ///   if it has not exited. The group is signalled even when the shell has already exited, since its children may
    ///   still be in it.
    ///
    /// A followed log has no process of its own: killing it does nothing.
    fn kill(self: &Arc<Self>) -> std::io::Result<()> {
        let Some(p) = &self.proc else { return Ok(()) };
        #[cfg(windows)]
        if let Some(job) = p.job.upgrade() {
            job.terminate();
        } else if let Some(pid) = p.pid {
            kill_tree(pid);
        }
        let result = p.killer.lock().unwrap_or_else(|e| e.into_inner()).kill();
        #[cfg(unix)]
        if let Some(pid) = p.pid.and_then(crate::proc::pgid) {
            // The child is a session leader, so its pid is also its process group id.
            let h = self.clone();
            crate::proc::signal_group(pid, libc::SIGHUP, crate::proc::KILL_GRACE, move || {
                if !h.exited() {
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            });
        }
        if cfg!(windows) {
            // portable-pty 0.9.0's Windows killer inverts TerminateProcess's result (Err on success, Ok on
            // failure), so the result says nothing (and after the tree kill the root is usually gone already).
            return Ok(());
        }
        result
    }
}

/// Ends `pid` and every process it started (`taskkill /T /F`), waiting for taskkill to finish.
#[cfg(windows)]
pub(crate) fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // The system copy, not whatever `taskkill` the PATH would find first.
    let program = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("taskkill.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("taskkill.exe"));
    let status = std::process::Command::new(program)
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    if let Err(e) = status {
        tracing::warn!(pid, error = %e, "could not run taskkill");
    }
}

/// A process [`PtyManager::spawn`] started, not yet in the manager's map.
struct Started {
    handle: Arc<Handle>,
    exit: oneshot::Receiver<i32>,
    #[cfg(windows)]
    job: Option<Arc<job::Job>>,
}

/// Opens the PTY and starts `spec`'s process in it, with its reader, writer and waiter threads. Blocking.
fn start(spec: SpawnSpec) -> Result<Started, PtyError> {
    if !spec.cwd.is_dir() {
        return Err(PtyError::Spawn(format!("working directory does not exist: {}", spec.cwd.display())));
    }
    let spawn_err = |e: &dyn std::fmt::Display| PtyError::Spawn(e.to_string());
    let size = PtySize { rows: spec.rows, cols: spec.cols, pixel_width: 0, pixel_height: 0 };
    let pair = native_pty_system().openpty(size).map_err(|e| spawn_err(&e))?;
    let mut cmd = CommandBuilder::new(&spec.program);
    cmd.args(&spec.args);
    cmd.cwd(&spec.cwd);
    for key in &spec.env_remove {
        cmd.env_remove(key);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| spawn_err(&e))?;
    drop(pair.slave);
    let killer = child.clone_killer();
    let pid = child.process_id();
    #[cfg(windows)]
    let job = match pid.map(job::Job::assign) {
        Some(Ok(job)) => Some(Arc::new(job)),
        Some(Err(e)) => {
            tracing::warn!(session = %spec.id, error = %e, "could not put the terminal in a job; its processes may outlive pdtd");
            None
        }
        None => None,
    };
    let io = pair.master.try_clone_reader().and_then(|r| Ok((r, pair.master.take_writer()?)));
    let (mut reader, mut writer) = match io {
        Ok(rw) => rw,
        Err(e) => {
            let _ = child.kill();
            return Err(spawn_err(&e));
        }
    };

    let mut scrollback = Scrollback::new(SCROLLBACK_BYTES);
    let mut output_file = spec.output_file.and_then(|path| earlier_output(path, &mut scrollback));

    let (events, _) = broadcast::channel(1024);
    let (input_tx, input_rx) = std_mpsc::channel::<Vec<u8>>();
    let handle = Arc::new(Handle {
        state: Mutex::new(State { scrollback, exited: None }),
        events,
        proc: Some(Proc {
            input: Mutex::new(Some(input_tx)),
            queued: Default::default(),
            closed: Default::default(),
            master: Mutex::new(Some(pair.master)),
            killer: Mutex::new(killer),
            pid,
            #[cfg(windows)]
            job: job.as_ref().map(Arc::downgrade).unwrap_or_default(),
        }),
        follow: Follow::default(),
    });

    let h = handle.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut first = cfg!(windows);
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => {
                    // unix: every slave fd closed (EIO), so the child exited; Windows: the master closed.
                    if let Some(p) = &h.proc {
                        p.closed.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    break;
                }
                Ok(n) => {
                    let mut chunk = &buf[..n];
                    if std::mem::take(&mut first)
                        && let Some(rest) = strip_cursor_query(chunk)
                    {
                        if let Some(p) = &h.proc {
                            // Counted like any input: the writer takes every write it makes off `queued`.
                            p.queued.fetch_add(CURSOR_REPLY.len(), std::sync::atomic::Ordering::SeqCst);
                            if p.send(CURSOR_REPLY.to_vec()).is_err() {
                                p.queued.fetch_sub(CURSOR_REPLY.len(), std::sync::atomic::Ordering::SeqCst);
                            }
                        }
                        chunk = rest;
                    }
                    if chunk.is_empty() {
                        continue;
                    }
                    {
                        // Append and broadcast under one lock so `attach` sees each byte exactly once.
                        let mut st = h.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.scrollback.push(chunk);
                        let _ = h.events.send(PtyEvent::Output(Arc::from(chunk)));
                    }
                    if let Some(f) = output_file.as_mut()
                        && let Err(e) = f.write(chunk)
                    {
                        tracing::warn!(error = %e, "could not keep the terminal's output; carrying on without");
                        output_file = None;
                    }
                }
            }
        }
    });

    let h = handle.clone();
    std::thread::spawn(move || {
        while let Ok(bytes) = input_rx.recv() {
            let written = writer.write_all(&bytes).and_then(|_| writer.flush());
            if let Some(p) = &h.proc {
                p.queued.fetch_sub(bytes.len(), std::sync::atomic::Ordering::SeqCst);
            }
            if written.is_err() {
                if let Some(p) = &h.proc {
                    p.closed.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                break;
            }
        }
    });

    let (exit_tx, exit_rx) = oneshot::channel();
    let h = handle.clone();
    let id = spec.id.clone();
    std::thread::spawn(move || {
        let code = child.wait().map(|s| s.exit_code() as i32).unwrap_or(-1);
        std::thread::sleep(FLUSH_GRACE);
        {
            let mut st = h.state.lock().unwrap_or_else(|e| e.into_inner());
            st.exited = Some(code);
            let _ = h.events.send(PtyEvent::Exit(code));
        }
        // Closing the master ends the reader (on Windows, ConPTY keeps the pipe open until then), and closing the
        // input ends the writer once it has written what is queued.
        if let Some(p) = &h.proc {
            p.master.lock().unwrap_or_else(|e| e.into_inner()).take();
            p.input.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        tracing::debug!(session = %id, code, "terminal exited");
        let _ = exit_tx.send(code);
    });

    Ok(Started {
        handle,
        exit: exit_rx,
        #[cfg(windows)]
        job,
    })
}

/// The terminals by id, and the ids whose process is being started (reserved, so a second spawn of one fails).
#[derive(Default)]
struct Sessions {
    live: HashMap<String, Arc<Handle>>,
    starting: HashSet<String>,
}

/// An id reserved in [`Sessions::starting`] while its process starts. Dropping it (an unwind) frees the id, so a
/// spawn that never finishes can't keep that session from starting again.
struct Reservation<'a> {
    sessions: &'a Mutex<Sessions>,
    id: &'a str,
    held: bool,
}

impl Reservation<'_> {
    /// Frees the id under the lock the caller already holds.
    fn release(mut self, sessions: &mut Sessions) {
        sessions.starting.remove(self.id);
        self.held = false;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if self.held {
            self.sessions.lock().unwrap_or_else(|e| e.into_inner()).starting.remove(self.id);
        }
    }
}

/// What a caught panic said, when it said it with a string.
fn panic_text(panic: &(dyn std::any::Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message")
}

#[derive(Clone, Default)]
pub struct PtyManager {
    /// Held only to look up, reserve or insert: never while a process starts or is killed (both can take a second
    /// or more on Windows), so attaching, writing and resizing never wait on them.
    sessions: Arc<Mutex<Sessions>>,
    /// Set by `shutdown`, under the `sessions` lock: a process that finishes starting after it is killed at once.
    shut_down: Arc<std::sync::atomic::AtomicBool>,
    /// Each session's job, by id: dropping the last clone of the manager ends every session's process tree.
    #[cfg(windows)]
    jobs: Arc<Mutex<HashMap<String, Arc<job::Job>>>>,
}

impl PtyManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts the process. The receiver resolves with the exit code once it has ended. Blocking (it opens a PTY and
    /// starts a process): call it from the blocking pool in async code.
    pub fn spawn(&self, spec: SpawnSpec) -> Result<oneshot::Receiver<i32>, PtyError> {
        self.spawn_with(spec, start)
    }

    /// [`PtyManager::spawn`], starting the process with `start`. The id is reserved while `start` runs, and released
    /// on every way out of it: an error, a panic (which becomes a spawn error) or an unwind through this frame.
    fn spawn_with(
        &self,
        spec: SpawnSpec,
        start: impl FnOnce(SpawnSpec) -> Result<Started, PtyError>,
    ) -> Result<oneshot::Receiver<i32>, PtyError> {
        let id = spec.id.clone();
        let reservation = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if self.shut_down.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(PtyError::ShuttingDown);
            }
            if sessions.live.contains_key(&id) || !sessions.starting.insert(id.clone()) {
                return Err(PtyError::AlreadyExists(id));
            }
            Reservation { sessions: &self.sessions, id: &id, held: true }
        };
        let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| start(spec))).unwrap_or_else(|panic| {
            Err(PtyError::Spawn(format!("starting the process panicked: {}", panic_text(&*panic))))
        });
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        reservation.release(&mut sessions);
        let started = started?;
        if self.shut_down.load(std::sync::atomic::Ordering::SeqCst) {
            drop(sessions);
            let _ = started.handle.kill();
            return Err(PtyError::ShuttingDown);
        }
        #[cfg(windows)]
        if let Some(job) = started.job {
            self.jobs.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), job);
        }
        sessions.live.insert(id, started.handle);
        Ok(started.exit)
    }

    fn get(&self, id: &str) -> Result<Arc<Handle>, PtyError> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live
            .get(id)
            .cloned()
            .ok_or_else(|| PtyError::NotFound(id.to_string()))
    }
    pub fn attach(&self, id: &str) -> Result<Attachment, PtyError> {
        let h = self.get(id)?;
        let st = h.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(Attachment { scrollback: st.scrollback.snapshot(), exited: st.exited, events: h.events.subscribe() })
    }

    /// Fails once the process is gone, even before its exit is reported (its output ended or a write failed).
    pub fn write(&self, id: &str, bytes: &[u8]) -> Result<(), PtyError> {
        let h = self.get(id)?;
        let Some(p) = h.proc.as_ref().filter(|p| !h.exited() && !p.closed.load(std::sync::atomic::Ordering::SeqCst))
        else {
            return Err(PtyError::NotRunning(id.to_string()));
        };
        // A process that doesn't read its input can't make pdtd hold any amount of it.
        let queued = p.queued.fetch_add(bytes.len(), std::sync::atomic::Ordering::SeqCst);
        if queued > 0 && queued + bytes.len() > MAX_QUEUED_INPUT {
            p.queued.fetch_sub(bytes.len(), std::sync::atomic::Ordering::SeqCst);
            return Err(PtyError::InputFull(id.to_string()));
        }
        p.send(bytes.to_vec()).map_err(|_| {
            p.queued.fetch_sub(bytes.len(), std::sync::atomic::Ordering::SeqCst);
            PtyError::NotRunning(id.to_string())
        })
    }

    /// A followed log has no size: resizing it does nothing.
    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), PtyError> {
        let h = self.get(id)?;
        let Some(p) = &h.proc else { return Ok(()) };
        let master = p.master.lock().unwrap_or_else(|e| e.into_inner());
        let master = master.as_ref().ok_or_else(|| PtyError::NotRunning(id.to_string()))?;
        master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }).map_err(|e| PtyError::Io(e.to_string()))
    }

    pub fn kill(&self, id: &str) -> Result<(), PtyError> {
        let h = self.get(id)?;
        if h.exited() {
            return Err(PtyError::NotRunning(id.to_string()));
        }
        h.kill().map_err(|e| PtyError::Io(e.to_string()))
    }

    /// Whether input written now can reach the process: it runs and its side of the terminal is still open. Only the
    /// integration tests ask (so it can't be `cfg(test)`).
    pub fn accepts_input(&self, id: &str) -> bool {
        self.get(id).is_ok_and(|h| {
            !h.exited() && h.proc.as_ref().is_some_and(|p| !p.closed.load(std::sync::atomic::Ordering::SeqCst))
        })
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.get(id).is_ok_and(|h| !h.exited())
    }

    /// Forgets a session, killing it first if it is still running (or stops following its log). Blocking on Windows
    /// (it waits for taskkill when the session has no job).
    pub fn remove(&self, id: &str) {
        let removed = self.sessions.lock().unwrap_or_else(|e| e.into_inner()).live.remove(id);
        if let Some(h) = removed {
            h.follow.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            if !h.exited() {
                let _ = h.kill();
            }
        }
        // Closing the job ends whatever the session's process left running.
        #[cfg(windows)]
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }

    /// Shows the file at `log` as terminal `id`, read-only: its last `SCROLLBACK_BYTES` (from a line start), then
    /// whatever is appended, until [`PtyManager::end_log`]. The file may not exist yet. Bare line feeds become CR LF,
    /// as a program writing to a file (not a terminal) leaves them bare. While it follows, it keeps the file to `cap`
    /// bytes ([`crate::log_file::keep_tail`]; the writer must append).
    pub fn follow_log(&self, id: &str, log: PathBuf, cap: u64) -> Result<(), PtyError> {
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if self.shut_down.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(PtyError::ShuttingDown);
        }
        if sessions.live.contains_key(id) || sessions.starting.contains(id) {
            return Err(PtyError::AlreadyExists(id.to_string()));
        }
        let (events, _) = broadcast::channel(1024);
        let handle = Arc::new(Handle {
            state: Mutex::new(State { scrollback: Scrollback::new(SCROLLBACK_BYTES), exited: None }),
            events,
            proc: None,
            follow: Follow::default(),
        });
        let h = handle.clone();
        std::thread::spawn(move || follow(&h, &log, cap));
        sessions.live.insert(id.to_string(), handle);
        Ok(())
    }

    /// The process behind followed log `id` ended with `code` (-1 when unknown): the log's last output is shown,
    /// then the exit.
    pub fn end_log(&self, id: &str, code: Option<i32>) {
        if let Ok(h) = self.get(id) {
            *h.follow.end.lock().unwrap_or_else(|e| e.into_inner()) = Some(code.unwrap_or(-1));
        }
    }

    /// Kills every running session and waits (up to 5 s) for them to report their exit, and for any still starting
    /// (each kills itself once started). Afterwards `spawn` refuses to start anything. Followed logs just stop: the
    /// processes behind them carry on.
    pub async fn shutdown(&self) {
        let handles: Vec<Arc<Handle>> = {
            let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            self.shut_down.store(true, std::sync::atomic::Ordering::SeqCst);
            sessions.live.values().cloned().collect()
        };
        for h in &handles {
            h.follow.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let handles: Vec<Arc<Handle>> = handles.into_iter().filter(|h| h.proc.is_some()).collect();
        // Killing runs taskkill on Windows: off the runtime's threads.
        let killing = handles.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for h in &killing {
                if !h.exited() {
                    let _ = h.kill();
                }
            }
        })
        .await;
        let starting = || !self.sessions.lock().unwrap_or_else(|e| e.into_inner()).starting.is_empty();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while (starting() || handles.iter().any(|h| !h.exited())) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// How often a followed log is checked for new output.
const FOLLOW_EVERY: Duration = Duration::from_millis(200);

/// `chunk` with every line feed not preceded by a carriage return made CR LF. `last_cr` carries the previous
/// chunk's last byte across calls.
fn crlf(chunk: &[u8], last_cr: &mut bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(chunk.len() + chunk.len() / 16);
    for &b in chunk {
        if b == b'\n' && !*last_cr {
            out.push(b'\r');
        }
        out.push(b);
        *last_cr = b == b'\r';
    }
    out
}

/// The follower thread of [`PtyManager::follow_log`].
fn follow(h: &Handle, path: &std::path::Path, cap: u64) {
    use std::io::{Seek, SeekFrom};
    use std::sync::atomic::Ordering;
    let mut file: Option<std::fs::File> = None;
    let mut pos: u64 = 0;
    let mut last_cr = false;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if h.follow.stop.load(Ordering::SeqCst) {
            return;
        }
        // Read before draining, so everything written before the end is shown.
        let end = *h.follow.end.lock().unwrap_or_else(|e| e.into_inner());
        if file.is_none()
            && let Ok(mut f) = std::fs::File::open(path)
        {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len > SCROLLBACK_BYTES as u64 {
                pos = len - SCROLLBACK_BYTES as u64;
                let _ = f.seek(SeekFrom::Start(pos));
                // Start at a line, not part way through one (or through a UTF-8 sequence).
                let mut skip = [0u8; 1];
                while let Ok(1) = f.read(&mut skip) {
                    pos += 1;
                    if skip[0] == b'\n' {
                        break;
                    }
                }
            }
            file = Some(f);
        }
        if let Some(f) = file.as_mut() {
            // A log truncated under us (the command started again) is read from its start.
            if f.metadata().is_ok_and(|m| m.len() < pos) {
                pos = 0;
                let _ = f.seek(SeekFrom::Start(0));
            }
            loop {
                match f.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        pos += n as u64;
                        let bytes = crlf(&buf[..n], &mut last_cr);
                        let mut st = h.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.scrollback.push(&bytes);
                        let _ = h.events.send(PtyEvent::Output(Arc::from(bytes)));
                    }
                }
            }
            // Everything up to `pos` is shown; what was appended since is still unread after the cut.
            if pos > cap
                && let Ok(Some((before, after))) = crate::log_file::keep_tail(path, cap)
            {
                pos = after.saturating_sub(before.saturating_sub(pos));
                let _ = f.seek(SeekFrom::Start(pos));
            }
        }
        if let Some(code) = end {
            let mut st = h.state.lock().unwrap_or_else(|e| e.into_inner());
            st.exited = Some(code);
            let _ = h.events.send(PtyEvent::Exit(code));
            return;
        }
        std::thread::sleep(FOLLOW_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::{PtyError, PtyEvent, PtyManager, Scrollback, SpawnSpec, crlf, start, strip_cursor_query};
    use std::time::Duration;

    #[test]
    fn bare_line_feeds_become_crlf() {
        let mut cr = false;
        assert_eq!(crlf(b"a\nb\r\nc", &mut cr), b"a\r\nb\r\nc");
        assert_eq!(crlf(b"x\r", &mut cr), b"x\r");
        assert_eq!(crlf(b"\ny\n", &mut cr), b"\ny\r\n", "a CR at the end of the last chunk counts");
    }

    #[tokio::test]
    async fn a_followed_log_shows_its_tail_then_new_output_then_the_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("command.log");
        let m = PtyManager::new();
        m.follow_log("l", log.clone(), crate::log_file::LOG_CAP).unwrap();
        // The file appears after following began.
        std::fs::write(&log, "one\n").unwrap();
        let mut att = loop {
            let att = m.attach("l").unwrap();
            if !att.scrollback.is_empty() {
                break att;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert_eq!(att.scrollback, b"one\r\n");
        assert!(m.write("l", b"x").is_err(), "no input");
        assert!(m.resize("l", 80, 24).is_ok() && m.kill("l").is_ok(), "no size, nothing to kill");
        assert!(m.attach("l").unwrap().exited.is_none(), "kill leaves it following");
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"two\n").unwrap();
        m.end_log("l", Some(4));
        let mut seen = Vec::new();
        let code = loop {
            match tokio::time::timeout(Duration::from_secs(5), att.events.recv()).await.unwrap().unwrap() {
                PtyEvent::Output(b) => seen.extend_from_slice(&b),
                PtyEvent::Exit(c) => break c,
            }
        };
        assert_eq!((seen.as_slice(), code), (&b"two\r\n"[..], 4), "what was written before the end, then the exit");
        m.shutdown().await;
    }

    #[tokio::test]
    async fn a_long_log_starts_at_a_line_within_the_scrollback() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("command.log");
        let line = "x".repeat(99) + "\n";
        std::fs::write(&log, format!("{}last\n", line.repeat(super::SCROLLBACK_BYTES / 100 + 50))).unwrap();
        let m = PtyManager::new();
        m.follow_log("l", log, crate::log_file::LOG_CAP).unwrap();
        let att = loop {
            let att = m.attach("l").unwrap();
            if att.scrollback.ends_with(b"last\r\n") {
                break att;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert!(att.scrollback.starts_with(b"xxx"), "starts at a line");
        assert!(att.scrollback.len() <= super::SCROLLBACK_BYTES);
        m.shutdown().await;
    }

    #[tokio::test]
    async fn a_followed_log_is_kept_to_its_cap_without_showing_output_twice() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("command.log");
        let mut w = crate::log_file::create_append(&log).unwrap();
        let m = PtyManager::new();
        m.follow_log("l", log.clone(), 100).unwrap();
        let mut att = m.attach("l").unwrap();
        let mut seen = Vec::new();
        for batch in 0..6 {
            let lines: String = (batch * 5..batch * 5 + 5).map(|i| format!("line {i:02}\n")).collect();
            w.write_all(lines.as_bytes()).unwrap();
            // Output appended while the follower cuts the file may be lost (`keep_tail`), so each batch is written
            // only once the one before is shown and any cut it set off is done (PDT-809).
            let want = format!("line {:02}\r\n", batch * 5 + 4);
            while !seen.ends_with(want.as_bytes()) {
                match tokio::time::timeout(Duration::from_secs(10), att.events.recv()).await {
                    Ok(Ok(PtyEvent::Output(b))) => seen.extend_from_slice(&b),
                    other => panic!("waiting for {want:?} after {:?}: {other:?}", String::from_utf8_lossy(&seen)),
                }
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::fs::metadata(&log).unwrap().len() > 100 {
                assert!(std::time::Instant::now() < deadline, "the log is cut to its cap");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let shown = String::from_utf8(seen).unwrap();
        let want: String = (0..30).map(|i| format!("line {i:02}\r\n")).collect();
        assert_eq!(shown, want, "each line once, in order, though the file was cut");
        // The follower cuts the file just after it shows what it read: wait for that cut.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut kept = std::fs::read_to_string(&log).unwrap();
        while kept.len() > 100 + 8 && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
            kept = std::fs::read_to_string(&log).unwrap();
        }
        assert!(kept.len() <= 100 + 8 && kept.ends_with("line 29\n"), "{kept}");
        m.shutdown().await;
    }

    #[test]
    fn leading_cursor_query_is_stripped() {
        assert_eq!(strip_cursor_query(b"\x1b[6nhello"), Some(&b"hello"[..]));
        assert_eq!(strip_cursor_query(b"\x1b[6n"), Some(&b""[..]));
        assert_eq!(strip_cursor_query(b"hello\x1b[6n"), None);
        assert_eq!(strip_cursor_query(b"\x1b[6"), None);
    }

    #[test]
    fn scrollback_keeps_the_tail() {
        let mut s = Scrollback::new(8);
        s.push(b"abc");
        s.push(b"defgh");
        assert_eq!(s.snapshot(), b"abcdefgh");
        s.push(b"ij");
        assert_eq!(s.snapshot(), b"cdefghij");
        s.push(b"0123456789");
        assert_eq!(s.snapshot(), b"23456789");
    }

    /// A command that exits at once.
    fn quick(id: &str) -> SpawnSpec {
        let (program, args) = if cfg!(windows) {
            ("cmd.exe".into(), vec!["/d".into(), "/c".into(), "exit 0".into()])
        } else {
            ("/bin/sh".into(), vec!["-c".into(), "exit 0".into()])
        };
        SpawnSpec {
            id: id.into(),
            program,
            args,
            cwd: std::env::temp_dir(),
            env_remove: vec![],
            env: vec![],
            cols: 80,
            rows: 24,
            output_file: None,
        }
    }

    #[tokio::test]
    async fn a_start_that_panics_frees_its_id_for_a_retry() {
        let m = PtyManager::new();
        let r = m.spawn_with(quick("p"), |_| panic!("the PTY broke"));
        assert!(matches!(&r, Err(PtyError::Spawn(e)) if e.contains("the PTY broke")), "{r:?}");
        assert!(m.sessions.lock().unwrap().starting.is_empty(), "the reservation is released");
        assert_eq!(m.spawn(quick("p")).unwrap().await.unwrap(), 0, "the same session starts on a retry");
        m.shutdown().await;
    }

    #[tokio::test]
    async fn a_start_that_fails_frees_its_id_for_a_retry() {
        let m = PtyManager::new();
        let r = m.spawn_with(quick("f"), |_| Err(PtyError::Spawn("no PTY".into())));
        assert!(matches!(&r, Err(PtyError::Spawn(e)) if e == "no PTY"), "{r:?}");
        assert!(m.sessions.lock().unwrap().starting.is_empty(), "the reservation is released");
        assert_eq!(m.spawn_with(quick("f"), start).unwrap().await.unwrap(), 0, "the same session starts on a retry");
        m.shutdown().await;
    }

    #[tokio::test]
    async fn an_exited_and_removed_terminal_lets_go_of_its_handle() {
        let m = PtyManager::new();
        let exit = m.spawn(quick("gone")).unwrap();
        let handle = std::sync::Arc::downgrade(&m.get("gone").unwrap());
        assert_eq!(exit.await.unwrap(), 0);
        m.remove("gone");
        // The reader, writer and waiter threads each held the handle (and the writer a copy of the PTY master):
        // once they end it is freed.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while handle.upgrade().is_some() {
            assert!(std::time::Instant::now() < deadline, "the terminal's threads still hold its handle");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        m.shutdown().await;
    }
}
