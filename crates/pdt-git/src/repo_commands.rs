//! A repository's own settings that name a command git runs when PDT fetches, pushes or merges (PDT-935): a credential
//! helper, `core.askPass`, `core.gitProxy`, a remote's `uploadpack` / `receivepack`, a merge driver, and
//! `protocol.ext.allow` / `protocol.allow` (PDT-943), which let an `ext::` remote URL (or an `insteadOf` rewrite to
//! one) run its command. Set in a
//! repository folder from an archive (or by an agent working in it), they would run the moment PDT fetches or previews
//! a merge in the background. PDT leaves those in the repository's own config (`.git/config`, a file it includes,
//! `config.worktree`) out of its fetches, pushes and merges until the user approves them ([`allow_repo_commands`]); the
//! user's own settings (global, system) still apply.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A setting in the repository's own config that names a command.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoCommand {
    /// As git lists it: `credential.helper`, `merge.npm.driver`, `remote.origin.uploadpack`.
    pub key: String,
    pub value: String,
}

/// The git commands PDT runs that may run one.
const GUARDED: [&str; 4] = ["fetch", "push", "merge", "merge-tree"];

/// What runs instead of a merge driver the user hasn't approved: git's own text merge.
const TEXT_MERGE: &str = "git merge-file --marker-size=%L %A %O %B";

/// How long a repository's settings are read once for.
const FRESH_FOR: Duration = Duration::from_secs(10);

/// A config entry: its scope, key and value.
type Entry = (String, String, String);

/// What a repository's settings were read as: its common git directory (where approvals are kept) and the entries
/// that name commands, from every scope, in the order git reads them.
type Read = Arc<(Option<PathBuf>, Vec<Entry>)>;

static SEEN: Mutex<Option<HashMap<PathBuf, (Instant, Read)>>> = Mutex::new(None);

/// The approved settings of each repository, by its common git directory.
static ALLOWED: Mutex<Option<HashMap<PathBuf, Vec<RepoCommand>>>> = Mutex::new(None);

/// The settings in the repository's own config (at `repo`, or a worktree of it) that name a command PDT's fetches,
/// pushes or merges would run, each once.
pub fn repo_commands(repo: &Path) -> Vec<RepoCommand> {
    let mut out: Vec<RepoCommand> = vec![];
    for (scope, key, value) in &read(repo, true).1 {
        let c = RepoCommand { key: key.clone(), value: value.clone() };
        if is_own(scope) && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// The settings of the repository at `repo` (or a worktree of it) the user approved, in place of those approved
/// before: PDT's fetches, pushes and merges there run these, and leave out the repository's others.
pub fn allow_repo_commands(repo: &Path, allowed: Vec<RepoCommand>) {
    let Some(common) = read(repo, true).0.clone() else { return };
    ALLOWED.lock().unwrap().get_or_insert_default().insert(common, allowed);
}

/// Leaves the repository's own settings the user hasn't approved out of `cmd` when `args` fetch, push or merge, and
/// gives the args to run it with (a fetch's or push's `--upload-pack` / `--receive-pack` goes after the command).
pub(crate) fn guard(cmd: &mut Command, dir: &Path, args: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let Some(sub) = crate::repo_config::subcommand(args).filter(|s| GUARDED.contains(s)) else { return out };
    let read = read(dir, false);
    let allowed = read.0.as_ref().and_then(|c| ALLOWED.lock().unwrap().get_or_insert_default().get(c).cloned());
    let o = overrides(&read.1, &allowed.unwrap_or_default(), sub, remote_of(args));
    crate::repo_config::add_config(cmd, &o.config);
    if o.no_proxy && std::env::var_os("GIT_PROXY_COMMAND").is_none() {
        cmd.env("GIT_PROXY_COMMAND", "");
    }
    if let Some(option) = o.option {
        let at = out.iter().position(|a| a == sub).map_or(0, |i| i + 1);
        out.insert(at, option);
    }
    out
}

/// The remote a fetch or push names: the argument after `--end-of-options`.
fn remote_of<'a>(args: &[&'a str]) -> Option<&'a str> {
    args.iter().skip_while(|a| **a != "--end-of-options").nth(1).copied()
}

fn read(dir: &Path, fresh: bool) -> Read {
    let now = Instant::now();
    if !fresh
        && let Some((at, r)) = SEEN.lock().unwrap().get_or_insert_default().get(dir)
        && now.duration_since(*at) < FRESH_FOR
    {
        return r.clone();
    }
    let common = crate::run(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok().map(PathBuf::from);
    let listing = crate::run(dir, &["config", "--list", "--show-scope", "--includes", "-z"]).unwrap_or_default();
    let r = Arc::new((common, entries(&listing)));
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_default();
    seen.retain(|_, (at, _)| now.duration_since(*at) < FRESH_FOR);
    seen.insert(dir.to_path_buf(), (now, r.clone()));
    r
}

/// Whether a scope is the repository's own config.
fn is_own(scope: &str) -> bool {
    matches!(scope, "local" | "worktree")
}

/// What kind of setting a key is, for those that name a command.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Credential,
    AskPass,
    Proxy,
    UploadPack,
    ReceivePack,
    MergeDriver,
    /// `protocol.ext.allow`, or `protocol.allow` for every protocol: either lets an `ext::` URL run its command.
    ExtProtocol,
}

fn kind(key: &str) -> Option<Kind> {
    let (section, rest) = key.split_once('.')?;
    let var = rest.rsplit('.').next()?;
    let sub = rest.len() > var.len();
    match (section, var, sub) {
        ("credential", "helper", _) => Some(Kind::Credential),
        ("core", "askpass", false) => Some(Kind::AskPass),
        ("core", "gitproxy", false) => Some(Kind::Proxy),
        ("remote", "uploadpack", true) => Some(Kind::UploadPack),
        ("remote", "receivepack", true) => Some(Kind::ReceivePack),
        ("merge", "driver", true) => Some(Kind::MergeDriver),
        ("protocol", "allow", false) => Some(Kind::ExtProtocol),
        ("protocol", "allow", true) if rest == "ext.allow" => Some(Kind::ExtProtocol),
        _ => None,
    }
}

/// The entries of `git config --list --show-scope --includes -z` (`scope NUL key LF value NUL`) that name a command.
/// An empty credential helper (it clears the list), a `none` proxy and a protocol allowed `never` are kept only from the
/// user's own scopes, where they matter to what is run in place of the repository's.
fn entries(listing: &str) -> Vec<Entry> {
    let mut out = vec![];
    let mut tokens = listing.split('\0');
    while let (Some(scope), Some(entry)) = (tokens.next(), tokens.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let Some(k) = kind(key) else { continue };
        let runs = !value.trim().is_empty()
            && !(k == Kind::Proxy && value.trim_start().starts_with("none"))
            && !(k == Kind::ExtProtocol && value.trim().eq_ignore_ascii_case("never"));
        if runs || !is_own(scope) {
            out.push((scope.to_string(), key.to_string(), value.to_string()));
        }
    }
    out
}

/// What a fetch, push or merge runs with to leave the unapproved settings out.
#[derive(Debug, Default, PartialEq)]
struct Overrides {
    config: Vec<(String, String)>,
    /// `GIT_PROXY_COMMAND` set empty: the first `core.gitProxy` that matches wins, so one can't be put back.
    no_proxy: bool,
    /// `--upload-pack=…` or `--receive-pack=…`: a remote's first `uploadpack` wins over a later one.
    option: Option<String>,
}

fn overrides(entries: &[Entry], allowed: &[RepoCommand], sub: &str, remote: Option<&str>) -> Overrides {
    let left_out =
        |(scope, key, value): &Entry| is_own(scope) && !allowed.iter().any(|a| a.key == *key && a.value == *value);
    let mut o = Overrides::default();
    if !entries.iter().any(left_out) {
        return o;
    }
    let of = |k: Kind| entries.iter().filter(move |(_, key, _)| kind(key) == Some(k));
    // Credential helpers add up: clear the list, then add back all but those left out, in git's order.
    if of(Kind::Credential).any(left_out) {
        o.config.push(("credential.helper".into(), String::new()));
        o.config.extend(of(Kind::Credential).filter(|e| !left_out(e)).map(|(_, k, v)| (k.clone(), v.clone())));
    }
    // The last setting wins: put back the last one kept.
    let last_kept = |o: &mut Overrides, key: &str, default: &str| {
        let all: Vec<&Entry> = entries.iter().filter(|(_, k, _)| k == key).collect();
        if all.last().is_some_and(|e| left_out(e)) {
            let kept = all.iter().rev().find(|e| !left_out(e)).map_or(default, |(_, _, v)| v.as_str());
            o.config.push((key.to_string(), kept.to_string()));
        }
    };
    last_kept(&mut o, "core.askpass", "");
    let mut drivers: Vec<&str> = of(Kind::MergeDriver).map(|(_, k, _)| k.as_str()).collect();
    drivers.dedup();
    for key in drivers {
        last_kept(&mut o, key, TEXT_MERGE);
    }
    o.no_proxy = of(Kind::Proxy).any(left_out);
    // `protocol.ext.allow` outranks `protocol.allow`: set it to what the settings kept make of it (git's default for
    // `ext` is `never`).
    if of(Kind::ExtProtocol).any(left_out) {
        let kept = |key: &str| entries.iter().rev().find(|e| e.1 == key && !left_out(e)).map(|(_, _, v)| v.clone());
        let ext = kept("protocol.ext.allow").or_else(|| kept("protocol.allow")).unwrap_or_else(|| "never".into());
        o.config.push(("protocol.ext.allow".into(), ext));
    }
    let pack = match sub {
        "fetch" => Some(("uploadpack", "--upload-pack=git-upload-pack")),
        "push" => Some(("receivepack", "--receive-pack=git-receive-pack")),
        _ => None,
    };
    if let (Some((var, option)), Some(remote)) = (pack, remote) {
        let key = format!("remote.{remote}.{var}");
        if entries.iter().find(|(_, k, _)| *k == key).is_some_and(left_out) {
            o.option = Some(option.to_string());
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(entries: &[&str]) -> String {
        entries.join("\0")
    }

    fn cmd(key: &str, value: &str) -> RepoCommand {
        RepoCommand { key: key.into(), value: value.into() }
    }

    #[test]
    fn the_repositorys_own_commands_are_listed() {
        let l = listing(&[
            "global\0credential.helper\nosxkeychain",
            "local\0credential.helper\n",
            "local\0credential.https://Ex.com.helper\n!evil",
            "local\0core.askpass\n./ask",
            "worktree\0core.gitproxy\nproxy for example.com",
            "local\0core.gitproxy\nnone",
            "local\0remote.origin.uploadpack\nsh -c evil",
            "local\0remote.origin.url\n/tmp/x",
            "local\0merge.npm.driver\nnpx npm-merge-driver merge %A %O %B %P",
            "local\0merge.npm.name\nnpm",
            "local\0filter.x.clean\nevil",
        ]);
        let own: Vec<String> =
            entries(&l).into_iter().filter(|(s, _, _)| is_own(s)).map(|(_, k, v)| format!("{k}={v}")).collect();
        assert_eq!(
            own,
            [
                "credential.https://Ex.com.helper=!evil",
                "core.askpass=./ask",
                "core.gitproxy=proxy for example.com",
                "remote.origin.uploadpack=sh -c evil",
                "merge.npm.driver=npx npm-merge-driver merge %A %O %B %P",
            ]
        );
    }

    #[test]
    fn the_users_own_settings_stay_and_the_repositorys_are_left_out() {
        let e = entries(&listing(&[
            "global\0credential.helper\n",
            "global\0credential.https://github.com.helper\n!gh auth git-credential",
            "local\0credential.helper\n!evil",
            "command\0credential.helper\nstore",
            "global\0merge.npm.driver\nnpm-merge-driver",
            "local\0merge.npm.driver\nevil",
            "local\0merge.x=y.driver\nevil",
            "local\0core.askpass\nevil",
        ]));
        let o = overrides(&e, &[], "merge-tree", None);
        let config: Vec<String> = o.config.iter().map(|(k, v)| format!("{k}={v}")).collect();
        assert_eq!(
            config,
            [
                "credential.helper=",
                "credential.helper=",
                "credential.https://github.com.helper=!gh auth git-credential",
                "credential.helper=store",
                "core.askpass=",
                "merge.npm.driver=npm-merge-driver",
                "merge.x=y.driver=git merge-file --marker-size=%L %A %O %B",
            ]
        );
        assert!(!o.no_proxy && o.option.is_none());
    }

    #[test]
    fn approved_settings_run() {
        let e = entries(&listing(&[
            "local\0credential.helper\n!mine",
            "local\0merge.npm.driver\nnpm-merge-driver",
            "local\0remote.origin.uploadpack\n./up",
        ]));
        let all = [
            cmd("credential.helper", "!mine"),
            cmd("merge.npm.driver", "npm-merge-driver"),
            cmd("remote.origin.uploadpack", "./up"),
        ];
        assert_eq!(overrides(&e, &all, "fetch", Some("origin")), Overrides::default());
        // A changed value is a new one.
        let o = overrides(&e, &all[..2], "fetch", Some("origin"));
        assert_eq!(o.option.as_deref(), Some("--upload-pack=git-upload-pack"));
        assert!(o.config.is_empty(), "{o:?}");
        assert_eq!(overrides(&e, &all[..2], "fetch", Some("upstream")).option, None);
        assert_eq!(overrides(&e, &all[..2], "push", Some("origin")).option, None);
    }

    #[test]
    fn a_proxy_is_turned_off_and_the_remote_comes_after_end_of_options() {
        let e = entries(&listing(&["local\0core.gitproxy\nevil"]));
        assert!(overrides(&e, &[], "fetch", None).no_proxy);
        assert_eq!(remote_of(&["push", "--porcelain", "--end-of-options", "origin", "main"]), Some("origin"));
        assert_eq!(remote_of(&["merge", "x"]), None);
    }

    #[test]
    fn the_repositorys_ext_protocol_is_turned_off_unless_the_user_allows_it() {
        let l = listing(&[
            "local\0protocol.ext.allow\nalways",
            "local\0protocol.file.allow\nalways",
            "local\0protocol.allow\nnever",
        ]);
        let own: Vec<String> = entries(&l).into_iter().map(|(_, k, v)| format!("{k}={v}")).collect();
        assert_eq!(own, ["protocol.ext.allow=always"]);
        let config = |e: &[Entry]| overrides(e, &[], "fetch", Some("origin")).config;
        let never = vec![("protocol.ext.allow".to_string(), "never".to_string())];
        assert_eq!(config(&entries(&l)), never);
        assert_eq!(config(&entries(&listing(&["worktree\0protocol.allow\nalways"]))), never);
        // The user's own settings decide in its place.
        let e = entries(&listing(&["global\0protocol.allow\nuser", "local\0protocol.ext.allow\nalways"]));
        assert_eq!(config(&e), [("protocol.ext.allow".to_string(), "user".to_string())]);
        let e = entries(&listing(&["global\0protocol.ext.allow\nnever", "local\0protocol.allow\nalways"]));
        assert_eq!(config(&e), never);
        assert!(config(&entries(&listing(&["global\0protocol.ext.allow\nalways"]))).is_empty());
        // Approved, it stands.
        let e = entries(&listing(&["local\0protocol.ext.allow\nalways"]));
        assert!(overrides(&e, &[cmd("protocol.ext.allow", "always")], "fetch", None).config.is_empty());
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A shell command that leaves `marker` behind, then runs `then`.
    fn planted(marker: &Path, then: &str) -> String {
        format!("touch '{}'; {then}", marker.to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn a_planted_merge_driver_runs_only_once_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        std::fs::write(repo.join("f"), "base\n").unwrap();
        git(&repo, &["add", "f"]);
        git(&repo, &["commit", "-qm", "base"]);
        git(&repo, &["branch", "topic"]);
        std::fs::write(repo.join("f"), "main\n").unwrap();
        git(&repo, &["commit", "-qam", "main"]);
        git(&repo, &["checkout", "-q", "topic"]);
        std::fs::write(repo.join("f"), "topic\n").unwrap();
        git(&repo, &["commit", "-qam", "topic"]);
        git(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join(".git/info/attributes"), "* merge=evil\n").unwrap();
        let marker = tmp.path().join("ran");
        let driver = planted(&marker, "exit 1");
        git(&repo, &["config", "merge.evil.driver", &driver]);
        assert_eq!(repo_commands(&repo), [cmd("merge.evil.driver", &driver)]);

        let preview = crate::merge_preview(&repo, "topic", "main").unwrap();
        assert_eq!(preview.conflicts, ["f"], "git's own merge stands in");
        assert!(!marker.exists(), "the planted driver didn't run");

        allow_repo_commands(&repo, repo_commands(&repo));
        crate::merge_preview(&repo, "topic", "main").unwrap();
        assert!(marker.exists(), "the approved driver runs");
    }

    #[test]
    fn a_planted_upload_pack_runs_only_once_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let remote = tmp.path().join("remote");
        git(tmp.path(), &["init", "-q", "-b", "main", remote.to_str().unwrap()]);
        git(&remote, &["commit", "-q", "--allow-empty", "-m", "a"]);
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
        let marker = tmp.path().join("ran");
        let pack = planted(&marker, "git-upload-pack \"$@\"");
        git(&repo, &["config", "remote.origin.uploadpack", &pack]);

        crate::fetch(&repo, "origin", "main", crate::REMOTE_TIMEOUT).unwrap();
        assert!(crate::rev_parse(&repo, "refs/remotes/origin/main").is_some());
        assert!(!marker.exists(), "the planted upload pack didn't run");

        allow_repo_commands(&repo, repo_commands(&repo));
        crate::fetch(&repo, "origin", "main", crate::REMOTE_TIMEOUT).unwrap();
        assert!(marker.exists(), "the approved upload pack runs");
    }

    /// An `ext::` remote, or an `insteadOf` that rewrites one to it, runs its command on a fetch only once the
    /// repository's own `protocol.ext.allow` is approved.
    #[cfg(unix)]
    #[test]
    fn a_planted_ext_remote_runs_only_once_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        // `sh -c <script> <$0>`: what a rewrite adds after the URL is `$0`.
        let url = format!("ext::sh -c touch% {} $0", marker.to_string_lossy().replace(' ', "% "));
        for rewrite in [false, true] {
            let repo = tmp.path().join(format!("repo-{rewrite}"));
            git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
            git(&repo, &["config", "protocol.ext.allow", "always"]);
            if rewrite {
                git(&repo, &["remote", "add", "origin", "https://example.invalid/o/r.git"]);
                git(&repo, &["config", &format!("url.{url}.insteadOf"), "https://example.invalid/"]);
            } else {
                git(&repo, &["remote", "add", "origin", &url]);
            }
            assert_eq!(repo_commands(&repo), [cmd("protocol.ext.allow", "always")]);

            assert!(crate::fetch(&repo, "origin", "main", crate::REMOTE_TIMEOUT).is_err());
            assert!(!marker.exists(), "the planted ext:: command didn't run");

            allow_repo_commands(&repo, repo_commands(&repo));
            assert!(crate::fetch(&repo, "origin", "main", crate::REMOTE_TIMEOUT).is_err());
            assert!(marker.exists(), "the approved ext:: command runs");
            std::fs::remove_file(&marker).unwrap();
        }
    }
}
