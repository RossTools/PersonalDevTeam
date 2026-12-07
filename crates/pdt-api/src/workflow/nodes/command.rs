//! `command`: runs a program (no shell) or a shell script (PDT-250) with JSON on stdin and reads
//! JSON from stdout, in a scratch folder, the project's checkout or the attempt's worktree. A non-zero exit is an error
//! (so retries and the error port apply); the node's time limit kills the whole process tree.

use crate::error::ApiError;
use crate::workflow::catalog::{BoxFut, Category, KindSpec, NodeKind, Outcome, StepCx, parse, setup_error, spec};
use pdt_core::secret::Redactor;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use ts_rs::TS;

use pdt_core::limits::OUTPUT_CAP;
/// How much of stderr is read before its last `OUTPUT_CAP` bytes are kept (the end says why a command failed).
const STDERR_READ: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ParseAs {
    /// stdout is one JSON value (empty: null).
    #[default]
    Json,
    Text,
}

/// The shell a `script` runs in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Shell {
    #[default]
    Sh,
    Bash,
    Zsh,
    Pwsh,
}

impl Shell {
    fn program(self) -> &'static str {
        match self {
            Shell::Sh => "sh",
            Shell::Bash => "bash",
            Shell::Zsh => "zsh",
            Shell::Pwsh => "pwsh",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("oneOf" = [{"required": ["program"]}, {"required": ["script"]}]))]
#[ts(export)]
pub struct CommandConfig {
    /// The program: a name on PATH or a full path, run without a shell. Or leave it out and write a `script`. It can't
    /// hold `{{…}}` references (only a template's `{{params.*}}`).
    #[serde(default)]
    pub program: String,
    /// The program's arguments. When they give a shell or interpreter code to run (`sh -c`, `python -c`, `cmd /C`),
    /// they can't hold `{{…}}` references, as a `script` can't: put them in `env`.
    #[serde(default)]
    pub args: Vec<String>,
    /// A script, run as `<shell> -c <script>` instead of `program`. It can't hold `{{…}}` references (only a
    /// template's `{{params.*}}`): they would be pasted in unquoted, so a PR title could run code. Put them in `env` and
    /// use `"$NAME"` (`$env:NAME` in pwsh) in the script.
    #[serde(default)]
    #[schemars(extend("x-format" = "code", "x-language" = "sh"))]
    #[ts(optional)]
    pub script: Option<String>,
    /// The shell for `script`.
    #[serde(default)]
    pub shell: Shell,
    /// `scratch` (a fresh folder for the run), `project` (the project's main checkout), `attempt` (the attempt's
    /// worktree) or a full path. It can't hold `{{…}}` references (only a template's `{{params.*}}`).
    #[serde(default = "scratch")]
    pub cwd: String,
    /// Written to stdin as JSON (nothing when absent).
    #[serde(default)]
    #[schemars(extend("x-format" = "code", "x-language" = "json"))]
    #[ts(type = "unknown")]
    pub input: Value,
    /// Added to PDT's environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub parse: ParseAs,
}

fn scratch() -> String {
    "scratch".into()
}

impl CommandConfig {
    /// What runs: the program and its arguments, or the shell with `-c` and the script.
    fn command_line(&self) -> (&str, Vec<&str>) {
        match self.script.as_deref() {
            Some(script) => (self.shell.program(), vec!["-c", script]),
            None => (self.program.as_str(), self.args.iter().map(String::as_str).collect()),
        }
    }
}

/// What a command step outputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CommandOutput {
    pub exit_code: i32,
    /// stdout as JSON (with `parse: json`).
    #[ts(type = "unknown")]
    pub json: Value,
    pub stdout: String,
    /// The end of stderr.
    pub stderr: String,
    /// The JSON said `quiet: true`: nothing to report.
    pub quiet: bool,
}

pub struct Command;

/// The scratch folders of a run's command steps.
pub fn scratch_dir(data_dir: &Path, run_id: &str) -> PathBuf {
    data_dir.join("workflow-scratch").join(run_id)
}

impl NodeKind for Command {
    fn needs_project(&self, config: &Value) -> bool {
        config.get("cwd").and_then(Value::as_str).is_some_and(|c| c.trim() == "project")
    }

    fn spec(&self) -> KindSpec {
        spec::<CommandConfig, CommandOutput>(
            "command",
            1,
            Category::Action,
            "Run a command",
            "Runs a program, or a shell script, with `input` as JSON on stdin and reads its stdout as JSON \
             (`{{steps.<id>.json}}`). A non-zero exit fails the step; `{\"quiet\": true}` on stdout means nothing to \
             report.",
            &[("out", "Then")],
            false,
        )
    }

    /// What it does can't be told apart from doing it twice (PDT-131): cut short, it isn't run again on its own.
    fn rerun_safe(&self, _input: &Value) -> bool {
        false
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: CommandConfig = parse(config)?;
        match (&c.script, c.program.trim().is_empty()) {
            (Some(_), false) => return Err("set program or script, not both".into()),
            (Some(_), true) if !c.args.is_empty() => return Err("args go with program; a script has none".into()),
            (Some(s), true) if s.trim().is_empty() => return Err("script is empty".into()),
            (None, true) => return Err("program is empty (set program or script)".into()),
            _ => {}
        }
        refs_ok(&c)?;
        let cwd = c.cwd.trim();
        // Only a template's parameters are left here, filled in when it is installed.
        if !matches!(cwd, "scratch" | "project" | "attempt") && !cwd.contains("{{") && !Path::new(cwd).is_absolute() {
            return Err(format!("cwd {cwd:?} is not scratch, project, attempt or a full path"));
        }
        Ok(())
    }

    /// A workflow saved before these rules would otherwise still paste outside text into a shell.
    fn check_at_run(&self, config: &Value) -> Result<(), String> {
        refs_ok(&parse(config)?)
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: CommandConfig = parse(&input)?;
            if cx.dry_run {
                let would = match &c.script {
                    Some(script) => format!("run a {} script in {}:\n{script}", c.shell.program(), c.cwd),
                    None => {
                        let line = std::iter::once(c.program.as_str()).chain(c.args.iter().map(String::as_str));
                        format!("run {} in {}", line.collect::<Vec<_>>().join(" "), c.cwd)
                    }
                };
                return Ok(Outcome::would("out", would));
            }
            let dir = working_dir(cx, &c.cwd).await?;
            let out = run_command(&c, &dir, cx.st.store.redactor()).await?;
            Ok(Outcome::next("out", out))
        })
    }
}

/// PDT-412, PDT-824: outside text (an issue title, a webhook body) never becomes code or picks what runs. A `script`, the
/// `program`, the `cwd`, and the `args` of a shell or interpreter told to run code from them (`sh -c`) refuse data
/// references; in `env` (or a plain program's args) they are only ever values. A template's parameters are filled in
/// when it is installed, by the user, so they may stay.
fn refs_ok(c: &CommandConfig) -> Result<(), String> {
    if let Some(script) = &c.script
        && let Some(r) = data_refs(script).into_iter().next()
    {
        return Err(format!(
            "script can't use {{{{{r}}}}}: it would be pasted into the shell unquoted. {}",
            use_env(&r)
        ));
    }
    if let Some(r) = data_refs(&c.program).into_iter().next() {
        return Err(format!(
            "program can't use {{{{{r}}}}}: outside text would choose what runs. Name the program itself"
        ));
    }
    if let Some((r, why)) = code_arg_ref(c) {
        return Err(format!("args can't use {{{{{r}}}}}: {why}, so it would be pasted in unquoted. {}", use_env(&r)));
    }
    if let Some(r) = data_refs(&c.cwd).into_iter().next() {
        return Err(format!(
            "cwd can't use {{{{{r}}}}}: outside text would choose where the command runs. Use scratch, project, \
             attempt or a full path"
        ));
    }
    // PDT-875: `sh` with no script file reads its code from stdin, where `input` goes.
    if c.script.is_none()
        && let Some(reader) = stdin_code_reader(c)
        && let Some(r) =
            pdt_core::workflow::refs::refs_in(&c.input).into_iter().find(|r| r.split('.').next() != Some("params"))
    {
        return Err(format!(
            "input can't use {{{{{r}}}}}: {reader} reads its code from stdin, so it would run as code. {}",
            use_env(&r)
        ));
    }
    Ok(())
}

/// The references in `s` other than a template's `{{params.*}}`.
fn data_refs(s: &str) -> Vec<String> {
    pdt_core::workflow::refs::refs_in(&Value::String(s.to_string()))
        .into_iter()
        .filter(|r| r.split('.').next() != Some("params"))
        .collect()
}

/// How to pass reference `r` safely: through `env`.
fn use_env(r: &str) -> String {
    let name = r
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
        .collect::<String>();
    let name = if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) { "VALUE".into() } else { name };
    format!("Put it in env (\"{name}\": \"{{{{{r}}}}}\") and use \"${name}\" in the code")
}

/// Shells and interpreters that run code given on their command line.
const INTERPRETERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "mksh",
    "ash",
    "fish",
    "csh",
    "tcsh",
    "pwsh",
    "powershell",
    "cmd",
    "python",
    "node",
    "deno",
    "bun",
    "perl",
    "ruby",
    "php",
    "lua",
    "osascript",
];

/// A reference in the args that a shell or interpreter (the program, or one it starts: `env sh -c`) could run as code,
/// and why. With a code flag (`sh -c`, `cmd /C`, `pwsh -Command`) every arg counts; PowerShell runs its args as code
/// unless `-File` names a script; otherwise any flag, since one can carry its code joined on (`--eval=…`, `-c"…"`).
fn code_arg_ref(c: &CommandConfig) -> Option<(String, String)> {
    let names: Vec<String> = std::iter::once(&c.program).chain(&c.args).map(|a| base_name(a)).collect();
    let all = |why: String| c.args.iter().flat_map(|a| data_refs(a)).next().map(|r| (r, why));
    // `env -S "sh -c '…'"` splits its string into a command line, which may start any interpreter.
    if names.iter().any(|n| n == "env")
        && let Some(flag) = c.args.iter().find(|a| split_string_flag(a))
    {
        return all(format!("env {flag} makes them a command line"));
    }
    if !names.iter().any(|n| INTERPRETERS.contains(&n.as_str())) {
        return None;
    }
    let powershell = names.iter().any(|n| matches!(n.as_str(), "powershell" | "pwsh"));
    if let Some(flag) = c.args.iter().find(|a| code_flag(a, powershell)) {
        return all(format!("with {flag} they are run as code"));
    }
    if powershell && !c.args.iter().any(|a| file_flag(a)) {
        return all("PowerShell runs them as code unless -File names a script".into());
    }
    c.args
        .iter()
        .filter(|a| a.trim_start().starts_with(['-', '/']))
        .flat_map(|a| data_refs(a))
        .next()
        .map(|r| (r, "a flag of a shell or interpreter can carry code".into()))
}

/// Shells, for which `-s` (alone or in a cluster) means "read the script from stdin".
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish", "csh", "tcsh"];

/// The shell or interpreter (the program, or one it starts: `env sh`) that reads its code from stdin, if one does:
/// nothing names a script file or hands it code (no args, options only, `-s`, `-`, `pwsh -Command -`). `env -S` could
/// start anything.
fn stdin_code_reader(c: &CommandConfig) -> Option<String> {
    let names: Vec<String> = std::iter::once(&c.program).chain(&c.args).map(|a| base_name(a)).collect();
    if names.iter().any(|n| n == "env") && c.args.iter().any(|a| split_string_flag(a)) {
        return Some("the program env -S starts".into());
    }
    let at = names.iter().position(|n| INTERPRETERS.contains(&n.as_str()))?;
    let name = names[at].as_str();
    let reads = Some(name.to_string());
    let powershell = matches!(name, "powershell" | "pwsh");
    let shell = SHELLS.contains(&name);
    // The interpreter's own args: all of them for the program, those after it when another program starts it.
    let mut args = c.args[at..].iter().map(|a| a.trim());
    while let Some(a) = args.next() {
        if a == "-" {
            return reads;
        }
        // A flag that takes the next arg as its value, not a script file.
        if value_flag(name, a) {
            args.next();
            continue;
        }
        // `deno run -`, `bun run -`: the script comes after the subcommand.
        if matches!(name, "deno" | "bun") && a == "run" {
            continue;
        }
        // A shell's cluster (`-eus`, `-euo pipefail`, `+o`): `c` takes code from the args, `s` reads it from stdin,
        // `o` and `O` (fish: `C`, `d`, `o`, `f`, `p`, `D`) take the next arg as their value, the rest are settings.
        if shell
            && let Some(f) =
                a.strip_prefix(['-', '+']).filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_alphabetic()))
        {
            let minus = a.starts_with('-');
            if minus && f.contains('c') {
                return None;
            }
            if minus && f.contains('s') {
                return reads;
            }
            let takes_value = |c: char| match name {
                // fish: init command, debug categories and output, features, profile file, stack frames.
                "fish" => matches!(c, 'C' | 'd' | 'o' | 'f' | 'p' | 'D'),
                _ => matches!(c, 'o' | 'O'),
            };
            for _ in f.chars().filter(|c| takes_value(*c)) {
                args.next();
            }
            continue;
        }
        // Code or a script given on the command line, unless it is `-` (stdin).
        if code_flag(a, powershell) || (powershell && file_flag(a)) {
            return if args.next() == Some("-") { reads } else { None };
        }
        let option = a.starts_with(['-', '+']) || (name == "cmd" && a.starts_with('/'));
        if !option {
            return None;
        }
    }
    reads
}

/// A flag of interpreter `name` that takes the next arg as its value (`bash -o pipefail`, `node -r dotenv/config`),
/// so that arg isn't a script file. Joined values (`--require=x`, `-Ilib`) are a single arg and need nothing here.
fn value_flag(name: &str, arg: &str) -> bool {
    let flags: &[&str] = match name {
        "bash" => &["--rcfile", "--init-file"],
        "fish" => &["--init-command", "--features", "--debug", "--debug-output", "--profile"],
        "python" => &["-W", "-X", "--check-hash-based-pycs"],
        "node" => &[
            "-r",
            "--require",
            "--import",
            "--loader",
            "--experimental-loader",
            "-C",
            "--conditions",
            "--env-file",
            "--input-type",
            "--title",
            "--inspect-port",
        ],
        "ruby" => &["-r", "-I", "-C", "-E", "--encoding", "--external-encoding", "--internal-encoding"],
        "perl" => &["-I", "-M", "-m"],
        "php" => &["-d", "-c", "-z"],
        "lua" => &["-l"],
        "osascript" => &["-l", "-s"],
        "deno" | "bun" => &["--config", "-c", "--import-map", "--env-file", "-r", "--preload", "--cwd"],
        "pwsh" | "powershell" => {
            let a = arg.to_ascii_lowercase();
            return matches!(
                a.as_str(),
                "-executionpolicy"
                    | "-ex"
                    | "-ep"
                    | "-workingdirectory"
                    | "-wd"
                    | "-outputformat"
                    | "-of"
                    | "-o"
                    | "-inputformat"
                    | "-if"
                    | "-inp"
                    | "-windowstyle"
                    | "-w"
                    | "-configurationname"
                    | "-config"
                    | "-settingsfile"
                    | "-settings"
                    | "-custompipename"
                    | "-version"
                    | "-v"
            );
        }
        _ => &[],
    };
    flags.contains(&arg)
}

/// `/usr/bin/python3.12` → `python`; `C:\\Windows\\cmd.exe` → `cmd`.
fn base_name(program: &str) -> String {
    let name = program.trim().rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-').to_string()
}

/// A flag that hands an interpreter code to run: `-c`, `-e`, `-r`, `-p` (or a cluster with one, `-lc`, `-euxc`),
/// `/C`, `/K`, `-Command`, `-EncodedCommand`, `--eval`, `--print`, `--command`, `eval`.
fn code_flag(arg: &str, powershell: bool) -> bool {
    let a = arg.trim().to_ascii_lowercase();
    if matches!(
        a.as_str(),
        "/c" | "/k" | "-command" | "-encodedcommand" | "--eval" | "--print" | "--command" | "--exec" | "eval"
    ) {
        return true;
    }
    // PowerShell takes any prefix of a parameter's name (`-Comm`).
    if a.len() > 2 && ("-command".starts_with(&a) || "-encodedcommand".starts_with(&a)) {
        return true;
    }
    // A cluster of any length (`bash -euxc`); PowerShell's own word-long parameters (`-NoProfile`) aren't clusters.
    let Some(cluster) = a.strip_prefix('-') else { return false };
    !cluster.is_empty()
        && (!powershell || cluster.len() <= 3)
        && cluster.chars().all(|c| c.is_ascii_alphabetic())
        && cluster.chars().any(|c| matches!(c, 'c' | 'e' | 'r' | 'p'))
}

/// `env`'s `-S` (alone, in a cluster or with its string joined on) or `--split-string`.
fn split_string_flag(arg: &str) -> bool {
    let a = arg.trim();
    if a.starts_with("--split-string") {
        return true;
    }
    a.strip_prefix('-').is_some_and(|rest| {
        !rest.starts_with('-') && rest.chars().take_while(char::is_ascii_alphabetic).any(|c| c == 'S')
    })
}

/// PowerShell's `-File` (or a prefix of it, `-f`): the args after it go to a script, not run as code.
fn file_flag(arg: &str) -> bool {
    let a = arg.trim().to_ascii_lowercase();
    a.len() > 1 && "-file".starts_with(&a)
}

async fn working_dir(cx: &StepCx<'_>, cwd: &str) -> Result<PathBuf, String> {
    let st = cx.st;
    match cwd.trim() {
        "scratch" => {
            let d = scratch_dir(&st.data_dir, &cx.run.id);
            tokio::fs::create_dir_all(&d)
                .await
                .map_err(|e| ApiError::io("making the scratch folder", e).to_string())?;
            Ok(d)
        }
        "project" => {
            let id = cx.run.project_id.as_deref().ok_or_else(|| setup_error("the run has no project to run in"))?;
            let p = st
                .store
                .get_project(id)
                .await
                .map_err(crate::workflow::err)?
                .ok_or_else(|| setup_error("the run's project is gone"))?;
            Ok(PathBuf::from(p.repo_path))
        }
        "attempt" => {
            let id = cx.run.attempt_id.as_deref().ok_or("the run has no attempt")?;
            let a = st.store.get_attempt(id).await.map_err(crate::workflow::err)?.ok_or("the run's attempt is gone")?;
            a.worktree_path.map(PathBuf::from).ok_or_else(|| "the attempt has no worktree".into())
        }
        path => Ok(PathBuf::from(path)),
    }
}

/// Kills the child's whole process tree when dropped (a time limit drops the step's future).
pub(crate) struct TreeGuard(pub(crate) Option<u32>);

impl Drop for TreeGuard {
    fn drop(&mut self) {
        // The child leads its own process group; on Windows taskkill starts on a thread of its own.
        if let Some(pid) = self.0 {
            pdt_agents::proc::kill_group(pid);
        }
    }
}

/// Reads all of `r`, keeping the first `cap` bytes.
pub(crate) async fn read_capped(mut r: impl AsyncRead + Unpin, cap: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    let mut cut = false;
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => return (kept, cut),
            Ok(n) => {
                let room = cap.saturating_sub(kept.len());
                kept.extend_from_slice(&buf[..n.min(room)]);
                cut |= n > room;
            }
        }
    }
}

/// Reads all of `r`, keeping the last `cap` bytes.
pub(crate) async fn read_tail(mut r: impl AsyncRead + Unpin, cap: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                kept.extend_from_slice(&buf[..n]);
                // Trimmed in batches, so it isn't moved on every read.
                if kept.len() > cap * 2 {
                    kept.drain(..kept.len() - cap);
                }
            }
        }
    }
    if kept.len() > cap {
        kept.drain(..kept.len() - cap);
    }
    kept
}

fn tail(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &s[start..])
}

/// Runs the step's command. What it printed is redacted before it is cut to size, so a value across the cut is never
/// left half there (the store redacts the step's record again, whole values only).
pub(crate) async fn run_command(c: &CommandConfig, dir: &Path, r: &Redactor) -> Result<CommandOutput, String> {
    let (program, args) = c.command_line();
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(&args)
        .current_dir(dir)
        .envs(&c.env)
        .stdin(if c.input.is_null() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = pdt_agents::launch::spawn_child(cmd).await.map_err(|e| format!("could not run {program}: {e}"))?;
    let mut guard = TreeGuard(child.id());
    if let Some(mut stdin) = child.stdin.take() {
        let body = serde_json::to_vec(&c.input).unwrap_or_default();
        // A program that doesn't read stdin closes it early: that is not an error.
        let _ = stdin.write_all(&body).await;
        drop(stdin);
    }
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take().ok_or("no stderr")?;
    let (out, err, status) =
        tokio::join!(read_capped(stdout, OUTPUT_CAP), read_capped(stderr, STDERR_READ), child.wait());
    let status = status.map_err(crate::workflow::err)?;
    guard.0 = None;
    let stdout = r.string_cut(&String::from_utf8_lossy(&out.0), out.1);
    let stderr = tail(&r.string_cut(&String::from_utf8_lossy(&err.0), err.1), OUTPUT_CAP);
    let code = status.code().unwrap_or(-1);
    if !status.success() {
        let last: Vec<&str> = stderr.lines().rev().filter(|l| !l.trim().is_empty()).take(5).collect();
        let last: Vec<&str> = last.into_iter().rev().collect();
        let why = if last.is_empty() { tail(stdout.trim(), 500) } else { last.join("\n") };
        return Err(format!("{program} exited with {code}: {why}"));
    }
    let json = match c.parse {
        ParseAs::Text => Value::Null,
        ParseAs::Json if stdout.trim().is_empty() => Value::Null,
        ParseAs::Json if out.1 => return Err(format!("stdout is longer than {OUTPUT_CAP} bytes")),
        ParseAs::Json => serde_json::from_str(stdout.trim())
            .map_err(|e| format!("stdout is not JSON ({e}); use parse: text for plain output"))?,
    };
    let quiet = json.get("quiet").and_then(|q| q.as_bool()) == Some(true);
    Ok(CommandOutput { exit_code: code, json, stdout, stderr, quiet })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_tail_keeps_the_end() {
        let input: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(read_tail(&input[..], 1000).await, &input[input.len() - 1000..]);
        assert_eq!(read_tail(&b"short"[..], 1000).await, b"short");
    }

    #[test]
    fn names_interpreters_and_their_code_flags() {
        for (p, want) in
            [("/usr/bin/python3.12", "python"), ("C:\\Windows\\System32\\CMD.EXE", "cmd"), ("bash", "bash")]
        {
            assert_eq!(base_name(p), want);
        }
        for f in ["-c", "-lc", "-euxc", "-e", "-ne", "/C", "-Command", "--eval", "-p", "eval"] {
            assert!(code_flag(f, false), "{f}");
        }
        for f in ["-c", "-Command", "-Comm", "-Comma", "-Enc", "-ec"] {
            assert!(code_flag(f, true), "{f}");
        }
        for f in ["--", "-", "--verbose", "script.sh", "-x", "{{trigger.title}}"] {
            assert!(!code_flag(f, false), "{f}");
        }
        assert!(!code_flag("-NoProfile", true));
        for f in ["-S", "-iS", "-Ssh -c x", "--split-string=sh -c x", "--split-string"] {
            assert!(split_string_flag(f), "{f}");
        }
        for f in ["-s", "-i", "--", "sh", "--unset=S"] {
            assert!(!split_string_flag(f), "{f}");
        }
    }
}
