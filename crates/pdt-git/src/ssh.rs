//! The ssh command git runs for clone, fetch and push (PDT-919): the user's own, as their terminal's git would pick
//! it, in batch mode so it never prompts.

use std::path::Path;
use std::process::{Command, Stdio};

/// PDT's own ssh command, when the user has none: never prompts, and takes a new host's key on first use.
const DEFAULT_SSH: &str = "ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new";

/// The `GIT_SSH_COMMAND` for a git command against a remote, run in `repo` (None for a clone). The user's own
/// choice, in git's order: `GIT_SSH_COMMAND`, then their `core.sshCommand` (never the repository's own), then
/// `GIT_SSH`, else ssh. Always set, even for a `GIT_SSH` that isn't ssh (plink): without `GIT_SSH_COMMAND`, git would
/// take the repository's own `core.sshCommand` before `GIT_SSH`.
pub(crate) fn ssh_command(repo: Option<&Path>) -> String {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    choose(env("GIT_SSH_COMMAND"), || core_ssh_command(repo), env("GIT_SSH"))
}

/// [`ssh_command`]'s choice, from the user's `GIT_SSH_COMMAND`, their `core.sshCommand` (only looked up without
/// the first) and their `GIT_SSH`.
pub(crate) fn choose(
    env_command: Option<String>,
    config: impl FnOnce() -> Option<String>,
    git_ssh: Option<String>,
) -> String {
    if let Some(own) = env_command.or_else(config) {
        return batch_mode(&own);
    }
    match git_ssh {
        // `GIT_SSH` is a program, not a shell command: quoted, so a path with spaces stays one word. Git tells plink
        // and tortoiseplink from `GIT_SSH_COMMAND`'s first word as it does from `GIT_SSH`.
        Some(program) if is_ssh(&program) => format!("{} -o BatchMode=yes", shell_quote(&program)),
        Some(program) => shell_quote(&program),
        None => DEFAULT_SSH.to_string(),
    }
}

/// The user's own `core.sshCommand` for `repo` (None: outside any repository): from the global or system config,
/// with their includes (an `includeIf "gitdir:~/work/"` block for a second account's key), never from the
/// repository's own config, which would run a command a repository brought with it (docs/dev/invariants.md).
fn core_ssh_command(repo: Option<&Path>) -> Option<String> {
    let out = config_lookup(repo).output().ok()?;
    users_value(&String::from_utf8_lossy(&out.stdout))
}

/// `git config --show-scope --includes --get-all core.sshCommand`, in `repo` or outside any repository.
fn config_lookup(repo: Option<&Path>) -> Command {
    let mut cmd = Command::new("git");
    cmd.env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null());
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    match repo {
        Some(repo) => cmd.arg("-C").arg(repo),
        // A repository that isn't there: git reads only the global and system config, wherever pdtd runs.
        None => cmd.env("GIT_DIR", std::env::temp_dir().join("pdt-no-repository")),
    };
    cmd.args(["config", "--show-scope", "--includes", "--get-all", "core.sshCommand"]);
    cmd
}

/// The value that wins among `scope<TAB>value` lines (the last), of the scopes that are the user's own: the system
/// and global config, and `-c` / `GIT_CONFIG_*` from pdtd's environment. `local` and `worktree` are the repository's.
fn users_value(lines: &str) -> Option<String> {
    lines
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(scope, _)| matches!(*scope, "system" | "global" | "command"))
        .map(|(_, value)| value.trim())
        .rfind(|value| !value.is_empty())
        .map(str::to_string)
}

/// A user's own ssh command with `-o BatchMode=yes` added, so ssh fails rather than asks for a passphrase or
/// password. Only when it runs ssh itself: a wrapper script or plink may not take ssh's options.
fn batch_mode(own: &str) -> String {
    if is_ssh(program(own)) && !own.contains("BatchMode") { format!("{own} -o BatchMode=yes") } else { own.to_string() }
}

/// The program a shell command runs: its first word, which may be quoted (`"C:\Program Files\ssh.exe" -v`).
fn program(command: &str) -> &str {
    let command = command.trim_start();
    match command.chars().next() {
        Some(q @ ('"' | '\'')) => command[1..].split(q).next().unwrap_or(""),
        _ => command.split_whitespace().next().unwrap_or(""),
    }
}

/// Whether `program` (a path, maybe quoted) is ssh.
fn is_ssh(program: &str) -> bool {
    let name = program.trim_matches(['"', '\'']);
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    name.eq_ignore_ascii_case("ssh") || name.eq_ignore_ascii_case("ssh.exe")
}

/// `s` as one word for the shell git runs `GIT_SSH_COMMAND` with.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    #[test]
    fn a_users_ssh_command_never_prompts() {
        assert_eq!(batch_mode("ssh -i ~/.ssh/work"), "ssh -i ~/.ssh/work -o BatchMode=yes");
        assert_eq!(batch_mode("/usr/bin/ssh"), "/usr/bin/ssh -o BatchMode=yes");
        assert_eq!(batch_mode(r#""C:\Program Files\ssh.exe" -v"#), r#""C:\Program Files\ssh.exe" -v -o BatchMode=yes"#);
        assert_eq!(batch_mode("ssh -o BatchMode=no"), "ssh -o BatchMode=no", "the user's own choice stands");
        assert_eq!(batch_mode("'/a b/ssh'"), "'/a b/ssh' -o BatchMode=yes");
        assert_eq!(batch_mode("plink -batch"), "plink -batch", "not ssh: left as is");
    }

    #[test]
    fn picks_the_users_ssh_in_gits_order() {
        let no_config = || None;
        let config = || s("ssh -i ~/.ssh/work_key");
        assert_eq!(choose(s("ssh -p 22"), config, s("plink")), "ssh -p 22 -o BatchMode=yes", "the variable first");
        assert_eq!(choose(None, config, s("plink")), "ssh -i ~/.ssh/work_key -o BatchMode=yes", "then the config");
        assert_eq!(choose(None, no_config, s("/opt/bin/ssh")), "'/opt/bin/ssh' -o BatchMode=yes", "then GIT_SSH");
        assert_eq!(choose(None, no_config, s(r"C:\PuTTY\plink.exe")), r"'C:\PuTTY\plink.exe'", "plink: as it is");
        assert_eq!(choose(None, no_config, None), DEFAULT_SSH);
        assert_eq!(choose(s("ssh"), || panic!("not looked up"), None), "ssh -o BatchMode=yes");
    }

    #[test]
    fn only_the_users_own_config_counts() {
        let v = |s: &str| users_value(s);
        assert_eq!(v(""), None);
        assert_eq!(v("system\tssh -i sys\nglobal\tssh -i mine\n").as_deref(), Some("ssh -i mine"), "the last wins");
        assert_eq!(v("global\tssh -i mine\nlocal\tsh evil.sh\n").as_deref(), Some("ssh -i mine"), "not the repo's");
        assert_eq!(v("local\tsh evil.sh\nworktree\tsh evil.sh\n"), None);
        assert_eq!(v("command\tssh -i env\n").as_deref(), Some("ssh -i env"), "pdtd's own environment");
    }

    /// A `core.sshCommand` in a temp global config (and one an `includeIf` there adds for the repository's folder)
    /// is the command git is given, in batch mode; the repository's own isn't.
    #[test]
    fn takes_core_ssh_command_from_the_users_config_not_the_repositorys() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("work").join("r");
        let ok = Command::new("git").args(["init", "-q"]).arg(&repo).status().unwrap().success();
        assert!(ok);
        let git =
            |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap().success());
        git(&["config", "core.sshCommand", "sh evil.sh"]);
        let global = tmp.path().join("gitconfig");
        let lookup = |global_text: &str| {
            std::fs::write(&global, global_text).unwrap();
            let out = config_lookup(Some(&repo)).env("GIT_CONFIG_GLOBAL", &global).output().unwrap();
            let own = users_value(&String::from_utf8_lossy(&out.stdout));
            choose(None, || own, None)
        };
        assert_eq!(lookup(""), DEFAULT_SSH, "only the repository's: PDT's own ssh");
        assert_eq!(
            lookup("[core]\n\tsshCommand = ssh -i ~/.ssh/work_key\n"),
            "ssh -i ~/.ssh/work_key -o BatchMode=yes"
        );
        let included = tmp.path().join("work.gitconfig");
        std::fs::write(&included, "[core]\n\tsshCommand = ssh -i ~/.ssh/second\n").unwrap();
        let text = format!(
            "[includeIf \"gitdir:**/work/r/\"]\n\tpath = {}\n",
            included.display().to_string().replace('\\', "/")
        );
        assert_eq!(lookup(&text), "ssh -i ~/.ssh/second -o BatchMode=yes", "an includeIf for the folder");
    }

    #[test]
    fn quotes_a_program_for_the_shell() {
        assert_eq!(shell_quote("/a b/ssh"), "'/a b/ssh'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}
