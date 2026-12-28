//! Failures a pull request shares with its base branch (PDT-641): a check that fails on the pull request's head and on
//! the base branch's latest run is the base's to fix, not the pull request's, so the review workflow waits for the
//! base instead of asking. A check is a CI workflow (or pipeline) and one of its failed jobs, `workflow: job`, or the
//! workflow alone when its run names no failed job. Also the pull request's own diff, compared across a rebase: an
//! approval holds while it is the same.

use crate::pr::{CiRun, CiState};
use sha2::{Digest, Sha256};

/// The failed checks of `runs` (one commit's newest run of each workflow): `workflow: job`, else `workflow`.
pub fn failed_checks(runs: &[CiRun]) -> Vec<String> {
    let mut out: Vec<String> = runs
        .iter()
        .filter(|r| r.state == CiState::Failed)
        .flat_map(|r| match r.failed_jobs.as_slice() {
            [] => vec![r.name.clone()],
            jobs => jobs.iter().map(|j| format!("{}: {j}", r.name)).collect(),
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The newest run of each workflow on a branch that has finished (passed or failed): what the branch's CI says now.
/// A run still going, or cancelled, says nothing yet.
pub fn latest_finished(runs: &[CiRun]) -> Vec<&CiRun> {
    let mut newest: Vec<&CiRun> = vec![];
    for r in runs.iter().filter(|r| matches!(r.state, CiState::Passed | CiState::Failed)) {
        match newest.iter_mut().find(|n| n.provider == r.provider && n.name == r.name) {
            Some(n) if r.order(n).is_gt() => *n = r,
            Some(_) => {}
            None => newest.push(r),
        }
    }
    newest
}

/// The base branch's latest finished runs (`latest`) to compare a pull request with, failed runs' jobs read by `jobs`
/// where the provider didn't name them. A failed run whose jobs can't be read is left out: its workflow's checks are
/// then unknown on the base (the pull request's own), not all failing there.
pub fn base_runs<E>(latest: Vec<CiRun>, mut jobs: impl FnMut(&CiRun) -> Result<Vec<String>, E>) -> Vec<CiRun> {
    latest
        .into_iter()
        .filter_map(|mut r| {
            if r.state == CiState::Failed && r.failed_jobs.is_empty() {
                r.failed_jobs = jobs(&r).ok()?;
            }
            Some(r)
        })
        .collect()
}

/// How one check stands on the base branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnBase {
    /// Its workflow's latest finished run there failed it.
    Fails,
    /// That run passed it (it ran and the job didn't fail).
    Passes,
    /// No finished run of its workflow there.
    Unknown,
}

/// How `check` (`workflow: job` or `workflow`) stands on a branch whose latest finished runs are `base`. A run that
/// failed naming no jobs fails every check of its workflow.
pub fn on_base(check: &str, base: &[&CiRun]) -> OnBase {
    let (workflow, job) = match check.split_once(": ") {
        Some((w, j)) => (w, Some(j)),
        None => (check, None),
    };
    let Some(run) = base.iter().find(|r| r.name == workflow) else { return OnBase::Unknown };
    match run.state {
        CiState::Failed => match job {
            Some(j) if !run.failed_jobs.is_empty() && !run.failed_jobs.iter().any(|f| f == j) => OnBase::Passes,
            _ => OnBase::Fails,
        },
        _ => OnBase::Passes,
    }
}

/// A pull request's failed checks, split by how they stand on its base branch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Split {
    /// Failing on the base too.
    pub inherited: Vec<String>,
    /// Passing there, or not run there: the pull request's own.
    pub own: Vec<String>,
}

impl Split {
    /// Every failure is the base's (and there is one).
    pub fn all_inherited(&self) -> bool {
        !self.inherited.is_empty() && self.own.is_empty()
    }
}

/// Splits the failed checks of the pull request's head (`head`, its newest runs) by the base branch's runs (`base`, any
/// order and commits).
pub fn split(head: &[CiRun], base: &[CiRun]) -> Split {
    let latest = latest_finished(base);
    let mut out = Split::default();
    for c in failed_checks(head) {
        match on_base(&c, &latest) {
            OnBase::Fails => out.inherited.push(c),
            OnBase::Passes | OnBase::Unknown => out.own.push(c),
        }
    }
    out
}

/// Where the base branch stands on checks it was failing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseNow {
    /// One still fails there.
    Failing,
    /// Every one passes there now.
    Fixed,
    /// None fails, but one has no finished run yet (a fix being built).
    Pending,
}

/// How the base branch stands on `checks` now, from its runs.
pub fn base_now(checks: &[String], base: &[CiRun]) -> BaseNow {
    let latest = latest_finished(base);
    let states: Vec<OnBase> = checks.iter().map(|c| on_base(c, &latest)).collect();
    if states.contains(&OnBase::Fails) {
        BaseNow::Failing
    } else if states.is_empty() || states.contains(&OnBase::Unknown) {
        BaseNow::Pending
    } else {
        BaseNow::Fixed
    }
}

/// The commit the base branch's latest finished runs of `checks`' workflows ran on (the newest), for saying which fix
/// the pull request was updated for.
pub fn base_sha(checks: &[String], base: &[CiRun]) -> Option<String> {
    let latest = latest_finished(base);
    let workflows: Vec<&str> = checks.iter().map(|c| c.split_once(": ").map_or(c.as_str(), |(w, _)| w)).collect();
    latest
        .into_iter()
        .filter(|r| workflows.contains(&r.name.as_str()))
        .max_by(|a, b| a.created_at.cmp(&b.created_at))
        .map(|r| r.head_sha.clone())
}

/// Whether a run on `run_branch` is the merge queue's for `base` (GitHub's `gh-readonly-queue/main/pr-12-<sha>`). The
/// queue checks the base's head with a pull request on top, so its runs count as the base's CI (PDT-984): a base
/// checked only through its merge queue has no other recent runs.
pub fn queue_of(run_branch: &str, base: &str) -> bool {
    run_branch
        .strip_prefix("gh-readonly-queue/")
        .and_then(|r| r.strip_prefix(base))
        .is_some_and(|r| r.starts_with("/pr-"))
}

/// The pull request a merge-queue run into `base` checks: 990 for `gh-readonly-queue/main/pr-990-<sha>`.
pub fn queue_pr(run_branch: &str, base: &str) -> Option<u32> {
    let rest = run_branch.strip_prefix("gh-readonly-queue/")?.strip_prefix(base)?.strip_prefix("/pr-")?;
    rest.split('-').next()?.parse().ok()
}

/// Whether a merge-queue run into the base counts as the base's CI (PDT-1020). The queue checks a pull request on top
/// of the base, and most failed runs there are that pull request's fault (it is dropped from the queue): a failed one
/// counts only when its pull request merged all the same (`merged`). One that passed, or is still going, counts.
pub fn queue_run_counts(run: &CiRun, merged: bool) -> bool {
    run.state != CiState::Failed || merged
}

/// How long the base's latest run of a workflow stands for the base now (a day): a new advisory breaks an audit
/// overnight with no change to the base.
pub const BASE_FRESH_MS: i64 = 24 * 60 * 60_000;

/// The base's out-of-date answers to read again before failures count as a pull request's own ([`recheck`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recheck {
    /// Workflows to start on the base again.
    pub start: Vec<String>,
    /// Workflows with a run going on the base since its latest finished one: wait for it.
    pub running: Vec<String>,
}

impl Recheck {
    pub fn is_empty(&self) -> bool {
        self.start.is_empty() && self.running.is_empty()
    }
}

/// Whether time `a` is before `b`, both RFC 3339 (else compared as text).
fn before(a: &str, b: &str) -> bool {
    match (a.parse::<jiff::Timestamp>(), b.parse::<jiff::Timestamp>()) {
        (Ok(a), Ok(b)) => a < b,
        _ => a < b,
    }
}

/// Whether a pull request's own failures (`own`, as [`split`] gives them, from its head's runs `head`) may be only the
/// base's, not yet seen there (PDT-984): every one's workflow's latest finished run on the base (`base`) started before
/// `cutoff` ([`BASE_FRESH_MS`] ago), or, for a failure that depends on when it ran (`advised`: its log names an
/// advisory), before the head's failing run of it, so the base hasn't been checked since what broke it. Those
/// workflows are read on the base again before the failures count as the pull request's: one with a run going there
/// since waits for it (`running`), any other is started (`start`). Nothing when one failure is the pull request's for
/// sure (the base passed it within the day, and since the head failed it where that counts) or never ran on the base.
pub fn recheck(own: &[String], advised: &[String], head: &[CiRun], base: &[CiRun], cutoff: &str) -> Recheck {
    let (head_latest, base_latest) = (latest_finished(head), latest_finished(base));
    let workflow = |c: &str| c.split_once(": ").map_or(c, |(w, _)| w).to_string();
    let mut out = Recheck::default();
    for c in own {
        let w = workflow(c);
        let going = |since: Option<&CiRun>| {
            base.iter().any(|r| {
                r.name == w
                    && matches!(r.state, CiState::Queued | CiState::Running)
                    && since.is_none_or(|s| r.order(s).is_gt())
            })
        };
        let Some(on_base) = base_latest.iter().find(|r| r.name == w) else {
            // Its only run there is being run again (PDT-1020: a run again is no longer finished): wait for it.
            if going(None) {
                if !out.running.contains(&w) {
                    out.running.push(w);
                }
                continue;
            }
            return Recheck::default();
        };
        let failed_at = head_latest.iter().find(|r| r.name == w).map_or("", |r| r.started());
        let since_failure = advised.contains(c) && before(on_base.started(), failed_at);
        if !(before(on_base.started(), cutoff) || since_failure) {
            return Recheck::default();
        }
        if out.start.contains(&w) || out.running.contains(&w) {
            continue;
        }
        if going(Some(on_base)) { out.running.push(w) } else { out.start.push(w) }
    }
    out
}

/// Advisory ids in a CI log: RustSec's `RUSTSEC-2026-0592`, GitHub's `GHSA-xxxx-xxxx-xxxx` and `CVE-2026-1234`,
/// upper-cased, each once, in order.
pub fn advisories(log: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for word in log.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let w = word.trim_matches('-').to_ascii_uppercase();
        if is_advisory(&w) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

fn is_advisory(w: &str) -> bool {
    let parts: Vec<&str> = w.split('-').collect();
    let digits =
        |s: &str, n: std::ops::RangeInclusive<usize>| n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    match parts.as_slice() {
        ["RUSTSEC", y, n] => digits(y, 4..=4) && digits(n, 4..=4),
        ["CVE", y, n] => digits(y, 4..=4) && digits(n, 4..=7),
        ["GHSA", a, b, c] => [a, b, c].iter().all(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_alphanumeric())),
        _ => false,
    }
}

/// The words to look for a fix by, best first: the advisories, then each check's job (`audit (cargo deny)`), then
/// its workflow when it names no job. Short names (`test`) match too much and are left out.
pub fn fix_terms(checks: &[String], advisories: &[String]) -> Vec<String> {
    let mut out: Vec<String> = advisories.to_vec();
    for c in checks {
        let name = c.split_once(": ").map_or(c.as_str(), |(_, j)| j).trim();
        if name.chars().filter(|c| c.is_alphanumeric()).count() >= 6 && !out.iter().any(|t| t == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// Whether a ticket's text mentions `term` (any case).
pub fn mentions(text: &str, term: &str) -> bool {
    !term.is_empty() && text.to_lowercase().contains(&term.to_lowercase())
}

/// One file of a pull request's own changes (against its merge base), as the forge lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile<'a> {
    pub path: &'a str,
    pub previous_path: Option<&'a str>,
    pub status: &'a str,
    /// Its unified diff; None when the forge shows none (binary, too large).
    pub patch: Option<&'a str>,
}

/// An id of a pull request's own diff that a rebase or a merge of its base leaves alone, as git's patch-id does: the
/// files and their changed lines, without the hunks' line numbers (they move as the base does). None when a file has
/// no diff to compare (binary, too large), or there are none: a change there can't be told from none.
pub fn diff_id(files: &[DiffFile<'_>]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let mut files: Vec<&DiffFile<'_>> = files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(b.path));
    let mut h = Sha256::new();
    for f in files {
        let patch = f.patch?;
        h.update(format!("file {}\0{}\0{}\0", f.path, f.previous_path.unwrap_or(""), f.status));
        for line in patch.lines() {
            // `@@ -12,7 +12,8 @@ fn context`: the counts stay, the positions go.
            let line = match line.strip_prefix("@@ ") {
                Some(rest) => hunk_counts(rest),
                None => line.to_string(),
            };
            h.update(line.as_bytes());
            h.update(b"\n");
        }
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// A hunk header's line counts, without where it starts (`-12,7 +12,8 @@` → `@@ 7 8`).
fn hunk_counts(rest: &str) -> String {
    let count = |s: &str| s.split_once(',').map_or("1", |(_, n)| n).to_string();
    let mut parts = rest.split_whitespace();
    let old = parts.next().unwrap_or_default();
    let new = parts.next().unwrap_or_default();
    format!("@@ {} {}", count(old), count(new))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, state: CiState, jobs: &[&str], at: &str, sha: &str) -> CiRun {
        CiRun {
            provider: "github_actions".into(),
            id: at.into(),
            attempt: 1,
            name: name.into(),
            state,
            url: String::new(),
            head_sha: sha.into(),
            branch: String::new(),
            created_at: at.into(),
            failed_jobs: jobs.iter().map(|j| j.to_string()).collect(),
            stopped_by_user: false,
            started_at: String::new(),
        }
    }

    #[test]
    fn checks_are_workflow_and_job() {
        let head = [
            run("CI", CiState::Failed, &["audit (cargo deny)", "test"], "1", "h"),
            run("Docs", CiState::Failed, &[], "1", "h"),
            run("Lint", CiState::Passed, &[], "1", "h"),
        ];
        assert_eq!(failed_checks(&head), ["CI: audit (cargo deny)", "CI: test", "Docs"]);
    }

    #[test]
    fn a_failure_main_shares_is_inherited_and_one_it_passes_is_the_prs_own() {
        let head = [run("CI", CiState::Failed, &["audit (cargo deny)"], "5", "h")];
        let main = [
            run("CI", CiState::Passed, &[], "1", "m0"),
            run("CI", CiState::Failed, &["audit (cargo deny)"], "2", "m1"),
            // Still going: says nothing yet.
            run("CI", CiState::Running, &[], "3", "m2"),
        ];
        let s = split(&head, &main);
        assert!(s.all_inherited(), "{s:?}");
        assert_eq!(s.inherited, ["CI: audit (cargo deny)"]);

        let head = [run("CI", CiState::Failed, &["audit (cargo deny)", "test"], "5", "h")];
        let s = split(&head, &main);
        assert!(!s.all_inherited());
        assert_eq!(s.own, ["CI: test"], "main's run failed only the audit");

        let main_green = [run("CI", CiState::Passed, &[], "4", "m3")];
        assert_eq!(split(&head, &main_green).inherited, Vec::<String>::new());
        assert!(!split(&head, &[]).all_inherited(), "no runs on main: its own");
        assert!(!split(&[], &main).all_inherited(), "nothing failing");
    }

    #[test]
    fn a_base_run_naming_no_jobs_fails_all_of_its_workflow() {
        let head = [run("CI", CiState::Failed, &["test"], "5", "h")];
        let main = [run("CI", CiState::Failed, &[], "2", "m1")];
        assert!(split(&head, &main).all_inherited());
    }

    #[test]
    fn a_base_run_whose_jobs_cant_be_read_is_unknown_not_failing() {
        let head = [run("CI", CiState::Failed, &["test"], "5", "h")];
        let latest = vec![run("CI", CiState::Failed, &[], "2", "m1"), run("Docs", CiState::Passed, &[], "2", "m1")];
        let base = base_runs(latest.clone(), |_| Err("rate limited"));
        assert_eq!(base.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Docs"]);
        let s = split(&head, &base);
        assert_eq!(s.own, ["CI: test"], "its own failure, not main's: {s:?}");
        assert_eq!(base_now(&["CI: test".to_string()], &base), BaseNow::Pending);

        let base = base_runs(latest.clone(), |_| Ok::<_, ()>(vec!["test".to_string()]));
        assert!(split(&head, &base).all_inherited(), "read: main fails it too");
        let base = base_runs(latest, |_| Ok::<_, ()>(vec![]));
        assert!(split(&head, &base).all_inherited(), "failed naming no jobs: fails all of its workflow");
    }

    #[test]
    fn the_base_is_fixed_once_its_latest_finished_run_passes() {
        let checks = vec!["CI: audit (cargo deny)".to_string()];
        let failing = run("CI", CiState::Failed, &["audit (cargo deny)"], "2", "m1");
        assert_eq!(base_now(&checks, std::slice::from_ref(&failing)), BaseNow::Failing);
        let building = [failing.clone(), run("CI", CiState::Running, &[], "3", "m2")];
        assert_eq!(base_now(&checks, &building), BaseNow::Failing, "the fix isn't built yet");
        let fixed = [failing.clone(), run("CI", CiState::Passed, &[], "3", "m2")];
        assert_eq!(base_now(&checks, &fixed), BaseNow::Fixed);
        assert_eq!(base_sha(&checks, &fixed).as_deref(), Some("m2"));
        let other_job = [run("CI", CiState::Failed, &["test"], "3", "m2")];
        assert_eq!(base_now(&checks, &other_job), BaseNow::Fixed, "the audit passed; something else broke");
        assert_eq!(base_now(&checks, &[]), BaseNow::Pending);
    }

    #[test]
    fn merge_queue_runs_are_the_bases() {
        assert!(queue_of("gh-readonly-queue/main/pr-992-0123abcd", "main"));
        assert!(!queue_of("gh-readonly-queue/main-2/pr-992-0123abcd", "main"));
        assert!(!queue_of("gh-readonly-queue/dev/pr-992-0123abcd", "main"));
        assert!(!queue_of("main", "main"));
        assert_eq!(queue_pr("gh-readonly-queue/main/pr-990-0123abcd", "main"), Some(990));
        assert_eq!(queue_pr("gh-readonly-queue/main-2/pr-990-0123abcd", "main"), None);
        assert_eq!(queue_pr("gh-readonly-queue/main/pr-x-0123abcd", "main"), None);
    }

    #[test]
    fn a_failed_queue_run_counts_only_when_its_pr_merged() {
        let failed = run("CI", CiState::Failed, &["test"], "1", "q");
        assert!(!queue_run_counts(&failed, false), "dropped from the queue: its own failure, not the base's");
        assert!(queue_run_counts(&failed, true));
        assert!(queue_run_counts(&run("CI", CiState::Passed, &[], "1", "q"), false));
        assert!(queue_run_counts(&run("CI", CiState::Running, &[], "1", "q"), false));
    }

    #[test]
    fn a_run_again_is_fresh_from_when_it_ran_again() {
        let cutoff = "2026-12-27T12:00:00Z";
        let own = vec!["audit: audit (cargo deny)".to_string()];
        let head = [run("audit", CiState::Failed, &["audit (cargo deny)"], "2026-12-28T10:00:00Z", "h")];
        let october = run("audit", CiState::Passed, &[], "2026-10-28T05:41:00Z", "m");
        // Run again: the same run, its next attempt going, its old start kept.
        let again = CiRun { state: CiState::Running, attempt: 2, ..october.clone() };
        let running = Recheck { start: vec![], running: vec!["audit".into()] };
        assert_eq!(recheck(&own, &[], &head, std::slice::from_ref(&again), cutoff), running);
        // It passed this morning: fresh, so the failure is the pull request's own.
        let passed = CiRun { state: CiState::Passed, started_at: "2026-12-28T11:00:00Z".into(), ..again };
        assert!(recheck(&own, &[], &head, &[passed], cutoff).is_empty());
    }

    #[test]
    fn a_base_not_checked_since_the_failure_or_for_a_day_is_checked_again() {
        let cutoff = "2026-12-27T12:00:00Z";
        let own = vec!["audit: audit (cargo deny)".to_string()];
        let head = [run("audit", CiState::Failed, &["audit (cargo deny)"], "2026-12-28T10:00:00Z", "h")];
        let start = Recheck { start: vec!["audit".into()], running: vec![] };

        // Main's audit passed this morning, before an advisory (named in the failure's log) broke it.
        let morning = run("audit", CiState::Passed, &[], "2026-12-28T05:41:00Z", "m");
        assert_eq!(recheck(&own, &own, &head, std::slice::from_ref(&morning), cutoff), start);
        // A failure naming no advisory: main passed it this morning, so it is the pull request's.
        assert!(recheck(&own, &[], &head, std::slice::from_ref(&morning), cutoff).is_empty());
        // Main's last run was in October: checked again whatever failed.
        let october = run("audit", CiState::Passed, &[], "2026-10-28T05:41:00Z", "m");
        assert_eq!(recheck(&own, &[], &head, std::slice::from_ref(&october), cutoff), start);
        // A run started since: wait for it.
        let going = [morning.clone(), run("audit", CiState::Queued, &[], "2026-12-28T10:05:00Z", "m")];
        let running = Recheck { start: vec![], running: vec!["audit".into()] };
        assert_eq!(recheck(&own, &own, &head, &going, cutoff), running);
        // That run passed: the failure is the pull request's own.
        let passed = [morning, run("audit", CiState::Passed, &[], "2026-12-28T10:05:00Z", "m")];
        assert!(recheck(&own, &own, &head, &passed, cutoff).is_empty());
        // Never ran on main: nothing to check again.
        assert!(recheck(&own, &own, &head, &[], cutoff).is_empty());
    }

    #[test]
    fn one_failure_the_base_passed_since_is_the_prs_own_with_no_recheck() {
        let cutoff = "2026-12-27T12:00:00Z";
        let own = vec!["audit: audit (cargo deny)".to_string(), "ci: test".to_string(), "ci: lint".to_string()];
        let head = [
            run("audit", CiState::Failed, &["audit (cargo deny)"], "2026-12-28T10:00:00Z", "h"),
            run("ci", CiState::Failed, &["lint", "test"], "2026-12-28T10:00:00Z", "h"),
        ];
        let base = [
            run("audit", CiState::Passed, &[], "2026-12-28T05:41:00Z", "m"),
            run("ci", CiState::Passed, &[], "2026-12-28T11:00:00Z", "q"),
        ];
        assert!(
            recheck(&own, &own, &head, &base, cutoff).is_empty(),
            "main passed its tests after the head failed them"
        );
        let stale = [base[0].clone(), run("ci", CiState::Passed, &[], "2026-12-28T09:00:00Z", "q")];
        assert_eq!(recheck(&own, &own, &head, &stale, cutoff).start, ["audit", "ci"], "each workflow once");
    }

    #[test]
    fn advisories_are_found_in_a_log() {
        let log = "error[vulnerability]: url: RUSTSEC-2026-0592 (also rustsec-2026-0592)\n   ID: GHSA-abcd-1234-ef56\n\
                   see CVE-2026-12345, not RUSTSEC-26-1 or CVE-2026";
        assert_eq!(advisories(log), ["RUSTSEC-2026-0592", "GHSA-ABCD-1234-EF56", "CVE-2026-12345"]);
    }

    #[test]
    fn fix_terms_lead_with_advisories_and_skip_short_names() {
        let checks = vec!["CI: audit (cargo deny)".to_string(), "CI: test".to_string()];
        assert_eq!(fix_terms(&checks, &["RUSTSEC-2026-0592".into()]), ["RUSTSEC-2026-0592", "audit (cargo deny)"]);
        assert!(mentions("Bump url to 2.5.9 for rustsec-2026-0592", "RUSTSEC-2026-0592"));
        assert!(!mentions("anything", ""));
    }

    fn file<'a>(path: &'a str, patch: Option<&'a str>) -> DiffFile<'a> {
        DiffFile { path, previous_path: None, status: "modified", patch }
    }

    #[test]
    fn the_diff_id_survives_a_rebase_but_not_a_change() {
        let before = [
            file("b.rs", Some("@@ -10,3 +10,4 @@ fn b\n a\n+b\n c")),
            file("a.toml", Some("@@ -1 +1 @@\n-x = 1\n+x = 2")),
        ];
        // The base moved: the hunks start lower, the files come in another order.
        let rebased = [
            file("a.toml", Some("@@ -3 +3 @@\n-x = 1\n+x = 2")),
            file("b.rs", Some("@@ -40,3 +40,4 @@ fn b\n a\n+b\n c")),
        ];
        assert_eq!(diff_id(&before), diff_id(&rebased));
        assert!(diff_id(&before).is_some());
        let changed = [file("a.toml", Some("@@ -3 +3 @@\n-x = 1\n+x = 3")), before[0].clone()];
        assert_ne!(diff_id(&before), diff_id(&changed));
        let more = [before[0].clone(), before[1].clone(), file("c.rs", Some("@@ -0,0 +1 @@\n+c"))];
        assert_ne!(diff_id(&before), diff_id(&more));
        assert_eq!(diff_id(&[file("logo.png", None)]), None, "a binary file can't be compared");
        assert_eq!(diff_id(&[]), None, "nor no files");
    }
}
