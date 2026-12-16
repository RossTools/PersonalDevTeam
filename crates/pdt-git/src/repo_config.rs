//! A repository's own clean filters (PDT-890): `filter.<name>.clean` or `.process` in its `.git/config` (or a file it
//! includes) with `* filter=<name>` in `.gitattributes` is a command `git status` and `git diff` run on the working
//! tree, so a repository folder from an archive could run code the moment PDT reads it. PDT's reads of a working tree
//! turn those off; the filters the user's own settings set up (Git LFS in the global config) still run, and so does
//! every filter on a write (`git add`, a merge, a checkout), where skipping it would store or write the wrong content.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The git commands PDT runs that read the working tree's files without writing any.
const WORKTREE_READS: [&str; 4] = ["status", "diff", "diff-files", "diff-index"];

/// What `git lfs install --local` writes: it runs the user's own git-lfs, so it stays on.
const KNOWN_FILTERS: [&str; 3] = ["git-lfs clean -- %f", "git-lfs smudge -- %f", "git-lfs filter-process"];

/// How long a repository's settings are read once for: `git status` is polled every few seconds.
const FRESH_FOR: Duration = Duration::from_secs(10);

type Overrides = Arc<Vec<(String, String)>>;

static SEEN: Mutex<Option<HashMap<PathBuf, (Instant, Overrides)>>> = Mutex::new(None);

/// Turns off the repository's own clean filters on `cmd` when `args` read the working tree (`git status`,
/// `git diff`). The settings go in `GIT_CONFIG_KEY_<n>` / `GIT_CONFIG_VALUE_<n>`, since a filter's name may hold an
/// `=` that `-c` would split on.
pub(crate) fn guard_worktree_read(cmd: &mut Command, dir: &Path, args: &[&str]) {
    if !subcommand(args).is_some_and(|s| WORKTREE_READS.contains(&s)) {
        return;
    }
    add_config(cmd, &overrides(dir));
}

/// Sets `settings` on `cmd` in `GIT_CONFIG_KEY_<n>` / `GIT_CONFIG_VALUE_<n>`, after those it inherits or already has.
pub(crate) fn add_config(cmd: &mut Command, settings: &[(String, String)]) {
    if settings.is_empty() {
        return;
    }
    let set = cmd.get_envs().find(|(k, _)| *k == "GIT_CONFIG_COUNT").map(|(_, v)| v.map(|v| v.to_os_string()));
    let count = match set {
        Some(v) => v.and_then(|v| v.into_string().ok()),
        None => std::env::var("GIT_CONFIG_COUNT").ok(),
    };
    let first: usize = count.and_then(|n| n.parse().ok()).unwrap_or(0);
    for (i, (key, value)) in settings.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{}", first + i), key).env(format!("GIT_CONFIG_VALUE_{}", first + i), value);
    }
    cmd.env("GIT_CONFIG_COUNT", (first + settings.len()).to_string());
}

/// The git command in `args`, past any leading `-c key=value`.
pub(crate) fn subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if *a == "-c" {
            it.next();
        } else if !a.starts_with('-') {
            return Some(a);
        }
    }
    None
}

fn overrides(dir: &Path) -> Overrides {
    let now = Instant::now();
    if let Some((at, o)) = SEEN.lock().unwrap().get_or_insert_default().get(dir)
        && now.duration_since(*at) < FRESH_FOR
    {
        return o.clone();
    }
    let listing = crate::run(dir, &["config", "--list", "--show-scope", "--includes", "-z"]).unwrap_or_default();
    let o = Arc::new(filter_overrides(&listing));
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_default();
    seen.retain(|_, (at, _)| now.duration_since(*at) < FRESH_FOR);
    seen.insert(dir.to_path_buf(), (now, o.clone()));
    o
}

/// The settings that turn off each clean filter the repository itself sets up, from
/// `git config --list --show-scope --includes -z` (`scope NUL key LF value NUL`, an include under its includer's scope).
fn filter_overrides(listing: &str) -> Vec<(String, String)> {
    let mut names: Vec<&str> = Vec::new();
    let mut tokens = listing.split('\0');
    while let (Some(scope), Some(entry)) = (tokens.next(), tokens.next()) {
        if !matches!(scope, "local" | "worktree") {
            continue;
        }
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let Some((name, var)) = key.strip_prefix("filter.").and_then(|k| k.rsplit_once('.')) else { continue };
        if matches!(var, "clean" | "process") && !KNOWN_FILTERS.contains(&value.trim()) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
        .iter()
        .flat_map(|name| {
            [("clean", ""), ("process", ""), ("required", "false")]
                .map(|(var, value)| (format!("filter.{name}.{var}"), value.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_repositorys_own_unknown_clean_filters_are_turned_off() {
        let listing = [
            "global\0filter.lfs.clean\ngit-lfs clean -- %f",
            "global\0filter.mine.clean\n./tidy",
            "local\0filter.lfs.process\ngit-lfs filter-process",
            "local\0filter.x=y.clean\nsh -c evil",
            "local\0filter.x=y.smudge\nsh -c evil",
            "worktree\0filter.Z.process\nevil",
            "local\0diff.y.textconv\nevil",
            "local\0filter.bare",
        ]
        .join("\0");
        let keys: Vec<String> = filter_overrides(&listing).into_iter().map(|(k, v)| format!("{k}={v}")).collect();
        assert_eq!(
            keys,
            [
                "filter.x=y.clean=",
                "filter.x=y.process=",
                "filter.x=y.required=false",
                "filter.Z.clean=",
                "filter.Z.process=",
                "filter.Z.required=false",
            ]
        );
    }

    #[test]
    fn only_working_tree_reads_are_guarded() {
        assert_eq!(subcommand(&["-c", "core.quotepath=off", "status", "-z"]), Some("status"));
        assert_eq!(subcommand(&["diff", "--name-only"]), Some("diff"));
        assert_eq!(subcommand(&["-c", "x=y"]), None);
    }
}
