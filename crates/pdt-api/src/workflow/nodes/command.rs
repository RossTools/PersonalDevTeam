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
    /// they can't hold `{{…}}` references, as a `script` can't: put them in `env`. Nor can the value of a flag that
    /// runs a command or reads settings (`git -c`, `rsync -e`, `tar --to-command`, `curl -K`, `sed -e`).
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
            let written: CommandConfig = parse(&cx.st.registry().catalog().current_config(cx.node)?)?;
            if let Some((r, value)) = option_from_ref(&written.args, &c.args) {
                return Err(format!(
                    "args: {{{{{r}}}}} came to {value:?}, which {} would read as an option. Put \"--\" before it in \
                     args, or pass it in env",
                    c.program
                ));
            }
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

/// PDT-412, PDT-824, PDT-886: outside text (an issue title, a webhook body) never becomes code or picks what runs. A
/// `script`, the `program`, the `cwd`, the `args` of a shell or interpreter told to run code from them (`sh -c`), and
/// the args a wrapper (`env`, `timeout`, `xargs`) reads before the program it starts refuse data references. In `env`
/// they are only ever values. PDT-967: neither can the value of a flag that takes a command, settings or a script
/// (`git -c`, `rsync -e`, `tar --to-command`, `sed -e`). In a plain program's other args they are values unless they
/// come to something starting with `-`, which `option_from_ref` refuses as the step runs. A template's parameters are
/// filled in when it is installed, by the user, so they may stay.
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
    if let Some((r, wrapper)) = wrapper_arg_ref(c) {
        return Err(format!(
            "args can't use {{{{{r}}}}}: {wrapper} reads it as an option or as the program to start, so outside text \
             could choose what runs. {}",
            use_env(&r)
        ));
    }
    if let Some((r, why)) = code_arg_ref(c) {
        return Err(format!("args can't use {{{{{r}}}}}: {why}, so it would be pasted in unquoted. {}", use_env(&r)));
    }
    if let Some((r, why)) = command_value_ref(c).or_else(|| git_command_arg_ref(c)) {
        return Err(format!(
            "args can't use {{{{{r}}}}}: {why}, so outside text could run code. Write that value in the step itself"
        ));
    }
    if let Some(r) = data_refs(&c.cwd).into_iter().next() {
        return Err(format!(
            "cwd can't use {{{{{r}}}}}: outside text would choose where the command runs. Use scratch, project, \
             attempt or a full path"
        ));
    }
    // PDT-875: `sh` with no script file reads its code from stdin, where `input` goes (PDT-886: or `sh /dev/stdin`).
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
    "tclsh",
    "wish",
    "expect",
    "rscript",
    "julia",
    "tsx",
    "ts-node",
    "npx",
    "npm",
    "su",
    "flock",
    "awk",
    "gawk",
    "mawk",
    "nawk",
    "ssh",
    "make",
    "gmake",
    "bmake",
    "watch",
    "parallel",
];

/// Programs that take every arg as code or a command line: `ssh` runs them on the host, `make` expands `$(shell …)` in
/// them, `watch` and `parallel` hand them to a shell.
const ALL_CODE: &[&str] = &["ssh", "make", "gmake", "bmake", "watch", "parallel"];

/// awk takes its first arg as code unless `-f` names a script.
const AWKS: &[&str] = &["awk", "gawk", "mawk", "nawk"];

/// Programs that start the program named in their args (`env sh`, `timeout 10 sh`, `xargs sh`).
const WRAPPERS: &[&str] = &[
    "env",
    "timeout",
    "nice",
    "nohup",
    "xargs",
    "stdbuf",
    "ionice",
    "chrt",
    "taskset",
    "setsid",
    "sudo",
    "doas",
    "command",
    "exec",
    "time",
    "caffeinate",
    "unbuffer",
    "flock",
    "chroot",
    "npx",
    "pnpx",
    "bunx",
    "uvx",
];

/// PDT-992: package runners and the subcommands after which they start the program, package or script their next arg
/// names (`pnpm dlx`, `uv run`, `go run`); `uv tool` is a runner too (`uv tool run`).
fn runner_starts(runner: &str) -> &'static [&'static str] {
    match runner {
        "npm" => &["exec", "x", "run", "run-script"],
        "pnpm" | "yarn" => &["exec", "dlx", "run"],
        "bun" => &["x", "exec", "run"],
        "uv" => &["run", "tool"],
        "uv tool" => &["run"],
        "pipx" => &["run"],
        "go" => &["run"],
        _ => &[],
    }
}

/// A package runner (or one of its subcommands: `pnpm dlx`) that starts the program its args name.
fn is_runner(wrapper: &str) -> bool {
    let first = wrapper.split(' ').next().unwrap_or_default();
    matches!(first, "npx" | "pnpx" | "bunx" | "uvx") || !runner_starts(first).is_empty()
}

/// A package runner's flag that takes no value (`npx --yes`, `go run -race`). Runners take far more flags with a value
/// than could be listed (npm and pnpm any config key as `--key value`), so any other flag written without `=` may take
/// the next arg, and that arg isn't the program or subcommand.
fn runner_flag_alone(wrapper: &str, arg: &str) -> bool {
    let first = wrapper.split(' ').next().unwrap_or_default();
    if arg == "--" || arg.contains('=') {
        return true;
    }
    // npm's and pnpm's `--no-<key>` sets a config key to false.
    if matches!(first, "npm" | "npx" | "pnpm" | "pnpx") && arg.starts_with("--no-") {
        return true;
    }
    let flags: &[&str] = match first {
        "npm" | "npx" => &[
            "-y",
            "--yes",
            "--no",
            "-q",
            "--quiet",
            "-s",
            "--silent",
            "--offline",
            "--prefer-offline",
            "--prefer-online",
            "--ignore-existing",
            "--workspaces",
            "-ws",
            "--include-workspace-root",
            "--if-present",
            "--foreground-scripts",
        ],
        "pnpm" | "pnpx" => &[
            "-r",
            "--recursive",
            "-w",
            "--workspace-root",
            "-c",
            "--shell-mode",
            "--parallel",
            "-s",
            "--silent",
            "--if-present",
            "--stream",
            "--offline",
            "--prefer-offline",
            "--aggregate-output",
        ],
        "yarn" => &["-A", "--all", "-R", "--recursive", "-q", "--quiet", "-T", "--top-level", "--silent"],
        "bun" | "bunx" => &["-b", "--bun", "--silent", "--watch", "--hot", "--smol", "--no-install", "--if-present"],
        "uv" | "uvx" => &[
            "-q",
            "--quiet",
            "-v",
            "--verbose",
            "-n",
            "--no-cache",
            "--offline",
            "--isolated",
            "--frozen",
            "--locked",
            "--no-sync",
            "--no-project",
            "--no-dev",
            "--no-config",
            "--all-extras",
            "--all-packages",
            "--active",
            "--refresh",
            "-s",
            "--script",
            "--exact",
            "--preview",
            "--native-tls",
        ],
        "pipx" => &["-v", "--verbose", "-q", "--quiet", "--no-cache", "--pypackages", "--system-site-packages"],
        // Go's flags take one dash or two.
        "go" => {
            let a = if arg.starts_with("--") { &arg[1..] } else { arg };
            return [
                "-a",
                "-n",
                "-x",
                "-v",
                "-race",
                "-msan",
                "-asan",
                "-cover",
                "-trimpath",
                "-work",
                "-linkshared",
                "-modcacherw",
            ]
            .contains(&a);
        }
        _ => &[],
    };
    flags.contains(&arg)
}

/// A wrapper's flag that takes the next arg as its value (`timeout -s KILL`, `nice -n 5`).
fn wrapper_value_flag(wrapper: &str, arg: &str) -> bool {
    let flags: &[&str] = match wrapper {
        "env" => &["-u", "--unset", "-C", "--chdir", "-P"],
        "timeout" => &["-s", "--signal", "-k", "--kill-after"],
        "nice" => &["-n", "--adjustment"],
        "xargs" => &[
            "-I",
            "-L",
            "-n",
            "-P",
            "-s",
            "-d",
            "-E",
            "-a",
            "--arg-file",
            "--delimiter",
            "--max-args",
            "--max-lines",
            "--max-procs",
            "--max-chars",
            "--process-slot-var",
        ],
        "stdbuf" => &["-i", "-o", "-e"],
        "ionice" => &["-c", "-n", "-p", "-P", "-u", "--class", "--classdata"],
        "taskset" => &["-c", "--cpu-list"],
        "sudo" => &["-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U", "-T", "--user", "--group", "--chdir"],
        "doas" => &["-u", "-C"],
        "time" => &["-f", "-o", "--format", "--output"],
        "caffeinate" => &["-t", "-w"],
        "flock" => &["-w", "--timeout", "-E", "--conflict-exit-code"],
        "chroot" => &["--userspec", "--groups"],
        _ => &[],
    };
    flags.contains(&arg)
}

/// A reference among the args a wrapper (the program, or one another wrapper starts) reads before the program it
/// starts, and that wrapper: there outside text could be an option (`-S sh -c …`) or the program itself. `find -exec`
/// counts too, as do a package runner's args before and after its subcommand (`yarn {{r}}`, `pnpm dlx {{r}}`).
fn wrapper_arg_ref(c: &CommandConfig) -> Option<(String, String)> {
    let first = base_name(&c.program);
    let mut wrapper = WRAPPERS.contains(&first.as_str()).then_some(first.clone());
    // flock and chroot name a lock file or a folder before the program.
    let mut skip = usize::from(matches!(first.as_str(), "flock" | "chroot"));
    let mut find = first == "find";
    let mut runner = (!runner_starts(&first).is_empty()).then_some(first.clone());
    let mut value_next = false;
    for a in &c.args {
        let t = a.trim();
        if find && wrapper.is_none() {
            if matches!(t, "-exec" | "-execdir" | "-ok" | "-okdir") {
                wrapper = Some("find -exec".into());
            }
            continue;
        }
        if let Some(rn) = runner.clone().filter(|_| wrapper.is_none()) {
            if let Some(r) = data_refs(a).into_iter().next() {
                return Some((r, rn));
            }
            if std::mem::take(&mut value_next) {
                continue;
            }
            if t.starts_with('-') {
                value_next = !runner_flag_alone(&rn, t);
                continue;
            }
            // Its subcommand: one that starts a program, another runner (`uv tool`), or one that ends the check.
            runner = None;
            if runner_starts(&rn).contains(&t) {
                let sub = format!("{rn} {t}");
                if runner_starts(&sub).is_empty() {
                    wrapper = Some(sub);
                } else {
                    runner = Some(sub);
                }
            }
            continue;
        }
        let w = wrapper.clone()?;
        if let Some(r) = data_refs(a).into_iter().next() {
            return Some((r, w));
        }
        if std::mem::take(&mut value_next) {
            continue;
        }
        if wrapper_value_flag(&w, t) {
            value_next = true;
            continue;
        }
        if is_runner(&w) && t.starts_with('-') {
            value_next = !runner_flag_alone(&w, t);
            continue;
        }
        // Options, `NAME=value`, and durations, priorities and CPU masks (`10s`, `-5`, `0x3`).
        if t.starts_with(['-', '+']) || t.contains('=') || t.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        // The program it starts, which may be a wrapper too.
        let name = base_name(t);
        skip = usize::from(matches!(name.as_str(), "flock" | "chroot"));
        find = name == "find";
        runner = (!runner_starts(&name).is_empty()).then_some(name.clone());
        wrapper = WRAPPERS.contains(&name.as_str()).then_some(name);
    }
    None
}

/// `-`, or a path that is stdin (`/dev/stdin`, `/dev/fd/0`, `/proc/self/fd/0`).
fn stdin_arg(arg: &str) -> bool {
    let a = arg.trim();
    if a == "-" {
        return true;
    }
    let mut parts = a.rsplit(['/', '\\']).filter(|p| !p.is_empty() && *p != ".");
    let last = parts.next().unwrap_or_default();
    a.contains('/')
        && (last == "stdin" || (!last.is_empty() && last.chars().all(|c| c == '0') && parts.next() == Some("fd")))
}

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
    if let Some(n) = names.iter().find(|n| ALL_CODE.contains(&n.as_str())) {
        return all(format!("{n} runs them as code or a command line"));
    }
    if names.iter().any(|n| AWKS.contains(&n.as_str())) && !c.args.iter().any(|a| awk_file_flag(a)) {
        return all("awk runs its first arg as code unless -f names a script".into());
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

/// PDT-967: flags whose value a program (not a shell or interpreter) runs as a command, reads as settings that can
/// name one (`git -c core.fsmonitor=…`, `ssh -o ProxyCommand=…`), takes as a script, or (PDT-992) points it at a
/// folder whose settings can (`git -C`, `--git-dir`: a bare repository committed as plain files can set
/// `core.fsmonitor`), separate or joined on.
fn command_value_flags(program: &str, names: &[String]) -> Vec<&'static str> {
    let has = |words: &[&str]| names.iter().any(|n| words.contains(&n.as_str()));
    match program {
        "git" => {
            let mut flags = vec![
                "-c",
                "--config-env",
                "--config",
                "-C",
                "--git-dir",
                "--work-tree",
                "--exec-path",
                "--upload-pack",
                "--receive-pack",
                "--exec",
                "--extcmd",
                "--template",
            ];
            // `rebase -x`, `difftool -x` run a command; `clone -u`, `ls-remote -u` name the upload-pack to run;
            // `grep -O` opens the files in the program it names; `send-email` runs its `--*-cmd`s and a
            // `--smtp-server` that is a path.
            if has(&["rebase", "difftool"]) {
                flags.push("-x");
            }
            if has(&["clone", "ls-remote"]) {
                flags.push("-u");
            }
            if has(&["grep"]) {
                flags.extend(["-O", "--open-files-in-pager"]);
            }
            if has(&["send-email"]) {
                flags.extend(["--to-cmd", "--cc-cmd", "--header-cmd", "--sendmail-cmd", "--smtp-server"]);
            }
            flags
        }
        "rsync" => vec!["-e", "--rsh", "--rsync-path"],
        "tar" | "gtar" | "bsdtar" => vec![
            "--to-command",
            "-I",
            "--use-compress-program",
            "--checkpoint-action",
            "--info-script",
            "--new-volume-script",
            "-F",
            "--rsh-command",
            "--rmt-command",
        ],
        "scp" | "sftp" => vec!["-o", "-S", "-F", "-D"],
        "curl" => vec!["-K", "--config"],
        "wget" => vec!["--use-askpass", "-e", "--execute", "--config"],
        "zip" => vec!["-TT", "--unzip-command"],
        "sed" | "gsed" => vec!["-e", "--expression"],
        "rg" => vec!["--pre"],
        "script" => vec!["-c", "--command"],
        "pandoc" => vec!["-F", "--filter", "-L", "--lua-filter"],
        // `go test -exec`, `go build -toolexec` run the program they name.
        "go" => vec!["-exec", "-toolexec"],
        _ => vec![],
    }
}

/// A reference in the value of a flag from `command_value_flags` (`git -c {{r}}`, `--to-command={{r}}`, `-e{{r}}`,
/// `rsync -avze {{r}}`) for the program or one a wrapper starts, or in `sed`'s script when no `-e` or `-f` gives one,
/// and why.
fn command_value_ref(c: &CommandConfig) -> Option<(String, String)> {
    let names: Vec<String> = std::iter::once(&c.program).chain(&c.args).map(|a| base_name(a)).collect();
    for program in names.iter().filter(|n| !command_value_flags(n, &names).is_empty()) {
        let flags = command_value_flags(program, &names);
        // The flag an arg is the value of, or has its value joined on.
        let takes = |a: &str| -> Option<String> {
            let a = a.trim();
            if let Some(f) = flags.iter().find(|f| a == **f) {
                return Some(f.to_string());
            }
            if let Some(f) = flags.iter().find(|f| f.starts_with("--") && a.starts_with(&format!("{f}="))) {
                return Some(f.to_string());
            }
            // A short flag at the end of a cluster (`-avze`) or with its value joined on (`-essh`, `-avzessh`).
            let cluster = a.strip_prefix('-').filter(|r| !r.starts_with('-'))?;
            flags.iter().filter(|f| !f.starts_with("--")).find_map(|f| {
                let at = cluster.find(&f[1..])?;
                cluster[..at].chars().all(|c| c.is_ascii_alphanumeric()).then(|| f.to_string())
            })
        };
        for (i, a) in c.args.iter().enumerate() {
            let Some(r) = data_refs(a).into_iter().next() else { continue };
            let flag = takes(a).or_else(|| i.checked_sub(1).and_then(|p| takes(&c.args[p])));
            if let Some(flag) = flag {
                return Some((r, format!("{program} {flag} runs its value as a command or reads it as settings")));
            }
        }
        // sed's own args: all of them for the program, those after it when a wrapper starts it.
        let from = if base_name(&c.program) == *program {
            0
        } else {
            c.args.iter().position(|a| base_name(a) == *program).map_or(0, |i| i + 1)
        };
        let own = &c.args[from..];
        let script_flag = |a: &String| {
            let a = a.trim();
            a.starts_with("--file") || takes(a).is_some() || a.strip_prefix('-').is_some_and(|r| r.starts_with('f'))
        };
        if matches!(program.as_str(), "sed" | "gsed")
            && !own.iter().any(script_flag)
            && let Some(r) =
                own.iter().find(|a| !a.trim_start().starts_with('-')).and_then(|a| data_refs(a).into_iter().next())
        {
            return Some((r, "sed runs its first arg as a script unless -e or -f gives one".into()));
        }
    }
    None
}

/// PDT-1019: git's options before its subcommand that take the next arg as their value (`git -C dir config …`).
const GIT_VALUE_FLAGS: &[&str] =
    &["-c", "-C", "--git-dir", "--work-tree", "--namespace", "--config-env", "--super-prefix"];

/// A reference in the args of a git subcommand (for git as the program or one a wrapper starts) that takes them as
/// settings or a command: `config` writes settings the next git command runs (`core.sshCommand`, `alias.*`), and
/// `submodule foreach` and `bisect run` run theirs; or one that picks the subcommand (`git {{r}}`), and why.
fn git_command_arg_ref(c: &CommandConfig) -> Option<(String, String)> {
    let args: &[String] = if base_name(&c.program) == "git" {
        &c.args
    } else {
        let at = c.args.iter().position(|a| base_name(a) == "git")?;
        &c.args[at + 1..]
    };
    // The first arg that isn't an option, or an option's value, from `from`.
    let word = |from: usize, value_flags: &[&str]| -> Option<usize> {
        let mut value_next = false;
        (from..args.len()).find(|&i| {
            let t = args[i].trim();
            if std::mem::take(&mut value_next) {
                return false;
            }
            if value_flags.contains(&t) {
                value_next = true;
                return false;
            }
            !t.starts_with('-')
        })
    };
    let first_ref = |from: usize| args[from..].iter().flat_map(|a| data_refs(a)).next();
    let sub = word(0, GIT_VALUE_FLAGS)?;
    if let Some(r) = data_refs(&args[sub]).into_iter().next() {
        return Some((r, "it would pick git's subcommand".into()));
    }
    let (inner, what) = match args[sub].trim() {
        "config" => {
            return first_ref(sub + 1).map(|r| (r, "git config writes settings that later git commands run".into()));
        }
        "submodule" => ("foreach", "git submodule foreach runs its args as a shell command"),
        "bisect" => ("run", "git bisect run runs its args as a command"),
        _ => return None,
    };
    let next = word(sub + 1, &[])?;
    if let Some(r) = data_refs(&args[next]).into_iter().next() {
        return Some((r, format!("it would pick what git {} does", args[sub].trim())));
    }
    (args[next].trim() == inner).then(|| first_ref(next + 1).map(|r| (r, what.to_string()))).flatten()
}

/// Shells, for which `-s` (alone or in a cluster) means "read the script from stdin".
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish", "csh", "tcsh"];

/// The shell or interpreter (the program, or one it starts: `env sh`) that reads its code from stdin, if one does:
/// nothing names a script file or hands it code (no args, options only, `-s`, `-`, `/dev/stdin`, `pwsh -Command -`),
/// `ssh` with no remote command, `awk -f -`, `make -f -`. `env -S` could start anything; `xargs` pastes stdin into
/// an interpreter's args.
fn stdin_code_reader(c: &CommandConfig) -> Option<String> {
    let names: Vec<String> = std::iter::once(&c.program).chain(&c.args).map(|a| base_name(a)).collect();
    if names.iter().any(|n| n == "env") && c.args.iter().any(|a| split_string_flag(a)) {
        return Some("the program env -S starts".into());
    }
    // xargs pastes stdin into the args of what it starts (`xargs -I{} sh -c 'echo {}'`); parallel into a shell's.
    if let Some(x) = names.iter().position(|n| n == "xargs" || n == "parallel")
        && (names[x] == "parallel" || names[x + 1..].iter().any(|n| INTERPRETERS.contains(&n.as_str())))
    {
        return Some(format!("{} with a shell or interpreter", names[x]));
    }
    let at = names.iter().position(|n| INTERPRETERS.contains(&n.as_str()))?;
    let name = names[at].as_str();
    let reads = Some(name.to_string());
    let rest = &c.args[at..];
    match name {
        // With no command after the host, the host's shell reads stdin; with one, it is a command line on the host.
        "ssh" => {
            let mut args = rest.iter().map(|a| a.trim());
            while let Some(a) = args.next() {
                if ssh_value_flag(a) {
                    args.next();
                } else if !a.starts_with('-') {
                    let after: Vec<&str> = args.collect();
                    return (after.is_empty() || after.iter().any(|w| INTERPRETERS.contains(&base_name(w).as_str())))
                        .then(|| name.to_string());
                }
            }
            return None;
        }
        // Their code comes from stdin only when `-f` names it.
        "make" | "gmake" | "bmake" | "awk" | "gawk" | "mawk" | "nawk" => {
            let mut args = rest.iter().map(|a| a.trim());
            while let Some(a) = args.next() {
                let joined = a.strip_prefix("--file=").or_else(|| a.strip_prefix("--makefile=")).or_else(|| {
                    a.strip_prefix("-f").filter(|v| (!v.is_empty() && !v.starts_with(['-', '='])) || *v == "-")
                });
                let file = match joined {
                    Some(v) => Some(v),
                    None if matches!(a, "-f" | "--file" | "--makefile") => args.next(),
                    None => None,
                };
                if file.is_some_and(stdin_arg) {
                    return reads;
                }
            }
            return None;
        }
        "npm" | "npx" | "watch" | "su" | "flock" => return None,
        _ => {}
    }
    let powershell = matches!(name, "powershell" | "pwsh");
    let shell = SHELLS.contains(&name);
    // The interpreter's own args: all of them for the program, those after it when another program starts it.
    let mut args = rest.iter().map(|a| a.trim());
    while let Some(a) = args.next() {
        if stdin_arg(a) {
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
        // Code or a script given on the command line, unless it is stdin (`-`, `/dev/stdin`).
        if code_flag(a, powershell) || (powershell && file_flag(a)) {
            return if args.next().is_some_and(stdin_arg) { reads } else { None };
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

/// An ssh option that takes the next arg as its value (`-p 22`, `-i key`), so that arg isn't the host.
fn ssh_value_flag(arg: &str) -> bool {
    matches!(
        arg,
        "-B" | "-b"
            | "-c"
            | "-D"
            | "-E"
            | "-e"
            | "-F"
            | "-I"
            | "-i"
            | "-J"
            | "-L"
            | "-l"
            | "-m"
            | "-O"
            | "-o"
            | "-P"
            | "-p"
            | "-Q"
            | "-R"
            | "-S"
            | "-W"
            | "-w"
    )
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

/// PDT-886: an arg written as a reference (not as a flag) that came to something starting with `-`, before any `--`:
/// the program would read outside text as an option (`git fetch origin --upload-pack=…`). The reference and its value.
fn option_from_ref(written: &[String], resolved: &[String]) -> Option<(String, String)> {
    for (w, v) in written.iter().zip(resolved) {
        if w.trim() == "--" {
            return None;
        }
        if w.trim_start().starts_with('-') || !v.trim_start().starts_with('-') {
            continue;
        }
        if let Some(r) = data_refs(w).into_iter().next() {
            return Some((r, v.clone()));
        }
    }
    None
}

/// awk's `-f` (or `--file`, `-ffile`, `--file=file`): its program comes from a file.
fn awk_file_flag(arg: &str) -> bool {
    let a = arg.trim();
    a.starts_with("-f") || a.starts_with("--file")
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
            // A remote attempt's worktree is on that instance; its path names no folder here (PDT-941).
            if a.instance_id.is_some() {
                return Err("the attempt's worktree is on a remote instance and a command step runs here: run it in \
                            scratch or project"
                    .into());
            }
            a.local_worktree().ok_or_else(|| "the attempt has no worktree".into())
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
        for a in ["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0", "//dev//stdin", "/dev/./stdin", "../../dev/stdin"]
        {
            assert!(stdin_arg(a), "{a}");
        }
        for a in ["script.sh", "/opt/stdin.sh", "/dev/null", "/dev/fd/1", "stdin", "--", "0"] {
            assert!(!stdin_arg(a), "{a}");
        }
    }

    #[test]
    fn a_reference_as_a_command_flags_value_is_refused() {
        let cfg = |program: &str, args: &[&str]| CommandConfig {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            script: None,
            shell: Shell::Sh,
            cwd: "scratch".into(),
            input: Value::Null,
            env: BTreeMap::new(),
            parse: ParseAs::Json,
        };
        let r = "{{trigger.title}}";
        let joined = format!("-e{r}");
        let long = format!("--to-command={r}");
        let git_dir = format!("--git-dir={r}");
        let pager = format!("-O{r}");
        let smtp = format!("--smtp-server={r}");
        let askpass = format!("--use-askpass={r}");
        for (program, args) in [
            ("git", vec!["-c", r, "status"]),
            ("/usr/bin/rsync", vec!["-avze", r, "a", "b"]),
            ("rsync", vec![joined.as_str(), "a", "b"]),
            ("tar", vec![long.as_str(), "-xf", "a.tar"]),
            ("env", vec!["sed", r, "file"]),
            ("git", vec!["-C", r, "status"]),
            ("git", vec![git_dir.as_str(), "status"]),
            ("git", vec!["--work-tree", r, "status"]),
            ("git", vec!["grep", pager.as_str(), "x"]),
            ("git", vec!["grep", "--open-files-in-pager", r, "x"]),
            ("git", vec!["send-email", "--to-cmd", r, "a.patch"]),
            ("git", vec!["send-email", smtp.as_str(), "a.patch"]),
            ("wget", vec![askpass.as_str(), "https://example.com"]),
            ("go", vec!["test", "-exec", r, "./..."]),
            ("env", vec!["go", "build", "-toolexec", r]),
        ] {
            assert!(command_value_ref(&cfg(program, &args)).is_some(), "{program} {args:?}");
        }
        for (program, args) in [
            ("git", vec!["commit", "-m", r]),
            ("rsync", vec!["-avz", "a", r]),
            ("sed", vec!["-n", "-e", "p", r]),
            ("echo", vec!["-c", r]),
            ("git", vec!["-c", "{{params.config}}", "status"]),
            ("git", vec!["log", "-O", r]),
            ("git", vec!["grep", "-e", r]),
            ("wget", vec!["-O", "out", r]),
            ("go", vec!["test", "-run", r]),
        ] {
            assert!(command_value_ref(&cfg(program, &args)).is_none(), "{program} {args:?}");
        }
    }

    #[test]
    fn a_reference_a_package_runner_could_run_is_refused() {
        let cfg = |program: &str, args: &[&str]| CommandConfig {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            script: None,
            shell: Shell::Sh,
            cwd: "scratch".into(),
            input: Value::Null,
            env: BTreeMap::new(),
            parse: ParseAs::Json,
        };
        let r = "{{trigger.title}}";
        for (program, args) in [
            ("pnpm", vec!["dlx", r]),
            ("pnpm", vec!["--filter", "web", "exec", r]),
            ("yarn", vec!["dlx", "-p", "x", r]),
            ("yarn", vec![r]),
            ("npm", vec!["exec", "--package", "x", "--", r]),
            ("npx", vec![r]),
            ("npx", vec!["-p", "x", r]),
            ("bunx", vec![r]),
            ("uvx", vec!["--from", "x", r]),
            ("uv", vec!["run", "--with", "x", r]),
            ("uv", vec!["tool", "run", r]),
            ("pipx", vec!["run", "--spec", "x", r]),
            ("go", vec!["run", r]),
            ("go", vec!["-C", "dir", "run", "-tags", "x", r]),
            ("env", vec!["pnpm", "dlx", r]),
            ("timeout", vec!["10", "npx", r]),
            // A flag with a value that isn't listed: the value isn't the program or subcommand.
            ("npm", vec!["exec", "--registry", "https://r", r]),
            ("npm", vec!["--registry", "x", "exec", r]),
            ("npx", vec!["--cache", "/tmp", r]),
            ("go", vec!["run", "-buildmode", "default", r]),
            ("go", vec!["run", "--buildmode", "default", r]),
            ("uv", vec!["run", "--extra-index-url", "u", r]),
            ("pnpm", vec!["--reporter", "silent", "dlx", r]),
            ("pnpm", vec!["--reporter", "dlx", "exec", r]),
            ("yarn", vec!["--mode", "x", r]),
        ] {
            assert!(wrapper_arg_ref(&cfg(program, &args)).is_some(), "{program} {args:?}");
        }
        for (program, args) in [
            ("pnpm", vec!["dlx", "prettier", r]),
            ("pnpm", vec!["test", r]),
            ("npx", vec!["eslint", r]),
            ("uv", vec!["run", "pytest", r]),
            ("uv", vec!["tool", "install", r]),
            ("go", vec!["run", ".", r]),
            ("go", vec!["test", "./...", "-run", r]),
            ("env", vec!["pnpm", "dlx", "prettier", r]),
            // Flags that take no value, or have it joined on.
            ("npx", vec!["--yes", "eslint", r]),
            ("npm", vec!["exec", "--no-update-notifier", "eslint", r]),
            ("npm", vec!["exec", "--registry=https://r", "eslint", r]),
            ("npx", vec!["--", "eslint", r]),
            ("pnpm", vec!["-r", "exec", "eslint", r]),
            ("go", vec!["run", "-race", ".", r]),
            ("go", vec!["run", "-buildmode=default", ".", r]),
            ("uv", vec!["run", "--frozen", "pytest", r]),
        ] {
            assert!(wrapper_arg_ref(&cfg(program, &args)).is_none(), "{program} {args:?}");
        }
    }

    #[test]
    fn a_reference_in_git_config_submodule_foreach_or_bisect_run_is_refused() {
        let cfg = |program: &str, args: &[&str]| CommandConfig {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            script: None,
            shell: Shell::Sh,
            cwd: "scratch".into(),
            input: Value::Null,
            env: BTreeMap::new(),
            parse: ParseAs::Json,
        };
        let r = "{{trigger.title}}";
        for (program, args) in [
            ("git", vec!["config", "core.sshCommand", r]),
            ("git", vec!["config", "--global", "alias.x", r]),
            ("git", vec!["-c", "x.y=z", "config", "--local", "core.fsmonitor", r]),
            ("git", vec!["-C", "/tmp/repo", "config", r, "x"]),
            ("/usr/bin/git", vec!["config", "--local", "core.hooksPath", r]),
            ("env", vec!["git", "config", "core.sshCommand", r]),
            ("timeout", vec!["10", "git", "config", "user.name", r]),
            ("git", vec!["submodule", "foreach", r]),
            ("git", vec!["submodule", "--quiet", "foreach", "--recursive", r]),
            ("env", vec!["git", "submodule", "foreach", r]),
            ("git", vec!["bisect", "run", r]),
            ("env", vec!["git", "bisect", "run", "sh", r]),
            ("git", vec![r, "core.sshCommand", "x"]),
            ("git", vec!["submodule", r, "x"]),
        ] {
            assert!(git_command_arg_ref(&cfg(program, &args)).is_some(), "{program} {args:?}");
        }
        for (program, args) in [
            ("git", vec!["commit", "-m", r]),
            ("git", vec!["-C", r, "status"]),
            ("git", vec!["submodule", "update", r]),
            ("git", vec!["bisect", "good", r]),
            ("git", vec!["log", "--grep", "config", r]),
            ("git", vec!["config", "user.name", "{{params.name}}"]),
            ("echo", vec!["config", r]),
        ] {
            assert!(git_command_arg_ref(&cfg(program, &args)).is_none(), "{program} {args:?}");
        }
        let c = cfg("env", &["git", "config", "core.sshCommand", r]);
        let err = refs_ok(&c).unwrap_err();
        assert!(err.contains("git config writes settings"), "{err}");
    }

    #[test]
    fn an_option_from_a_reference_is_refused() {
        let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let written = s(&["fetch", "origin", "{{trigger.comment.body}}"]);
        let got = option_from_ref(&written, &s(&["fetch", "origin", "--upload-pack=touch x"]));
        assert_eq!(got, Some(("trigger.comment.body".into(), "--upload-pack=touch x".into())));
        assert_eq!(option_from_ref(&written, &s(&["fetch", "origin", "main"])), None);
        // After `--`, written as a flag, or a template's parameter: the user chose it.
        let after = s(&["fetch", "--", "{{trigger.title}}"]);
        assert_eq!(option_from_ref(&after, &s(&["fetch", "--", "-rf"])), None);
        let flag = s(&["--branch={{trigger.title}}"]);
        assert_eq!(option_from_ref(&flag, &s(&["--branch=-x"])), None);
        assert_eq!(option_from_ref(&s(&["{{params.flag}}"]), &s(&["-v"])), None);
        assert_eq!(option_from_ref(&s(&["{{trigger.title}}"]), &s(&["-o"])).map(|r| r.1), Some("-o".into()));
    }
}
