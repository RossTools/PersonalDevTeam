//! Host detection and program resolution for terminal sessions.

use crate::pty::PtyError;
use pdt_core::session::Platform;
use std::collections::HashSet;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Prints the shell's PATH with nothing around it.
const PRINT_PATH: &str = r#"printf %s "$PATH""#;
const LOGIN_PATH_TIMEOUT: Duration = Duration::from_secs(3);

pub fn detect_platform() -> Platform {
    let unix_shell = std::env::var("SHELL").ok();
    // A macOS app started by launchd has a minimal PATH, so ask the user's login shell for theirs. A terminal app
    // can add folders no startup file names (e.g. Claude's ~/.local/bin), so the standard install folders go last.
    let login_path = if cfg!(target_os = "macos") {
        let shell = unix_shell.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "/bin/zsh".into());
        let path = login_path_from(&shell, &["-l", "-c", PRINT_PATH], LOGIN_PATH_TIMEOUT);
        if path.is_none() {
            tracing::warn!(shell = %shell, "could not read the login shell's PATH; using pdtd's own");
        }
        let path = path.or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
        Some(with_install_dirs(&path, &install_dirs(std::env::home_dir().as_deref())))
    } else {
        None
    };
    Platform {
        windows: cfg!(windows),
        has_pwsh: cfg!(windows) && which::which("pwsh").is_ok(),
        unix_shell,
        claude_program: "claude".into(),
        codex_program: "codex".into(),
        devin_program: "devin".into(),
        login_path,
        codex_home: codex_home(),
        claude_config_dir: claude_config_dir(),
        devin_config_file: crate::hooks::devin_user_config_file(
            cfg!(windows),
            std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from),
            std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from),
            std::env::home_dir(),
        ),
    }
}

/// A platform for tests: like [`detect_platform`] but it runs no login shell, its agent programs are missing files in
/// `dir` (so no test starts the machine's `claude`, `codex` or `devin`; a test that wants one sets a fake), and the
/// agents' config folders are in `<dir>/home`.
pub fn isolated_platform(dir: &Path) -> Platform {
    let missing = |name: &str| dir.join(format!("no-such-{name}")).to_string_lossy().into_owned();
    let home = dir.join("home");
    Platform {
        windows: cfg!(windows),
        has_pwsh: cfg!(windows) && which::which("pwsh").is_ok(),
        unix_shell: std::env::var("SHELL").ok(),
        claude_program: missing("claude"),
        codex_program: missing("codex"),
        devin_program: missing("devin"),
        login_path: None,
        codex_home: Some(home.join(".codex")),
        claude_config_dir: Some(home.join(".claude")),
        devin_config_file: Some(home.join(".config").join("devin").join("config.yaml")),
    }
}

/// Where the agents install on macOS: Claude's and Devin's installers (~/.local/bin; ~/.claude/local for older
/// Claude installs), Homebrew and npm under Homebrew's Node.
fn install_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = home.map(|h| vec![h.join(".local/bin"), h.join(".claude/local")]).unwrap_or_default();
    dirs.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    dirs
}

/// `path` with each of `dirs` it lacks appended, so the user's own order still wins.
fn with_install_dirs(path: &str, dirs: &[PathBuf]) -> String {
    let mut all: Vec<PathBuf> = std::env::split_paths(path).filter(|p| !p.as_os_str().is_empty()).collect();
    for dir in dirs {
        if !all.contains(dir) {
            all.push(dir.clone());
        }
    }
    std::env::join_paths(all).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string())
}

/// `$CODEX_HOME` if set and non-empty, else `<home>/.codex`.
fn codex_home() -> Option<PathBuf> {
    config_dir_from(std::env::var_os("CODEX_HOME"), std::env::home_dir(), ".codex")
}

/// `$CLAUDE_CONFIG_DIR` if set and non-empty, else `<home>/.claude`.
fn claude_config_dir() -> Option<PathBuf> {
    config_dir_from(std::env::var_os("CLAUDE_CONFIG_DIR"), std::env::home_dir(), ".claude")
}

fn config_dir_from(env: Option<std::ffi::OsString>, home: Option<PathBuf>, dot_dir: &str) -> Option<PathBuf> {
    match env.filter(|v| !v.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => home.map(|h| h.join(dot_dir)),
    }
}

/// A working folder as a comparison key: no trailing separators, and case-insensitive on Windows.
pub fn folder_key(cwd: &str) -> String {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    let trimmed = if trimmed.is_empty() { cwd } else { trimmed };
    if cfg!(windows) { trimmed.to_lowercase() } else { trimmed.to_string() }
}

/// `folder_key` of the folder as the OS names it: symlinks and 8.3 short names resolved, verbatim `\?\` prefix dropped. Codex
/// records its working folder in its own spelling (macOS temp dirs are symlinks, Windows runners use short names), so
/// folders are compared this way. Falls back to the text as given when the folder cannot be resolved.
pub fn canonical_folder_key(cwd: &str) -> String {
    let resolved = std::fs::canonicalize(cwd).ok().map(|p| p.to_string_lossy().into_owned());
    let s = resolved.as_deref().unwrap_or(cwd);
    folder_key(s.strip_prefix("\\\\?\\").unwrap_or(s))
}

/// How long before the session's fresh launch a conversation file may have been touched and still be its own.
const ROLLOUT_MTIME_SLACK_MS: i64 = 60_000;
/// Codex stamps a conversation with its process start time, which is just after PDT's own `fresh_started_at`.
const ROLLOUT_START_BEFORE_MS: i64 = 1_000;
const ROLLOUT_START_AFTER_MS: i64 = 30_000;

/// Finds the Codex conversation created by the process that PDT launched fresh at `fresh_started_at_ms` in `cwd`.
/// Codex cannot be given a conversation id, but writes `sessions/YYYY/MM/DD/rollout-<time>-<id>.jsonl` after the
/// first turn, whose first line records the id, working folder and process start time.
///
/// A conversation that started at `t` belongs to the session whose fresh launch is the latest at or before `t`
/// (`peers_fresh_started_at_ms` are the other Codex sessions' in this folder), provided `t` is within seconds of it:
/// a Codex the user starts by hand later, or a neighbour's conversation, is never claimed. Conversations in
/// `claimed` belong to other sessions. Of the matches, the earliest is returned (the first conversation this
/// session's process started). Launches closer together than the caller allows are for the caller to refuse.
pub fn find_codex_conversation(
    codex_home: &Path,
    cwd: &Path,
    fresh_started_at_ms: i64,
    peers_fresh_started_at_ms: &[i64],
    claimed: &HashSet<String>,
) -> Option<String> {
    let want_cwd = canonical_folder_key(&cwd.to_string_lossy());
    let oldest_day = oldest_rollout_day(fresh_started_at_ms);
    let root = codex_home.join("sessions");
    let mut best: Option<(i64, String)> = None;
    let mut dirs = vec![(root.clone(), 0usize)];
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                // Rollouts live in YYYY/MM/DD folders: skip days clearly older than the launch.
                if depth == 2 && day_of(&root, &path).is_some_and(|d| oldest_day.is_some_and(|o| d < o)) {
                    continue;
                }
                dirs.push((path, depth + 1));
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with("rollout-") && name.ends_with(".jsonl")) {
                continue;
            }
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
            if modified_ms.is_none_or(|m| m < fresh_started_at_ms.saturating_sub(ROLLOUT_MTIME_SLACK_MS)) {
                continue;
            }
            let Some((id, folder, began)) = read_rollout_meta(&path) else { continue };
            let off = began.saturating_sub(fresh_started_at_ms);
            let later_peer = peers_fresh_started_at_ms
                .iter()
                .any(|&p| p > fresh_started_at_ms && p <= began.saturating_add(ROLLOUT_START_BEFORE_MS));
            if !(-ROLLOUT_START_BEFORE_MS..=ROLLOUT_START_AFTER_MS).contains(&off)
                || later_peer
                || claimed.contains(&id)
                || canonical_folder_key(&folder) != want_cwd
            {
                continue;
            }
            if best.as_ref().is_none_or(|(b, _)| began < *b) {
                best = Some((began, id));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// The day before the launch's UTC date: rollout folders are named by local date, which is at most a day off.
fn oldest_rollout_day(fresh_started_at_ms: i64) -> Option<jiff::civil::Date> {
    let day =
        jiff::Timestamp::from_millisecond(fresh_started_at_ms).ok()?.to_zoned_datetime(jiff::tz::TimeZone::UTC).date();
    day.yesterday().ok()
}

/// The date a `<root>/YYYY/MM/DD` folder stands for.
fn day_of(root: &Path, dir: &Path) -> Option<jiff::civil::Date> {
    let mut parts = dir.strip_prefix(root).ok()?.components().map(|c| c.as_os_str().to_str()?.parse::<i16>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    jiff::civil::Date::new(y, i8::try_from(m).ok()?, i8::try_from(d).ok()?).ok()
}

/// (conversation id, working folder, start time in ms) from a rollout file's `session_meta` first line.
fn read_rollout_meta(path: &Path) -> Option<(String, String, i64)> {
    // The first line embeds the agent's instructions and can be long, but nothing past it is needed.
    let mut line = String::new();
    std::io::BufReader::new(std::fs::File::open(path).ok()?.take(4 << 20)).read_line(&mut line).ok()?;
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("type")?.as_str()? != "session_meta" {
        return None;
    }
    let p = v.get("payload")?;
    let began = p.get("timestamp")?.as_str()?.parse::<jiff::Timestamp>().ok()?.as_millisecond();
    Some((p.get("id")?.as_str()?.to_string(), p.get("cwd")?.as_str()?.to_string(), began))
}

/// Whether Claude has saved a conversation for `session_id`, started in `cwd`. It writes
/// `projects/<encoded cwd>/<id>.jsonl` only after the first turn. Reads the file system: async code calls
/// [`claude_conversation_saved`].
pub fn claude_conversation_exists(config_dir: &Path, cwd: &str, session_id: &str) -> bool {
    claude_transcript(config_dir, cwd, session_id).is_some()
}

/// [`claude_conversation_exists`] on the blocking pool. Unknown config dir: assume it was saved.
pub async fn claude_conversation_saved(config_dir: Option<&Path>, cwd: &str, session_id: &str) -> bool {
    let Some(dir) = config_dir.map(Path::to_path_buf) else { return true };
    let (cwd, id) = (cwd.to_string(), session_id.to_string());
    tokio::task::spawn_blocking(move || claude_conversation_exists(&dir, &cwd, &id)).await.unwrap_or(false)
}

/// The project folder Claude keeps a working folder's conversations in: every character other than an ASCII letter or
/// digit becomes `-` (`/Users/me/repo` is `-Users-me-repo`). Claude shortens very long names its own way, which
/// [`claude_transcript`] finds by scanning.
pub fn claude_project_folder(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Claude's transcript of a session started in `cwd`: `<config dir>/projects/<project folder>/<session id>.jsonl`, once
/// it has one. The folder `cwd` names is checked first, then where a scan found it before; only when the file is in
/// neither is every project folder (one per working folder Claude ever ran in, so it grows with each worktree)
/// scanned. Reads the file system: call it on the blocking pool.
pub fn claude_transcript(config_dir: &Path, cwd: &str, session_id: &str) -> Option<PathBuf> {
    let root = config_dir.join("projects");
    let file = format!("{session_id}.jsonl");
    let direct = root.join(claude_project_folder(cwd)).join(&file);
    if direct.is_file() {
        return Some(direct);
    }
    // A scan of hundreds of folders, once per transcript and pdtd (PDT-619).
    let key = (root, file);
    let scanned = || SCANNED.lock().unwrap_or_else(|e| e.into_inner());
    let found = scanned().get(&key).cloned();
    if let Some(p) = found.filter(|p| p.is_file()) {
        return Some(p);
    }
    // Moved or gone: forgotten, so the map holds only transcripts still there.
    scanned().remove(&key);
    let p = std::fs::read_dir(&key.0).ok()?.flatten().map(|d| d.path().join(&key.1)).find(|p| p.is_file())?;
    let mut all = scanned();
    if all.len() >= SCANNED_MAX {
        all.clear();
    }
    all.insert(key, p.clone());
    Some(p)
}

/// How many scans' answers [`SCANNED`] keeps: past it they are dropped and found again by scanning.
const SCANNED_MAX: usize = 1024;

/// Where [`claude_transcript`]'s scans found transcripts, by projects folder and file name.
static SCANNED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(PathBuf, String), PathBuf>>> =
    std::sync::LazyLock::new(Default::default);

/// Runs `shell args` and returns the last line of its stdout, or None if it fails, prints nothing or outlives `timeout`.
fn login_path_from(shell: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(shell)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let _ = tx.send(stdout.read_to_string(&mut out).map(|_| out));
    });
    let out = rx.recv_timeout(timeout);
    if out.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    // The last line: a chatty profile may print before the command runs.
    let path = out.ok()?.ok()?.trim().lines().last().unwrap_or_default().trim().to_string();
    (status.success() && !path.is_empty()).then_some(path)
}

/// A program ready to spawn.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// It runs through `cmd.exe` (a Windows `.cmd`/`.bat` shim), which interprets `&`, `|`, `%`, newlines and more
    /// in the arguments: free text such as a prompt must not be passed as an argument then.
    pub via_cmd: bool,
}

/// Finds `program` on `search_path` (default: pdtd's PATH), or accepts a path. On Windows, `.cmd`/`.bat` shims
/// such as npm-installed CLIs cannot be started directly in a PTY, so they run through `%ComSpec% /d /c`.
pub fn resolve(program: &str, args: &[String], search_path: Option<&str>) -> Result<(PathBuf, Vec<String>), PtyError> {
    resolve_launch(program, args, search_path).map(|r| (r.program, r.args))
}

/// [`resolve_launch`] on the blocking pool, for async code: scanning the search path can take a while on a loaded
/// Windows host.
pub async fn find_launch(
    program: &str,
    args: &[String],
    search_path: Option<&str>,
) -> Result<ResolvedLaunch, PtyError> {
    let (program, args, search_path) = (program.to_string(), args.to_vec(), search_path.map(str::to_string));
    tokio::task::spawn_blocking(move || resolve_launch(&program, &args, search_path.as_deref()))
        .await
        .map_err(|e| PtyError::Spawn(e.to_string()))?
}

/// Starts `cmd` on the blocking pool, for async code: creating a process can take a second or more on a loaded
/// Windows host, and tokio's `spawn` does it inline.
pub async fn spawn_child(mut cmd: tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    tokio::task::spawn_blocking(move || cmd.spawn()).await.map_err(std::io::Error::other)?
}

/// [`resolve`], also saying whether the program goes through `cmd.exe`.
pub fn resolve_launch(program: &str, args: &[String], search_path: Option<&str>) -> Result<ResolvedLaunch, PtyError> {
    let not_found = || PtyError::ProgramNotFound(program.to_string());
    let paths = search_path.map(std::ffi::OsString::from).or_else(|| std::env::var_os("PATH"));
    let cwd = std::env::current_dir().map_err(|_| not_found())?;
    let path = which::which_in(program, paths, cwd).map_err(|_| not_found())?;
    let is_script = cfg!(windows)
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if is_script {
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        let mut all = vec!["/d".to_string(), "/c".to_string(), path.to_string_lossy().into_owned()];
        all.extend(args.iter().cloned());
        return Ok(ResolvedLaunch { program: PathBuf::from(comspec), args: all, via_cmd: true });
    }
    Ok(ResolvedLaunch { program: path, args: args.to_vec(), via_cmd: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_program_is_reported() {
        assert!(
            matches!(resolve("pdt-definitely-missing-xyz", &[], None), Err(PtyError::ProgramNotFound(p)) if p == "pdt-definitely-missing-xyz")
        );
    }

    #[test]
    fn found_program_keeps_args() {
        let (path, args) = resolve("git", &["--version".into()], None).unwrap();
        assert!(path.is_file(), "{path:?}");
        assert_eq!(args, ["--version"]);
    }

    #[test]
    fn resolves_on_the_given_search_path_only() {
        let dir = tempfile::tempdir().unwrap();
        let name = "pdt-fake-agent-xyz";
        let file = dir.path().join(if cfg!(windows) { format!("{name}.cmd") } else { name.to_string() });
        std::fs::write(&file, if cfg!(windows) { "@echo off\r\n" } else { "#!/bin/sh\n" }).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let search = std::env::join_paths([dir.path()]).unwrap().into_string().unwrap();
        let (program, args) = resolve(name, &["--version".into()], Some(&search)).unwrap();
        let found = if cfg!(windows) { PathBuf::from(&args[2]) } else { program };
        let r = resolve_launch(name, &["--version".into()], Some(&search)).unwrap();
        assert_eq!(r.via_cmd, cfg!(windows), "a .cmd shim goes through cmd.exe");
        assert!(!resolve_launch("git", &[], None).unwrap().via_cmd);
        assert_eq!(std::fs::canonicalize(found).unwrap(), std::fs::canonicalize(&file).unwrap());
        assert_eq!(args.last().unwrap(), "--version");
        assert!(matches!(resolve(name, &[], None), Err(PtyError::ProgramNotFound(_))), "not on the process PATH");
    }

    #[cfg(unix)]
    #[test]
    fn login_path_reads_the_shell_path() {
        let path = login_path_from("/bin/sh", &["-c", PRINT_PATH], Duration::from_secs(3));
        assert_eq!(path.as_deref(), std::env::var("PATH").ok().as_deref());
        assert_eq!(login_path_from("/bin/sh", &["-c", "sleep 5"], Duration::from_millis(200)), None, "times out");
        assert_eq!(login_path_from("/pdt/no/such/shell", &["-c", PRINT_PATH], Duration::from_secs(3)), None);
    }

    #[cfg(unix)]
    #[test]
    fn install_dirs_go_after_the_login_path() {
        let home = std::env::temp_dir().join("pdt-home");
        let dirs = install_dirs(Some(&home));
        assert_eq!(dirs[0], home.join(".local/bin"));
        let local = home.join(".local/bin").to_string_lossy().into_owned();
        let path = with_install_dirs(&format!("/opt/homebrew/bin:/usr/bin:{local}"), &dirs);
        let claude_local = home.join(".claude/local").to_string_lossy().into_owned();
        assert_eq!(path, format!("/opt/homebrew/bin:/usr/bin:{local}:{claude_local}:/usr/local/bin"));
        assert_eq!(with_install_dirs("", &[PathBuf::from("/a")]), "/a", "an empty PATH");
        assert!(install_dirs(None).iter().all(|d| d.is_absolute()));
    }

    #[test]
    fn claude_conversation_is_found_in_any_project_folder() {
        let dir = tempfile::tempdir().unwrap();
        let exists = |id: &str| claude_conversation_exists(dir.path(), "/elsewhere", id);
        assert!(!exists("abc"), "no projects dir");
        std::fs::create_dir_all(dir.path().join("projects").join("C--some-repo")).unwrap();
        std::fs::create_dir_all(dir.path().join("projects").join("C--other")).unwrap();
        assert!(!exists("abc"), "no file yet");
        std::fs::write(dir.path().join("projects").join("C--other").join("abc.jsonl"), "{}\n").unwrap();
        assert!(exists("abc"));
        assert!(!exists("abcd"), "a different id");
        // A directory with the right name is not a conversation.
        std::fs::create_dir_all(dir.path().join("projects").join("C--some-repo").join("xyz.jsonl")).unwrap();
        assert!(!exists("xyz"));
    }

    #[test]
    fn claude_transcript_is_looked_up_in_its_working_folders_project_first() {
        assert_eq!(claude_project_folder("/Users/me/repo/.worktrees/a_b"), "-Users-me-repo--worktrees-a-b");
        assert_eq!(claude_project_folder(r"C:\Users\me\repo"), "C--Users-me-repo");
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        let own = projects.join(claude_project_folder("/work/repo"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("abc.jsonl"), "{}\n").unwrap();
        assert_eq!(claude_transcript(dir.path(), "/work/repo", "abc"), Some(own.join("abc.jsonl")));
        // Another working folder's copy is found by the scan when its own folder has none.
        let other = projects.join("-moved");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("def.jsonl"), "{}\n").unwrap();
        assert_eq!(claude_transcript(dir.path(), "/work/repo", "def"), Some(other.join("def.jsonl")));
        // Found there again without a scan; moved since, found by scanning again.
        assert_eq!(claude_transcript(dir.path(), "/work/repo", "def"), Some(other.join("def.jsonl")));
        let third = projects.join("-third");
        std::fs::create_dir_all(&third).unwrap();
        std::fs::rename(other.join("def.jsonl"), third.join("def.jsonl")).unwrap();
        assert_eq!(claude_transcript(dir.path(), "/work/repo", "def"), Some(third.join("def.jsonl")));
        std::fs::remove_file(third.join("def.jsonl")).unwrap();
        assert_eq!(claude_transcript(dir.path(), "/work/repo", "def"), None);
        // A transcript that is gone leaves nothing behind in the scan's memory.
        let key = (projects.clone(), "def.jsonl".to_string());
        assert!(!SCANNED.lock().unwrap().contains_key(&key));
    }

    #[tokio::test]
    async fn claude_conversation_saved_assumes_saved_without_a_config_dir() {
        assert!(claude_conversation_saved(None, "/work", "abc").await);
        let dir = tempfile::tempdir().unwrap();
        assert!(!claude_conversation_saved(Some(dir.path()), "/work", "abc").await);
    }

    #[test]
    fn claude_config_dir_prefers_the_env_var() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(config_dir_from(Some("/cfg".into()), home.clone(), ".claude"), Some(PathBuf::from("/cfg")));
        assert_eq!(config_dir_from(Some("".into()), home.clone(), ".claude"), Some(PathBuf::from("/home/u/.claude")));
        assert_eq!(config_dir_from(None, home, ".claude"), Some(PathBuf::from("/home/u/.claude")));
        assert_eq!(config_dir_from(None, None, ".codex"), None);
    }

    /// The launch time used by the tests: now, so freshly written files pass the modified-time filter.
    fn t0() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
    }

    fn at(base: i64, secs: f64) -> i64 {
        base + (secs * 1000.0) as i64
    }

    /// Writes a rollout file the way Codex does (a long `session_meta` first line, then more lines), in the day
    /// folder of its start time.
    fn rollout(home: &Path, id: &str, cwd: &str, began_ms: i64) -> PathBuf {
        let began = jiff::Timestamp::from_millisecond(began_ms).unwrap();
        let day = began.to_zoned_datetime(jiff::tz::TimeZone::UTC).strftime("%Y/%m/%d").to_string();
        rollout_in(home, &day, id, cwd, began_ms)
    }

    fn rollout_in(home: &Path, day: &str, id: &str, cwd: &str, began_ms: i64) -> PathBuf {
        let dir = home.join("sessions").join(day);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("rollout-2026-10-15T21-45-42-{id}.jsonl"));
        let began = jiff::Timestamp::from_millisecond(began_ms).unwrap().to_string();
        let meta = serde_json::json!({
            "timestamp": began, "type": "session_meta",
            "payload": {"id": id, "timestamp": began, "cwd": cwd, "instructions": "x".repeat(50_000)},
        });
        std::fs::write(&path, format!("{meta}\n{{\"type\":\"event_msg\"}}\n")).unwrap();
        path
    }

    fn cwd() -> &'static str {
        if cfg!(windows) { "C:\\work\\repo" } else { "/work/repo" }
    }

    fn find(home: &Path, me: i64, peers: &[i64], cwd: &str, claimed: &[&str]) -> Option<String> {
        let claimed = claimed.iter().map(|s| s.to_string()).collect();
        find_codex_conversation(home, Path::new(cwd), me, peers, &claimed)
    }

    #[test]
    fn finds_the_conversation_the_launched_process_started() {
        let dir = tempfile::tempdir().unwrap();
        let b = t0();
        rollout(dir.path(), "conv-1", cwd(), at(b, 2.5));
        assert_eq!(find(dir.path(), b, &[], cwd(), &[]).as_deref(), Some("conv-1"));
        // The same folder written with a trailing separator (and another case on Windows).
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(find(dir.path(), b, &[], &format!("{}{sep}", cwd()), &[]).as_deref(), Some("conv-1"));
        if cfg!(windows) {
            assert_eq!(find(dir.path(), b, &[], &cwd().to_uppercase(), &[]).as_deref(), Some("conv-1"));
        }
    }

    #[test]
    fn the_folder_may_be_spelled_differently_by_codex() {
        let dir = tempfile::tempdir().unwrap();
        let b = t0();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        // Codex records the resolved path (macOS /private/var, Windows long names and the verbatim prefix).
        let resolved = std::fs::canonicalize(&work).unwrap();
        rollout(dir.path(), "conv", &resolved.to_string_lossy(), at(b, 1.0));
        assert_eq!(find(dir.path(), b, &[], &work.to_string_lossy(), &[]).as_deref(), Some("conv"));
        let dotted = work.join("..").join("work");
        assert_eq!(find(dir.path(), b, &[], &dotted.to_string_lossy(), &[]).as_deref(), Some("conv"));
        assert_eq!(find(dir.path(), b, &[], &dir.path().to_string_lossy(), &[]), None, "another folder");
    }

    #[test]
    fn ignores_other_folders_claimed_ids_and_malformed_files() {
        let dir = tempfile::tempdir().unwrap();
        let b = t0();
        assert_eq!(find(&dir.path().join("missing"), b, &[], cwd(), &[]), None, "no codex home");
        assert_eq!(find(dir.path(), b, &[], cwd(), &[]), None, "no sessions dir");
        rollout(dir.path(), "other-folder", "/somewhere/else", at(b, 1.0));
        let day = dir.path().join("sessions").join(
            jiff::Timestamp::from_millisecond(b)
                .unwrap()
                .to_zoned_datetime(jiff::tz::TimeZone::UTC)
                .strftime("%Y/%m/%d")
                .to_string(),
        );
        std::fs::write(day.join("rollout-garbage.jsonl"), "not json\n").unwrap();
        std::fs::write(day.join("rollout-empty.jsonl"), "").unwrap();
        std::fs::write(day.join("rollout-wrong-type.jsonl"), "{\"type\":\"event_msg\",\"payload\":{}}\n").unwrap();
        std::fs::write(day.join("notes.txt"), "{}").unwrap();
        assert_eq!(find(dir.path(), b, &[], cwd(), &[]), None);
        rollout(dir.path(), "mine", cwd(), at(b, 1.0));
        assert_eq!(find(dir.path(), b, &[], cwd(), &["mine"]), None);
        assert_eq!(find(dir.path(), b, &[], cwd(), &[]).as_deref(), Some("mine"));
    }

    #[test]
    fn a_conversation_must_start_within_seconds_of_the_launch() {
        let dir = tempfile::tempdir().unwrap();
        let b = t0();
        // A codex the user started by hand a minute later, or before the launch: not this session's.
        rollout(dir.path(), "by-hand-later", cwd(), at(b, 60.0));
        rollout(dir.path(), "earlier", cwd(), at(b, -3.0));
        assert_eq!(find(dir.path(), b, &[], cwd(), &[]), None);
        rollout(dir.path(), "ok-late", cwd(), at(b, 29.0));
        rollout(dir.path(), "ok-first", cwd(), at(b, 4.0));
        assert_eq!(find(dir.path(), b, &[], cwd(), &[]).as_deref(), Some("ok-first"), "the earliest wins");
        assert_eq!(find(dir.path(), b, &[], cwd(), &["ok-first"]).as_deref(), Some("ok-late"));
    }

    #[test]
    fn a_conversation_belongs_to_the_latest_launch_before_it() {
        let dir = tempfile::tempdir().unwrap();
        // B launched just now, A a minute earlier (both before the rollout files are written, as in real use).
        let b = t0();
        let a = b - 60_000;
        // A never took a turn; B (a minute later) did.
        rollout(dir.path(), "conv-b", cwd(), at(b, 1.0));
        assert_eq!(find(dir.path(), a, &[b], cwd(), &[]), None, "A cannot claim B's conversation");
        assert_eq!(find(dir.path(), b, &[a], cwd(), &[]).as_deref(), Some("conv-b"));
        // Launched 8 s apart, a conversation 10 s after A's launch is B's, not A's.
        let (a, b) = (t0(), t0() + 8_000);
        let dir = tempfile::tempdir().unwrap();
        rollout(dir.path(), "conv", cwd(), at(a, 10.0));
        assert_eq!(find(dir.path(), a, &[b], cwd(), &[]), None);
        assert_eq!(find(dir.path(), b, &[a], cwd(), &[]).as_deref(), Some("conv"));
        // Launches before this one do not matter.
        assert_eq!(find(dir.path(), a, &[a - 20_000], cwd(), &[]).as_deref(), Some("conv"));
    }

    #[test]
    fn old_files_and_old_day_folders_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let b = t0();
        let stale = rollout(dir.path(), "stale", cwd(), at(b, 1.0));
        let old = std::time::UNIX_EPOCH + Duration::from_millis((b - 3_600_000) as u64);
        std::fs::File::options().write(true).open(&stale).unwrap().set_modified(old).unwrap();
        assert_eq!(find(dir.path(), b, &[], cwd(), &[]), None, "not touched since before the launch");
        let other = tempfile::tempdir().unwrap();
        rollout_in(other.path(), "2001/01/01", "ancient-day", cwd(), at(b, 1.0));
        assert_eq!(find(other.path(), b, &[], cwd(), &[]), None, "day folder far older than the launch");
        rollout(other.path(), "today", cwd(), at(b, 2.0));
        assert_eq!(find(other.path(), b, &[], cwd(), &[]).as_deref(), Some("today"));
    }

    #[test]
    fn platform_defaults_to_plain_agent_names() {
        let p = detect_platform();
        assert_eq!((p.claude_program.as_str(), p.codex_program.as_str()), ("claude", "codex"));
        assert_eq!(p.devin_program, "devin");
        assert_eq!(p.windows, cfg!(windows));
    }
}
