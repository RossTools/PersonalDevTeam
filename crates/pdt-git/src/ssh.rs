//! The ssh command git runs for clone, fetch and push (PDT-919): the user's own, as their terminal's git would pick
//! it, in batch mode so it never prompts.

use std::path::Path;
use std::process::{Command, Stdio};

/// PDT's own ssh command, when the user has none: never prompts, and takes a new host's key on first use.
const DEFAULT_SSH: &str = "ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new";

/// The `GIT_SSH_COMMAND` for a git command against a remote, run in `repo` (None for a clone: only the global and
/// system config count). The user's own choice, in git's order: `GIT_SSH_COMMAND`, then `core.sshCommand`, then
/// `GIT_SSH`, else ssh. None leaves the environment as it is: `GIT_SSH` names a program that isn't ssh (plink),
/// which git runs itself.
pub(crate) fn ssh_command(repo: Option<&Path>) -> Option<String> {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    choose(env("GIT_SSH_COMMAND"), || core_ssh_command(repo), env("GIT_SSH"))
}

/// [`ssh_command`]'s choice, from the user's `GIT_SSH_COMMAND`, their `core.sshCommand` (only looked up without
/// the first) and their `GIT_SSH`.
fn choose(
    env_command: Option<String>,
    config: impl FnOnce() -> Option<String>,
    git_ssh: Option<String>,
) -> Option<String> {
    if let Some(own) = env_command.or_else(config) {
        return Some(batch_mode(&own));
    }
    match git_ssh {
        // `GIT_SSH` is a program, not a shell command: quoted, so a path with spaces stays one word.
        Some(program) if is_ssh(&program) => Some(format!("{} -o BatchMode=yes", shell_quote(&program))),
        Some(_) => None,
        None => Some(DEFAULT_SSH.to_string()),
    }
}

/// `git config --get core.sshCommand`, in `repo` or (None) outside any repository.
fn core_ssh_command(repo: Option<&Path>) -> Option<String> {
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
    let out = cmd.args(["config", "--get", "core.sshCommand"]).output().ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !value.is_empty()).then_some(value)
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
        assert_eq!(choose(s("ssh -p 22"), config, s("plink")), s("ssh -p 22 -o BatchMode=yes"), "the variable first");
        assert_eq!(choose(None, config, s("plink")), s("ssh -i ~/.ssh/work_key -o BatchMode=yes"), "then the config");
        assert_eq!(choose(None, no_config, s("/opt/bin/ssh")), s("'/opt/bin/ssh' -o BatchMode=yes"), "then GIT_SSH");
        assert_eq!(choose(None, no_config, s(r"C:\PuTTY\plink.exe")), None, "plink: git runs GIT_SSH itself");
        assert_eq!(choose(None, no_config, None), s(DEFAULT_SSH));
        assert_eq!(choose(s("ssh"), || panic!("not looked up"), None), s("ssh -o BatchMode=yes"));
    }

    #[test]
    fn reads_core_ssh_command_from_the_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let ok = Command::new("git").args(["init", "-q"]).arg(tmp.path()).status().unwrap().success();
        assert!(ok);
        assert_eq!(core_ssh_command(Some(tmp.path())), None);
        let ok = Command::new("git")
            .arg("-C")
            .arg(tmp.path())
            .args(["config", "core.sshCommand", "ssh -i ~/.ssh/work_key"])
            .status()
            .unwrap()
            .success();
        assert!(ok);
        assert_eq!(core_ssh_command(Some(tmp.path())).as_deref(), Some("ssh -i ~/.ssh/work_key"));
    }

    #[test]
    fn quotes_a_program_for_the_shell() {
        assert_eq!(shell_quote("/a b/ssh"), "'/a b/ssh'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}
