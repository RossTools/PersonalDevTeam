//! A repository's own settings that name a command git runs when PDT fetches, pushes or merges (PDT-935): a credential
//! helper, `core.askPass`, `core.gitProxy`, a remote's `uploadpack` / `receivepack`, a merge driver, and
//! `protocol.ext.allow` / `protocol.allow` (PDT-943), which let an `ext::` remote URL (or an `insteadOf` rewrite to
//! one) run its command, and (PDT-939) `core.alternateRefsCommand`, the signing programs (`gpg.program`,
//! `gpg.<format>.program`, `gpg.ssh.defaultKeyCommand`) and the repository's own hooks (in `.git/hooks`, or a
//! `core.hooksPath` its own config sets), listed as `hook:<name>`. Set in a
//! repository folder from an archive (or by an agent working in it), they would run the moment PDT fetches or previews
//! a merge in the background. PDT leaves those in the repository's own config (`.git/config`, a file it includes,
//! `config.worktree`) out of its fetches, pushes, merges, commits and other writes until the user approves them
//! ([`allow_repo_commands`]); the user's own settings (global, system) still apply. `git worktree add` runs the hooks
//! on purpose (a Start), so it isn't guarded.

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

/// The git commands PDT runs that may run one: those that talk to a remote or merge, and the writes that run hooks or
/// sign.
const GUARDED: [&str; 12] = [
    "fetch",
    "push",
    "merge",
    "merge-tree",
    "commit",
    "commit-tree",
    "update-ref",
    "branch",
    "add",
    "rm",
    "checkout",
    "reset",
];

/// The hooks those commands may run (`pre-auto-gc` through the `gc --auto` after a fetch, merge or commit).
const HOOKS: [&str; 12] = [
    "reference-transaction",
    "pre-push",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "post-merge",
    "post-checkout",
    "post-rewrite",
    "post-index-change",
    "pre-auto-gc",
];

/// How a hook of the repository's own is listed: `hook:pre-push`, with the hook file as the repository's config names
/// it and a hash of its contents as its value (`.husky/_/pre-push sha256:…`). Not its absolute path (PDT-998): a
/// relative `core.hooksPath` is a folder in each worktree, and the same script approved in one runs in all of them,
/// while a changed script is a new one that waits for approval again.
const HOOK_KEY: &str = "hook:";

/// Where git looks for hooks when the repository's config names no `core.hooksPath`, as a hook's value shows it.
const DEFAULT_HOOKS: &str = ".git/hooks";

/// Where hooks go when the repository's own aren't approved and the user's settings name no hooks folder of theirs:
/// nowhere, as for PDT's own commits.
const NO_HOOKS: &str = "/dev/null";

/// The signing settings under `gpg.` that name a program (with `gpg.program`).
const SIGNING: [&str; 4] = ["openpgp.program", "ssh.program", "x509.program", "ssh.defaultkeycommand"];

/// What runs instead of a `core.alternateRefsCommand` the user hasn't approved: what git runs with none.
const ALTERNATE_REFS: &str = "git --git-dir=\"$1\" for-each-ref '--format=%(objectname)'";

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
/// gives the args to run it with (a fetch's or push's `--upload-pack` / `--receive-pack` goes after the command, and
/// so does what keeps any command out of submodules, `submodules`).
pub(crate) fn guard(cmd: &mut Command, dir: &Path, args: &[&str]) -> Vec<String> {
    let mut out = crate::submodules::no_recursion(args);
    if crate::repo_config::subcommand(args) == Some("add") {
        crate::submodules::keep_add_out(dir, &mut out);
    }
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
    let paths = crate::run(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir", "--git-path", "hooks"]);
    let paths = paths.unwrap_or_default();
    let mut paths = paths.lines().map(PathBuf::from);
    let (common, hooks_dir) = (paths.next(), paths.next());
    let listing = crate::run(dir, &["config", "--list", "--show-scope", "--includes", "-z"]).unwrap_or_default();
    let mut found = entries(&listing);
    if let Some(hooks_dir) = hooks_dir.filter(|_| hooks_are_own(&listing)) {
        found.extend(hooks(&hooks_dir, &hooks_path(&listing)));
    }
    let r = Arc::new((common, found));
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

/// Whether the hooks folder git uses is the repository's own: `.git/hooks`, or a `core.hooksPath` its own config sets,
/// not one the user's settings set.
fn hooks_are_own(listing: &str) -> bool {
    parse(listing)
        .filter(|(_, key, _)| key.eq_ignore_ascii_case("core.hookspath"))
        .last()
        .is_none_or(|(s, _, _)| is_own(s))
}

/// The hooks folder as the repository's own config names it (the last `core.hooksPath`), or git's default.
fn hooks_path(listing: &str) -> String {
    let set = parse(listing).filter(|(_, key, _)| key.eq_ignore_ascii_case("core.hookspath")).last();
    let path = set.map(|(_, _, v)| v.trim_end_matches(['/', '\\'])).filter(|v| !v.is_empty());
    path.unwrap_or(DEFAULT_HOOKS).to_string()
}

/// The hooks in `dir` PDT's commands may run, as the repository's own entries: `hook:<name>`, valued as `shown` (the
/// folder as the config names it) joined with the name, and the hash of the file's contents.
fn hooks(dir: &Path, shown: &str) -> Vec<Entry> {
    HOOKS
        .iter()
        .filter_map(|name| {
            let file = dir.join(name);
            std::fs::metadata(&file).ok().filter(|m| m.is_file() && runnable(m))?;
            // One git can run but PDT can't read is still left out, as one no approval covers.
            let value = match std::fs::read(&file) {
                Ok(contents) => hook_value(shown, name, &contents),
                Err(_) => format!("{shown}/{name} unreadable"),
            };
            Some(("local".to_string(), format!("{HOOK_KEY}{name}"), value))
        })
        .collect()
}

/// A hook's value: where it is, as the config names its folder, and the hash of what it runs.
fn hook_value(shown: &str, name: &str, contents: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(contents).iter().map(|b| format!("{b:02x}")).collect();
    format!("{shown}/{name} sha256:{hash}")
}

/// Whether git runs a hook file: when it is executable (on Windows, whenever it is there).
#[cfg(unix)]
fn runnable(meta: &std::fs::Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
}

#[cfg(not(unix))]
fn runnable(_: &std::fs::Metadata) -> bool {
    true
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
    AlternateRefs,
    /// `gpg.program`, `gpg.<format>.program`, `gpg.ssh.defaultKeyCommand`: run to sign a commit or check a signature.
    Signing,
    /// A hook file (`hook:<name>`).
    Hook,
    /// `core.hooksPath`: not a command itself, kept from the user's own scopes to put their hooks folder back.
    HooksPath,
}

fn kind(key: &str) -> Option<Kind> {
    if key.starts_with(HOOK_KEY) {
        return Some(Kind::Hook);
    }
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
        ("core", "alternaterefscommand", false) => Some(Kind::AlternateRefs),
        ("core", "hookspath", false) => Some(Kind::HooksPath),
        ("gpg", "program", false) => Some(Kind::Signing),
        ("gpg", "program" | "defaultkeycommand", true) if SIGNING.contains(&rest) => Some(Kind::Signing),
        _ => None,
    }
}

/// The entries of `git config --list --show-scope --includes -z` (`scope NUL key LF value NUL`) that name a command.
/// An empty credential helper (it clears the list), a `none` proxy and a protocol allowed `never` are kept only from the
/// user's own scopes, where they matter to what is run in place of the repository's.
fn entries(listing: &str) -> Vec<Entry> {
    let mut out = vec![];
    for (scope, key, value) in parse(listing) {
        let Some(k) = kind(key) else { continue };
        let runs = k != Kind::HooksPath
            && !value.trim().is_empty()
            && !(k == Kind::Proxy && value.trim_start().starts_with("none"))
            && !(k == Kind::ExtProtocol && value.trim().eq_ignore_ascii_case("never"));
        if runs || !is_own(scope) {
            out.push((scope.to_string(), key.to_string(), value.to_string()));
        }
    }
    out
}

/// The scope, key and value of each entry of `git config --list --show-scope -z`.
fn parse(listing: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut tokens = listing.split('\0');
    std::iter::from_fn(move || {
        let (scope, entry) = (tokens.next()?, tokens.next()?);
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        Some((scope, key, value))
    })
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
    // The last setting wins: put back the last one kept (of `keys`, which git reads as one setting) as `key`.
    let last_kept_of = |o: &mut Overrides, keys: &[&str], key: &str, default: &str| {
        let all: Vec<&Entry> = entries.iter().filter(|(_, k, _)| keys.contains(&k.as_str())).collect();
        if all.last().is_some_and(|e| left_out(e)) {
            let kept = all.iter().rev().find(|e| !left_out(e)).map_or(default, |(_, _, v)| v.as_str());
            o.config.push((key.to_string(), kept.to_string()));
        }
    };
    let last_kept = |o: &mut Overrides, key: &str, default: &str| last_kept_of(o, &[key], key, default);
    last_kept(&mut o, "core.askpass", "");
    let mut drivers: Vec<&str> = of(Kind::MergeDriver).map(|(_, k, _)| k.as_str()).collect();
    drivers.dedup();
    for key in drivers {
        last_kept(&mut o, key, TEXT_MERGE);
    }
    last_kept(&mut o, "core.alternaterefscommand", ALTERNATE_REFS);
    // `gpg.program` and `gpg.openpgp.program` are one setting; the defaults are git's. An empty key command fails, as
    // none does when the signing key isn't set.
    last_kept_of(&mut o, &["gpg.program", "gpg.openpgp.program"], "gpg.openpgp.program", "gpg");
    last_kept(&mut o, "gpg.ssh.program", "ssh-keygen");
    last_kept(&mut o, "gpg.x509.program", "gpgsm");
    last_kept(&mut o, "gpg.ssh.defaultkeycommand", "");
    // Hooks run from one folder: any of the repository's left out, none of its run, and the user's own folder (if
    // they set one) comes back.
    if of(Kind::Hook).any(left_out) {
        let theirs = of(Kind::HooksPath).next_back().map_or(NO_HOOKS, |(_, _, v)| v.as_str());
        o.config.push(("core.hooksPath".into(), theirs.to_string()));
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

    #[test]
    fn the_repositorys_alternate_refs_command_and_signing_programs_are_left_out() {
        let e = entries(&listing(&[
            "global\0gpg.program\nmy-gpg",
            "local\0gpg.openpgp.program\nevil",
            "local\0gpg.ssh.program\nevil",
            "local\0gpg.x509.program\nevil",
            "local\0gpg.ssh.defaultkeycommand\nevil",
            "local\0gpg.format\nssh",
            "local\0core.alternaterefscommand\nevil",
        ]));
        assert_eq!(e.iter().filter(|(s, _, _)| is_own(s)).count(), 5);
        let config: Vec<String> =
            overrides(&e, &[], "fetch", None).config.iter().map(|(k, v)| format!("{k}={v}")).collect();
        assert_eq!(
            config,
            [
                "core.alternaterefscommand=git --git-dir=\"$1\" for-each-ref '--format=%(objectname)'",
                "gpg.openpgp.program=my-gpg",
                "gpg.ssh.program=ssh-keygen",
                "gpg.x509.program=gpgsm",
                "gpg.ssh.defaultkeycommand=",
            ]
        );
        // `gpg.program` set last in the repository's own config outranks the user's `gpg.openpgp.program`.
        let e = entries(&listing(&["global\0gpg.openpgp.program\nmine", "local\0gpg.program\nevil"]));
        assert_eq!(overrides(&e, &[], "merge", None).config, [("gpg.openpgp.program".into(), "mine".into())]);
    }

    #[test]
    fn the_repositorys_hooks_are_turned_off_and_the_users_hooks_folder_comes_back() {
        let hook = |name: &str| ("local".to_string(), format!("hook:{name}"), format!(".git/hooks/{name} sha256:00"));
        let mut e = vec![hook("pre-push")];
        let config = |e: &[Entry], allowed: &[RepoCommand]| overrides(e, allowed, "push", Some("origin")).config;
        assert_eq!(config(&e, &[]), [("core.hooksPath".into(), "/dev/null".into())]);
        assert!(config(&e, &[cmd("hook:pre-push", ".git/hooks/pre-push sha256:00")]).is_empty());
        e.splice(0..0, entries(&listing(&["global\0core.hookspath\n~/hooks", "local\0core.hookspath\n.husky"])));
        assert_eq!(config(&e, &[]), [("core.hooksPath".into(), "~/hooks".into())]);
        assert!(!own_hooks(&["global\0core.hookspath\n~/hooks"]));
        assert!(own_hooks(&["global\0core.hookspath\n~/hooks", "local\0core.hookspath\n.h"]));
        assert!(own_hooks(&["local\0core.bare\nfalse"]));
    }

    fn own_hooks(entries: &[&str]) -> bool {
        hooks_are_own(&listing(entries))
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

    /// A hook file in `dir` that runs `script`.
    #[cfg(unix)]
    fn hook(dir: &Path, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A repository at `tmp/name` with one commit on `main`.
    #[cfg(unix)]
    fn repo_with_commit(tmp: &Path, name: &str) -> PathBuf {
        let repo = tmp.join(name);
        git(tmp, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", name]);
        repo
    }

    /// `core.alternateRefsCommand` runs on a fetch into a repository that borrows another's objects.
    #[cfg(unix)]
    #[test]
    fn a_planted_alternate_refs_command_runs_only_once_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let remote = repo_with_commit(tmp.path(), "remote");
        let lender = repo_with_commit(tmp.path(), "lender");
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
        let objects = lender.join(".git/objects");
        std::fs::write(repo.join(".git/objects/info/alternates"), format!("{}\n", objects.display())).unwrap();
        let marker = tmp.path().join("ran");
        let command = planted(&marker, "true");
        git(&repo, &["config", "core.alternateRefsCommand", &command]);
        assert_eq!(repo_commands(&repo), [cmd("core.alternaterefscommand", &command)]);

        crate::fetch(&repo, "origin", "main", crate::REMOTE_TIMEOUT).unwrap();
        assert!(crate::rev_parse(&repo, "refs/remotes/origin/main").is_some());
        assert!(!marker.exists(), "the planted alternate refs command didn't run");

        allow_repo_commands(&repo, repo_commands(&repo));
        git(&remote, &["commit", "-q", "--allow-empty", "-m", "more"]);
        crate::fetch(&repo, "origin", "main", crate::REMOTE_TIMEOUT).unwrap();
        assert!(marker.exists(), "the approved alternate refs command runs");
    }

    /// The repository's own hooks don't run on PDT's fetch, push or fast-forward (`merge --ff-only`, `update-ref`)
    /// until approved.
    #[cfg(unix)]
    #[test]
    fn planted_hooks_run_only_once_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let remote = repo_with_commit(tmp.path(), "remote");
        git(&remote, &["checkout", "-q", "--detach"]);
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["clone", "-q", remote.to_str().unwrap(), repo.to_str().unwrap()]);
        git(&repo, &["branch", "other", "main"]);
        git(&remote, &["commit", "-q", "--allow-empty", "-m", "more"]);
        git(&remote, &["branch", "-f", "main", "HEAD"]);
        git(&remote, &["branch", "-f", "other", "HEAD"]);
        let marker = tmp.path().join("ran");
        let hooks = repo.join(".git/hooks");
        for name in ["reference-transaction", "pre-push", "post-merge", "pre-auto-gc"] {
            hook(&hooks, name, &planted(&marker, "exit 0"));
        }
        let listed: Vec<String> = repo_commands(&repo).into_iter().map(|c| c.key).collect();
        assert_eq!(listed, ["hook:reference-transaction", "hook:pre-push", "hook:post-merge", "hook:pre-auto-gc"]);

        crate::fetch(&repo, "origin", "main", crate::REMOTE_TIMEOUT).unwrap();
        // `main` is checked out (`merge --ff-only`), `other` isn't (`update-ref`).
        for branch in ["main", "other"] {
            let ff = crate::fast_forward(&repo, branch, crate::REMOTE_TIMEOUT).unwrap();
            assert!(matches!(ff, crate::FastForward::Updated { .. }), "{ff:?}");
        }
        let pushed = crate::push(&repo, "origin", &["main:refs/heads/pushed"], crate::REMOTE_TIMEOUT).unwrap();
        assert_eq!(pushed, crate::PushOutcome::Pushed);
        assert!(!marker.exists(), "the planted hooks didn't run");

        allow_repo_commands(&repo, repo_commands(&repo));
        crate::push(&repo, "origin", &["main:refs/heads/pushed-again"], crate::REMOTE_TIMEOUT).unwrap();
        assert!(marker.exists(), "the approved hooks run");
    }

    /// A hook approved in the main checkout runs in its worktrees, where a relative `core.hooksPath` (husky's
    /// `.husky/_`) is a folder of their own, and a changed hook waits for approval again.
    #[cfg(unix)]
    #[test]
    fn an_approved_hook_runs_in_every_worktree_until_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let remote = repo_with_commit(tmp.path(), "remote");
        git(&remote, &["checkout", "-q", "--detach"]);
        let repo = tmp.path().join("repo");
        git(tmp.path(), &["clone", "-q", remote.to_str().unwrap(), repo.to_str().unwrap()]);
        git(&repo, &["config", "core.hooksPath", ".husky/_"]);
        let marker = tmp.path().join("ran");
        let script = planted(&marker, "exit 0");
        hook(&repo.join(".husky/_"), "pre-push", &script);
        let approved = repo_commands(&repo);
        assert_eq!(approved.len(), 1);
        assert_eq!(approved[0].key, "hook:pre-push");
        assert!(approved[0].value.starts_with(".husky/_/pre-push sha256:"), "{}", approved[0].value);
        allow_repo_commands(&repo, approved.clone());

        let wt = tmp.path().join("wt");
        git(&repo, &["worktree", "add", "-q", "-b", "topic", wt.to_str().unwrap()]);
        hook(&wt.join(".husky/_"), "pre-push", &script);
        assert_eq!(repo_commands(&wt), approved);
        crate::push(&wt, "origin", &["topic:refs/heads/topic"], crate::REMOTE_TIMEOUT).unwrap();
        assert!(marker.exists(), "the approved hook runs in the worktree");
        std::fs::remove_file(&marker).unwrap();

        hook(&wt.join(".husky/_"), "pre-push", &format!("{script}; echo changed"));
        assert_ne!(repo_commands(&wt), approved);
        crate::push(&wt, "origin", &["topic:refs/heads/topic-again"], crate::REMOTE_TIMEOUT).unwrap();
        assert!(!marker.exists(), "the changed hook waits for approval");
    }

    #[test]
    fn a_hook_is_valued_by_its_folder_as_configured_and_its_contents() {
        assert_eq!(hooks_path(&listing(&["local\0core.bare\nfalse"])), ".git/hooks");
        assert_eq!(
            hooks_path(&listing(&["local\0core.hookspath\n.h", "local\0core.hookspath\n.husky/_/"])),
            ".husky/_"
        );
        let a = hook_value(".husky/_", "pre-push", b"#!/bin/sh\nexit 0\n");
        assert!(a.starts_with(".husky/_/pre-push sha256:") && a.len() == ".husky/_/pre-push sha256:".len() + 64, "{a}");
        assert_eq!(a, hook_value(".husky/_", "pre-push", b"#!/bin/sh\nexit 0\n"));
        assert_ne!(a, hook_value(".husky/_", "pre-push", b"#!/bin/sh\nexit 1\n"));
    }

    /// The repository's own signing program doesn't run on PDT's `git log` of a signed commit (`log.showSignature`),
    /// or on a merge it signs (`commit.gpgSign`) until approved.
    #[cfg(unix)]
    #[test]
    fn a_planted_signing_program_runs_only_once_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = repo_with_commit(tmp.path(), "repo");
        let base = crate::rev_parse(&repo, "HEAD").unwrap();
        let tree = crate::run(&repo, &["rev-parse", "HEAD^{tree}"]).unwrap();
        let signed = format!(
            "tree {tree}\nparent {base}\nauthor t <t@t> 0 +0000\ncommitter t <t@t> 0 +0000\ngpgsig -----BEGIN PGP \
             SIGNATURE-----\n \n -----END PGP SIGNATURE-----\n\nsigned\n"
        );
        let file = tmp.path().join("commit");
        std::fs::write(&file, signed).unwrap();
        let sha = crate::run(&repo, &["hash-object", "-t", "commit", "-w", "--", file.to_str().unwrap()]).unwrap();
        git(&repo, &["branch", "topic", &sha]);
        let marker = tmp.path().join("ran");
        let program = planted(&marker, "exit 1");
        let script = tmp.path().join("sign");
        hook(tmp.path(), "sign", &program);
        git(&repo, &["config", "log.showSignature", "true"]);
        git(&repo, &["config", "gpg.program", script.to_str().unwrap()]);

        let commits = crate::commits_between(&repo, &base, &sha).unwrap();
        assert_eq!(commits.len(), 1);
        assert!(!marker.exists(), "PDT's git log didn't run the signing program");

        git(&repo, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        // PDT's merge commits with the repository's identity (CI has no global one).
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "user.email", "t@t"]);
        git(&repo, &["config", "commit.gpgSign", "true"]);
        git(&repo, &["config", "gpg.format", "ssh"]);
        git(&repo, &["config", "gpg.ssh.program", script.to_str().unwrap()]);
        // A key file that is there (newer git signs with none that isn't) but no key: ssh-keygen stands in, and fails.
        let key = tmp.path().join("key");
        std::fs::write(&key, "not a key\n").unwrap();
        git(&repo, &["config", "user.signingKey", key.to_str().unwrap()]);
        let _ = crate::merge_base_in(&repo, "topic");
        crate::abort_merge(&repo).unwrap();
        assert!(!marker.exists(), "the planted ssh signing program didn't run");

        allow_repo_commands(&repo, repo_commands(&repo));
        let _ = crate::merge_base_in(&repo, "topic");
        assert!(marker.exists(), "the approved signing program runs");
    }
}
