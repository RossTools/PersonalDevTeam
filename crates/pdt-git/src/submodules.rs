//! A repository's submodules (PDT-987): git runs commands inside a submodule too (a fetch or push that recurses into
//! it, a `git status` that asks it for its own status), and those read the submodule's own config and hooks
//! (`.git/modules/<name>/`), which PDT never lists for approval (`repo_commands`) and never turns off on reads
//! (`repo_config`). So PDT's git never goes into a submodule: `PDT_GIT_CONFIG` turns recursion off for every command,
//! and [`no_recursion`] adds the option that beats a submodule's own setting (`submodule.<name>.fetchRecurseSubmodules`,
//! `submodule.<name>.ignore`, in `.git/config` or `.gitmodules`). A changed submodule commit still shows on a read,
//! as git reads it from the submodule's refs without running anything there.

/// The option that keeps the git command `sub` out of submodules, if it would go into them.
fn option(sub: &str) -> Option<&'static str> {
    match sub {
        "fetch" | "pull" | "push" => Some("--recurse-submodules=no"),
        "status" | "diff" | "diff-files" | "diff-index" => Some("--ignore-submodules=dirty"),
        _ => None,
    }
}

/// `args` with [`option`] right after the git command.
pub(crate) fn no_recursion(args: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let Some(sub) = crate::repo_config::subcommand(args) else { return out };
    if let Some(option) = option(sub) {
        let at = args.iter().position(|a| *a == sub).map_or(0, |i| i + 1);
        out.insert(at, option.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    #[test]
    fn reads_and_remote_commands_stay_out_of_submodules() {
        assert_eq!(
            no_recursion(&["-c", "core.quotepath=off", "status", "-z"]),
            ["-c", "core.quotepath=off", "status", "--ignore-submodules=dirty", "-z"]
        );
        assert_eq!(
            no_recursion(&["fetch", "--quiet", "origin"]),
            ["fetch", "--recurse-submodules=no", "--quiet", "origin"]
        );
        assert_eq!(no_recursion(&["push", "origin"]), ["push", "--recurse-submodules=no", "origin"]);
        assert_eq!(no_recursion(&["diff-index", "HEAD"]), ["diff-index", "--ignore-submodules=dirty", "HEAD"]);
        assert_eq!(no_recursion(&["log", "status"]), ["log", "status"]);
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(["-c", "core.autocrlf=false", "-c", "protocol.file.allow=always"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A shell command that leaves `marker` behind, then runs `then`.
    fn planted(marker: &Path, then: &str) -> String {
        format!("touch '{}'; {then}", marker.to_string_lossy().replace('\\', "/"))
    }

    /// `upstream` (a repository with the submodule `sub`, from `subrepo`), and `clone`, a clone of it with the
    /// submodule checked out: `(subrepo, upstream, clone)`.
    fn with_submodule(tmp: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let subrepo = tmp.join("subrepo");
        git(tmp, &["init", "-q", "-b", "main", subrepo.to_str().unwrap()]);
        std::fs::write(subrepo.join("f"), "a\n").unwrap();
        git(&subrepo, &["add", "f"]);
        git(&subrepo, &["commit", "-qm", "a"]);
        let upstream = tmp.join("upstream");
        git(tmp, &["init", "-q", "-b", "main", upstream.to_str().unwrap()]);
        git(&upstream, &["submodule", "add", "-q", subrepo.to_str().unwrap(), "sub"]);
        git(&upstream, &["commit", "-qm", "sub"]);
        let clone = tmp.join("clone");
        git(tmp, &["clone", "-q", "--recurse-submodules", upstream.to_str().unwrap(), clone.to_str().unwrap()]);
        (subrepo, upstream, clone)
    }

    /// A clean filter in the submodule's own config never runs on PDT's reads; a new submodule commit still shows.
    #[test]
    fn a_submodules_planted_filter_never_runs_on_a_read() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, clone) = with_submodule(tmp.path());
        let sub = clone.join("sub");
        let marker = tmp.path().join("ran");
        git(&sub, &["config", "filter.x.clean", &planted(&marker, "cat")]);
        std::fs::write(clone.join(".git/modules/sub/info/attributes"), "* filter=x\n").unwrap();
        // Same content, new timestamp: the submodule's index is stale, so its own `git status` would run the filter.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(sub.join("f"), "a\n").unwrap();

        assert!(!crate::is_dirty(&clone).unwrap());
        assert!(crate::status(&clone, "").unwrap().is_empty());
        assert!(crate::unpushed(&clone).unwrap().changed.is_empty());
        assert!(!marker.exists(), "the submodule's planted filter didn't run");

        git(&sub, &["config", "--unset", "filter.x.clean"]);
        git(&sub, &["commit", "-q", "--allow-empty", "-m", "b"]);
        assert!(crate::is_dirty(&clone).unwrap(), "a new submodule commit shows");
        assert_eq!(crate::status(&clone, "").unwrap(), [("sub".to_string(), "M".to_string())]);
    }

    /// A fetch that moves the submodule's commit doesn't fetch in the submodule, whatever the repository's settings
    /// say, so the submodule's own upload pack never runs.
    #[test]
    fn a_submodules_planted_upload_pack_never_runs_on_a_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let (subrepo, upstream, clone) = with_submodule(tmp.path());
        git(&subrepo, &["commit", "-q", "--allow-empty", "-m", "b"]);
        git(&upstream.join("sub"), &["pull", "-q", "origin", "main"]);
        git(&upstream, &["commit", "-qam", "move sub"]);
        let marker = tmp.path().join("ran");
        git(&clone.join("sub"), &["config", "remote.origin.uploadpack", &planted(&marker, "git-upload-pack \"$@\"")]);
        git(&clone, &["config", "fetch.recurseSubmodules", "true"]);
        git(&clone, &["config", "submodule.sub.fetchRecurseSubmodules", "true"]);

        crate::fetch(&clone, "origin", "main", crate::REMOTE_TIMEOUT).unwrap();
        assert!(!marker.exists(), "the submodule's planted upload pack didn't run");
    }

    /// A push never pushes the submodule first, so the submodule's own pre-push hook never runs.
    #[cfg(unix)]
    #[test]
    fn a_submodules_planted_hook_never_runs_on_a_push() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, clone) = with_submodule(tmp.path());
        let sub = clone.join("sub");
        git(&sub, &["checkout", "-q", "-B", "main"]);
        git(&sub, &["commit", "-q", "--allow-empty", "-m", "b"]);
        git(&clone, &["commit", "-qam", "move sub"]);
        git(&clone, &["config", "push.recurseSubmodules", "on-demand"]);
        let marker = tmp.path().join("ran");
        let hook = clone.join(".git/modules/sub/hooks/pre-push");
        std::fs::write(&hook, format!("#!/bin/sh\n{}\n", planted(&marker, "exit 0"))).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let pushed = crate::push(&clone, "origin", &["HEAD:refs/heads/topic"], crate::REMOTE_TIMEOUT).unwrap();
        assert_eq!(pushed, crate::PushOutcome::Pushed);
        assert!(!marker.exists(), "the submodule's planted hook didn't run");
    }
}
