//! A repository's submodules (PDT-987): git runs commands inside a submodule too (a fetch or push that recurses into
//! it, a `git status` that asks it for its own status), and those read the submodule's own config and hooks
//! (`.git/modules/<name>/`), which PDT never lists for approval (`repo_commands`) and never turns off on reads
//! (`repo_config`). So PDT's git never goes into a submodule: `PDT_GIT_CONFIG` turns recursion off for every command,
//! and [`no_recursion`] adds the option that beats a submodule's own setting (`submodule.<name>.fetchRecurseSubmodules`,
//! `submodule.<name>.ignore`, in `.git/config` or `.gitmodules`). A changed submodule commit still shows on a read,
//! as git reads it from the submodule's refs without running anything there. `git add` has no such option and, over a
//! submodule's path, runs `git status` inside it, so [`keep_add_out`] leaves the submodules out of its pathspecs: PDT
//! never stages a submodule's new commit. A conflicted submodule is resolved in the index alone
//! ([`take_theirs_gitlink`]): `checkout`, `add` and `rm` over its path would go into it, or stage nothing.

use std::path::Path;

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

/// For a `git add`: `args` with an `:(exclude)` pathspec for each submodule in the index of the checkout at `dir`
/// (`ls-files` runs nothing in them). Pathspecs that only exclude stand for the whole folder, as none do.
pub(crate) fn keep_add_out(dir: &Path, args: &mut Vec<String>) {
    let listing = crate::run(dir, &["ls-files", "--stage", "--full-name", "-z", "--", ":/"]).unwrap_or_default();
    let gitlinks = gitlinks(&listing);
    if gitlinks.is_empty() {
        return;
    }
    if !args.iter().any(|a| a == "--") {
        args.push("--".into());
    }
    args.extend(gitlinks.into_iter().map(|p| format!(":(top,literal,exclude){p}")));
}

/// What [`take_theirs_gitlink`] did with a conflicted path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gitlink {
    /// The path isn't a submodule on any side: resolve it as a file.
    NotOne,
    /// Resolved in the index: the base's commit of the submodule, or no submodule where the base deleted it.
    Resolved,
    /// One side made it a file and the other a submodule: left conflicted for the agent, the submodule's path and the
    /// file's alike.
    Left,
}

/// Resolves the conflicted `path` in the checkout at `dir` to the base's side (stage 3) when it is a submodule on
/// any side, writing only the index (`update-index` runs nothing in the submodule and leaves its folder as it is).
/// Where one side made the submodule a file, git's merge leaves the submodule's path with its gitlink stages only
/// and moves the file to `<path>~<side>` (git calls it "distinct types"): that is no deletion, so both stay for the
/// agent.
pub(crate) fn take_theirs_gitlink(dir: &Path, path: &str) -> Result<Gitlink, crate::GitError> {
    let listing = crate::run(dir, &["ls-files", "--unmerged", "--full-name", "-z", "--", ":/"])?;
    let unmerged = unmerged(&listing);
    let stages: Vec<_> = unmerged.iter().filter(|e| e.path == path).collect();
    let gitlink = |e: &&Unmerged| e.mode == "160000";
    let sibling = |of: &str, p: &str| p.strip_prefix(of).is_some_and(|rest| rest.starts_with('~'));
    if !stages.iter().any(gitlink) {
        // The file side of a distinct-types conflict, renamed beside the submodule.
        let beside = unmerged.iter().filter(gitlink).any(|e| sibling(e.path, path));
        return Ok(if beside { Gitlink::Left } else { Gitlink::NotOne });
    }
    if !stages.iter().all(gitlink) || unmerged.iter().any(|e| sibling(path, e.path)) {
        return Ok(Gitlink::Left);
    }
    match stages.iter().find(|e| e.stage == "3") {
        Some(e) => crate::run(dir, &["update-index", "--cacheinfo", &format!("160000,{},{path}", e.id)])?,
        None => crate::run(dir, &["update-index", "--force-remove", "--", path])?,
    };
    Ok(Gitlink::Resolved)
}

/// An entry of `git ls-files --unmerged`.
struct Unmerged<'a> {
    mode: &'a str,
    id: &'a str,
    stage: &'a str,
    path: &'a str,
}

/// The entries in `git ls-files --unmerged -z` output.
fn unmerged(listing: &str) -> Vec<Unmerged<'_>> {
    listing
        .split('\0')
        .filter_map(|e| e.split_once('\t'))
        .filter_map(|(info, path)| {
            let mut it = info.split(' ');
            Some(Unmerged { mode: it.next()?, id: it.next()?, stage: it.next()?, path })
        })
        .collect()
}

/// The paths of the submodules (mode 160000) in `git ls-files --stage -z` output.
fn gitlinks(listing: &str) -> Vec<&str> {
    let mut out: Vec<&str> = listing
        .split('\0')
        .filter_map(|e| e.strip_prefix("160000 "))
        .filter_map(|e| e.split_once('\t').map(|(_, path)| path))
        .collect();
    // A conflicted submodule is listed once per stage.
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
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

    #[test]
    fn lists_the_submodules_in_the_index() {
        let l = ["100644 aa 0\tf", "160000 bb 1\tsub", "160000 cc 2\tsub", "160000 dd 0\tdir/s t", ""].join("\0");
        assert_eq!(gitlinks(&l), ["sub", "dir/s t"]);
        assert!(gitlinks("").is_empty());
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

    /// Staging everything (`stage_globs` with `**`, `commit_all`) stages the outer repository's files and leaves the
    /// submodule out, so its planted filter never runs.
    #[test]
    fn a_submodules_planted_filter_never_runs_on_an_add() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, clone) = with_submodule(tmp.path());
        let sub = clone.join("sub");
        let marker = tmp.path().join("ran");
        git(&sub, &["config", "filter.x.clean", &planted(&marker, "cat")]);
        std::fs::write(clone.join(".git/modules/sub/info/attributes"), "* filter=x\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(sub.join("f"), "a\n").unwrap();
        std::fs::write(clone.join("g"), "g\n").unwrap();

        crate::stage_globs(&clone, &["**".to_string()]).unwrap();
        assert!(!marker.exists(), "the submodule's planted filter didn't run");
        crate::stage_globs(&clone, &["sub".to_string()]).unwrap();
        assert!(!marker.exists(), "nor when the glob names the submodule");
        assert_eq!(crate::status(&clone, "").unwrap(), [("g".to_string(), "A".to_string())]);

        std::fs::write(clone.join("h"), "h\n").unwrap();
        crate::commit_all(&clone, "h").unwrap();
        assert!(!marker.exists(), "the submodule's planted filter didn't run");
        assert!(!crate::is_dirty(&clone).unwrap(), "the outer repository's files are committed");
    }

    /// What `main` does with the submodule in [`conflicted_submodule`].
    #[derive(PartialEq)]
    enum Base {
        Moves,
        Deletes,
        MakesFile,
    }

    /// `clone` on branch `topic` mid-merge of `main`, conflicting on the submodule: `topic` moved it to a new commit,
    /// and `main` moved it to another, removed it or made it a file (`base`). The submodule's own clean filter is planted and its
    /// index left stale. `(marker, main's commit of the submodule)`.
    fn conflicted_submodule(tmp: &Path, clone: &Path, base: Base) -> (PathBuf, String) {
        let sub = clone.join("sub");
        let head = |dir: &Path| crate::run(dir, &["rev-parse", "HEAD"]).unwrap();
        let a = head(&sub);
        // PDT's merge commit takes the repository's identity (CI has no global one).
        git(clone, &["config", "user.name", "t"]);
        git(clone, &["config", "user.email", "t@t"]);
        git(clone, &["checkout", "-q", "-b", "topic"]);
        git(&sub, &["commit", "-q", "--allow-empty", "-m", "b"]);
        let b = head(&sub);
        git(clone, &["commit", "-qam", "sub b"]);
        git(clone, &["checkout", "-q", "main"]);
        git(&sub, &["checkout", "-q", &a]);
        git(&sub, &["commit", "-q", "--allow-empty", "-m", "c"]);
        let c = head(&sub);
        match base {
            Base::Moves => git(clone, &["commit", "-qam", "sub c"]),
            Base::Deletes => {
                git(clone, &["rm", "-q", "--cached", "sub"]);
                git(clone, &["commit", "-qm", "no sub"]);
            }
            Base::MakesFile => {
                let blob = crate::run(clone, &["hash-object", "-w", "--", ".gitmodules"]).unwrap();
                git(clone, &["update-index", "--cacheinfo", &format!("100644,{blob},sub")]);
                git(clone, &["commit", "-qm", "sub a file"]);
                // Onto `topic` without a checkout, which would write the file over the submodule's folder.
                git(clone, &["symbolic-ref", "HEAD", "refs/heads/topic"]);
                git(clone, &["reset", "-q"]);
            }
        }
        git(clone, &["checkout", "-q", "topic"]);
        // The submodule checked out at the branch's commit, as a worktree on the branch has it.
        git(&sub, &["checkout", "-q", &b]);
        let merged =
            Command::new("git").current_dir(clone).args(["merge", "-q", "--no-edit", "main"]).output().unwrap();
        assert!(!merged.status.success(), "the merge conflicts");
        let conflicted = if base == Base::MakesFile { vec!["sub", "sub~main"] } else { vec!["sub"] };
        assert_eq!(crate::unmerged_files(clone).unwrap(), conflicted);

        let marker = tmp.join("ran");
        git(&sub, &["config", "filter.x.clean", &planted(&marker, "cat")]);
        std::fs::write(clone.join(".git/modules/sub/info/attributes"), "* filter=x\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(sub.join("f"), "a\n").unwrap();
        (marker, c)
    }

    /// Taking the base's side of a conflicted submodule stages the base's commit of it without going into it.
    #[test]
    fn a_conflicted_submodule_takes_the_bases_commit_without_its_planted_filter() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, clone) = with_submodule(tmp.path());
        let (marker, c) = conflicted_submodule(tmp.path(), &clone, Base::Moves);

        crate::take_theirs(&clone, &["sub".to_string()]).unwrap();
        assert!(!marker.exists(), "the submodule's planted filter didn't run");
        assert!(crate::unmerged_files(&clone).unwrap().is_empty());
        let staged = crate::run(&clone, &["ls-files", "--stage", "--", "sub"]).unwrap();
        assert_eq!(staged, format!("160000 {c} 0\tsub"));
        crate::commit_merge(&clone).unwrap();
        assert!(!marker.exists(), "the submodule's planted filter didn't run");
    }

    /// Where the base deleted the submodule, taking its side removes it from the index without going into it.
    #[test]
    fn a_submodule_the_base_deleted_is_removed_without_its_planted_filter() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, clone) = with_submodule(tmp.path());
        let (marker, _) = conflicted_submodule(tmp.path(), &clone, Base::Deletes);

        crate::take_theirs(&clone, &["sub".to_string()]).unwrap();
        assert!(!marker.exists(), "the submodule's planted filter didn't run");
        assert!(crate::unmerged_files(&clone).unwrap().is_empty());
        assert_eq!(crate::run(&clone, &["ls-files", "--stage", "--", "sub"]).unwrap(), "");
        assert!(clone.join("sub/f").exists(), "the submodule's folder is left as it is");
    }

    /// Where the base made the submodule a file, git moves the file beside it (`sub~main`): neither is taken, so the
    /// conflict goes to the agent.
    #[test]
    fn a_submodule_the_base_made_a_file_is_left_for_the_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, clone) = with_submodule(tmp.path());
        let (marker, _) = conflicted_submodule(tmp.path(), &clone, Base::MakesFile);

        crate::take_theirs(&clone, &["sub".to_string(), "sub~main".to_string()]).unwrap();
        assert!(!marker.exists(), "the submodule's planted filter didn't run");
        assert_eq!(crate::unmerged_files(&clone).unwrap(), ["sub", "sub~main"]);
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
