//! Keeping a pull request PDT didn't open moving once its base is fixed (PDT-641): `github.pr.update` brings it up to
//! date (Dependabot's with `@dependabot rebase`, others with the forge's update-branch), once per base fix; and
//! `github.pr.approval` records the user's approval with the pull request's own diff, so a later head whose own diff is
//! the same (only the base changed) keeps it. Both keep what they remember in the workflow's state, under PDT's own
//! keys, so it holds across the pull request's runs.

use super::forge_call::forge_call;
use super::repo_of::{RepoOf, check_repo, repo_for_step, templated};
use crate::routes::now_ms;
use crate::workflow::catalog::{BoxFut, Category, KindSpec, NodeKind, Outcome, StepCx, nonblank, parse, spec};
use crate::workflow::nodes::schedule::RESERVED_STATE;
use pdt_core::base_ci::{DiffFile, diff_id};
use pdt_core::outside_pr::DEPENDABOT;
use pdt_core::pr::PrState;
use pdt_forge::{ChangeFile, ChangeReview, ForgeError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

/// What Dependabot is asked in a comment to rebase its pull request.
pub const DEPENDABOT_REBASE: &str = "@dependabot rebase";

/// What "approval kept" says on the run.
pub const APPROVAL_KEPT: &str = "Approval kept: only the base changed";

/// How long an approval holds for a later head (30 days): one older is asked about again (PDT-697).
pub const APPROVAL_MAX_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// The newest review id in `reviews`: what an approval was recorded after.
fn newest_review(reviews: &[ChangeReview]) -> u64 {
    reviews.iter().map(|r| r.id).max().unwrap_or(0)
}

/// Whether `login` requested changes in one of `reviews` newer than review `after` (PDT-697: on the forge itself, not
/// through PDT, after the approval).
fn changes_requested_since(reviews: &[ChangeReview], login: &str, after: u64) -> bool {
    reviews.iter().any(|r| r.id > after && r.state == "changes_requested" && r.author.eq_ignore_ascii_case(login))
}

/// The user's login and the pull request's reviews, or none where the forge has no reviews or login.
fn reviews_of(f: &dyn pdt_forge::Forge, repo: &str, n: u32) -> Result<Option<(String, Vec<ChangeReview>)>, ForgeError> {
    let unsupported = |e: ForgeError| match e {
        ForgeError::Unsupported(_) => Ok(None),
        e => Err(e),
    };
    let login = match f.viewer_login() {
        Ok(l) => l,
        Err(e) => return unsupported(e),
    };
    match f.change_reviews(repo, n) {
        Ok(r) => Ok(Some((login, r))),
        Err(e) => unsupported(e),
    }
}

fn number(v: &Value) -> Result<u32, String> {
    let text = match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().trim_start_matches('#').to_string(),
        _ => String::new(),
    };
    text.parse().map_err(|_| format!("{text:?} is not a pull request number"))
}

fn check_number(v: &Value) -> Result<(), String> {
    match v {
        Value::String(s) if templated(s) => Ok(()),
        n => number(n).map(|_| ()),
    }
}

/// The workflow-state key for what `what` remembers of a pull request.
fn key(what: &str, repo: &str, number: u32) -> String {
    format!("{RESERVED_STATE}{what}.{}#{number}", repo.to_lowercase())
}

fn own_diff(files: &[ChangeFile]) -> Option<String> {
    let files: Vec<DiffFile<'_>> = files
        .iter()
        .map(|f| DiffFile {
            path: &f.path,
            previous_path: f.previous_path.as_deref(),
            status: &f.status,
            patch: f.patch.as_deref(),
        })
        .collect();
    diff_id(&files)
}

// ---- github.pr.update ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct PrUpdateConfig {
    /// The repository (`owner/name`, `{{trigger.repo}}`); the run's project's when left out.
    #[serde(default)]
    pub repo: Option<String>,
    /// The pull request's number (`{{trigger.number}}`).
    #[ts(type = "number | string")]
    pub number: Value,
    /// Only while its head is this commit (`{{trigger.headSha}}`): `moved` otherwise.
    #[serde(default)]
    pub head_sha: Option<String>,
    /// Who opened it (`{{trigger.author}}`): Dependabot's is asked to rebase.
    #[serde(default)]
    pub author: Option<String>,
    /// What it is updated for (the base's fixed commit, `{{steps.base_now.sha}}`): once per key, never again.
    #[serde(default)]
    pub key: Option<String>,
}

pub struct PrUpdate;

impl NodeKind for PrUpdate {
    fn needs_project(&self, config: &Value) -> bool {
        crate::workflow::catalog::repo_missing(config)
    }

    fn spec(&self) -> KindSpec {
        spec::<PrUpdateConfig, Value>(
            "github.pr.update",
            1,
            Category::Action,
            "Bring a pull request up to date",
            "Updates a pull request with its base branch: Dependabot's gets a `@dependabot rebase` comment, any other \
             the forge's update-branch (it merges the base in, where the repository allows it). Once per `key` (the \
             base's fix): asked before, it leaves by `already` and does nothing. `updated` once asked; `moved` when \
             its head isn't `headSha`; `gone` when it isn't open; `refused` (with `reason`) when the forge says no. \
             The forge unreachable or failing is an error (its retry, then `error`).",
            &[
                ("updated", "Asked to update"),
                ("already", "Asked before"),
                ("moved", "Pushed since"),
                ("gone", "Not open"),
                ("refused", "Refused"),
            ],
            false,
        )
    }

    fn outward(&self, _config: &Value) -> bool {
        true
    }

    /// Asked once per key: a second run finds it asked.
    fn rerun_safe(&self, _input: &Value) -> bool {
        true
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: PrUpdateConfig = parse(config)?;
        check_repo(&c.repo)?;
        check_number(&c.number)
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: PrUpdateConfig = parse(&input)?;
            let n = number(&c.number)?;
            let dependabot = nonblank(&c.author).is_some_and(|a| a.eq_ignore_ascii_case(DEPENDABOT));
            if cx.dry_run {
                let how = if dependabot { "comment @dependabot rebase on" } else { "update the branch of" };
                return Ok(Outcome::would("updated", format!("{how} #{n}")));
            }
            let RepoOf { repo, forge, .. } = repo_for_step(cx, &c.repo).await?;
            let r = repo.clone();
            let pr = forge_call(&forge, move |f| f.change_request_number(&r, n)).await?;
            let Some(pr) = pr.filter(|p| p.state == PrState::Open) else {
                return Ok(Outcome::next("gone", json!({"quiet": true})));
            };
            let head = nonblank(&c.head_sha).map(String::from);
            if head.as_deref().is_some_and(|h| h != pr.head_sha) {
                return Ok(Outcome::next("moved", json!({"headSha": pr.head_sha, "quiet": true})));
            }
            let state_key = key("update", &repo, n);
            let fix = nonblank(&c.key).unwrap_or(&pr.base_branch).to_string();
            let store = &cx.st.store;
            let state = store.workflow_state(&cx.workflow.id).await.map_err(crate::workflow::err)?;
            if state.get(&state_key).and_then(Value::as_str) == Some(fix.as_str()) {
                return Ok(Outcome::next("already", json!({"key": fix, "quiet": true})));
            }
            let r = repo.clone();
            // Only the forge saying no is `refused`: GitHub down or a 5xx is an error, so the node's retry and its
            // `error` edge apply (PDT-776).
            let asked = forge_call(&forge, move |f| {
                let asked = if dependabot {
                    f.comment_change_request(&r, n, DEPENDABOT_REBASE).map(|url| ("rebase", Some(url)))
                } else {
                    f.update_change_request_branch(&r, n, head.as_deref()).map(|()| ("update-branch", None))
                };
                match asked {
                    Err(ForgeError::Refused(reason)) => Ok(Err(reason)),
                    other => other.map(Ok),
                }
            })
            .await?;
            match asked {
                Ok((how, url)) => {
                    store
                        .set_workflow_state(&cx.workflow.id, &state_key, &json!(fix), false, now_ms())
                        .await
                        .map_err(crate::workflow::err)?;
                    Ok(Outcome::next("updated", json!({"how": how, "commentUrl": url, "key": fix})))
                }
                Err(reason) => Ok(Outcome::next("refused", json!({"reason": reason}))),
            }
        })
    }
}

// ---- github.pr.approval ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct PrApprovalConfig {
    /// The repository (`owner/name`, `{{trigger.repo}}`); the run's project's when left out.
    #[serde(default)]
    pub repo: Option<String>,
    /// The pull request's number (`{{trigger.number}}`).
    #[ts(type = "number | string")]
    pub number: Value,
    /// Its head (`{{trigger.headSha}}`): the one approved, or the one to check.
    pub head_sha: String,
    /// `record` (the user approved this head), `forget` (they decided otherwise since, or it was closed) or `check`
    /// (does an approval hold for it: not after 30 days, nor after the user requested changes on the forge).
    pub action: String,
}

pub struct PrApproval;

impl NodeKind for PrApproval {
    fn needs_project(&self, config: &Value) -> bool {
        crate::workflow::catalog::repo_missing(config)
    }

    fn spec(&self) -> KindSpec {
        spec::<PrApprovalConfig, Value>(
            "github.pr.approval",
            1,
            Category::Action,
            "The user's approval of a pull request",
            "`record`: remembers that the user approved the pull request at `headSha` into its base branch then, \
             with an id of its own diff (against its merge base, as git's patch-id: line numbers left out); a pull \
             request whose head is no longer `headSha` (pushed since) records nothing and leaves by `moved`. \
             `forget`: the user decided otherwise since (Request changes, Close): the approval is gone. `check`: \
             whether an approval holds for `headSha`: `kept` when it is the head approved, or its own diff is the one \
             approved (only the base changed, as after a rebase; output `note`), with `base` the branch it was \
             approved into; `changed` when its diff changed or it now targets another base branch (`retargeted`); \
             `none` when there is none. \
             An approval older than 30 days, or one the user has since requested changes on in a review on the forge \
             itself, is forgotten: `none`. A diff with a file the forge shows no patch for (binary, too large) never carries an approval.",
            &[
                ("out", "Recorded or forgotten"),
                ("moved", "Pushed since"),
                ("kept", "Approval holds"),
                ("changed", "Diff or base changed"),
                ("none", "Not approved"),
            ],
            false,
        )
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: PrApprovalConfig = parse(config)?;
        check_repo(&c.repo)?;
        if !["record", "check", "forget"].contains(&c.action.trim()) {
            return Err(format!("action {:?} is not record, check or forget", c.action));
        }
        if c.head_sha.trim().is_empty() {
            return Err("headSha is empty ({{trigger.headSha}})".into());
        }
        check_number(&c.number)
    }

    fn rerun_safe(&self, _input: &Value) -> bool {
        true
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: PrApprovalConfig = parse(&input)?;
            let n = number(&c.number)?;
            let head = c.head_sha.trim().to_string();
            let action = c.action.trim();
            if cx.dry_run {
                return Ok(match action {
                    "record" => Outcome::would("out", format!("remember the approval of #{n} at {head}")),
                    "forget" => Outcome::would("out", format!("forget any approval of #{n}")),
                    _ => {
                        Outcome::next("none", json!({"would": format!("check for an approval of #{n}"), "quiet": true}))
                    }
                });
            }
            let store = &cx.st.store;
            let RepoOf { repo, forge, .. } = repo_for_step(cx, &c.repo).await?;
            let state_key = key("approval", &repo, n);
            let set = async |value: &Value| {
                store
                    .set_workflow_state(&cx.workflow.id, &state_key, value, false, now_ms())
                    .await
                    .map_err(crate::workflow::err)
            };
            if action == "forget" {
                set(&Value::Null).await?;
                return Ok(Outcome::next("out", json!({"forgotten": true, "quiet": true})));
            }
            let state = store.workflow_state(&cx.workflow.id).await.map_err(crate::workflow::err)?;
            let approved = state.get(&state_key).cloned().filter(|a| !a.is_null());
            let record = action == "record";
            let Some(approved) = approved.filter(|_| !record) else {
                if !record {
                    return Ok(Outcome::next("none", json!({"quiet": true})));
                }
                return record_approval(&forge, &repo, n, &head, set).await;
            };
            // An approval too old to hold is asked about again (PDT-697).
            let at = approved["at"].as_i64().unwrap_or(0);
            if now_ms().saturating_sub(at) > APPROVAL_MAX_AGE_MS {
                set(&Value::Null).await?;
                return Ok(Outcome::next("none", json!({"expired": true, "approvedAt": at, "quiet": true})));
            }
            let approved_head = approved["headSha"].as_str().unwrap_or_default().to_string();
            // The files are the head's at the time they are read: only while it is still the head approved (read
            // before and after them) are they the approved diff.
            let (r, h) = (repo.clone(), head.clone());
            let read = forge_call(&forge, move |f| {
                // Changes requested on the forge itself since the approval take it back (PDT-697).
                let reviews = reviews_of(f, &r, n)?;
                let before = head_and_base(f, &r, n)?;
                // A list cut off (more files than the forge lists) is no diff: no approval is kept over it (PDT-696).
                let files = f.change_request_files_whole(&r, n)?;
                let after = head_and_base(f, &r, n)?;
                let same = before == after && before.0 == h;
                Ok((reviews, after.1, same.then(|| files.and_then(|f| own_diff(&f)))))
            })
            .await?;
            let (reviews, base, diff) = read;
            let mark = approved["reviewsSeen"].as_u64().unwrap_or(0);
            if let Some((login, reviews)) = reviews
                && changes_requested_since(&reviews, &login, mark)
            {
                set(&Value::Null).await?;
                return Ok(Outcome::next("none", json!({"changesRequested": true, "quiet": true})));
            }
            // Retargeted since (an edit, not a push): its diff is against a branch the user never approved it into
            // (PDT-775). An approval from before bases were recorded holds for none.
            let approved_base = approved["base"].as_str().unwrap_or_default();
            if approved_base != base {
                let out = json!({"approvedHead": approved_head, "headSha": head, "approvedBase": approved_base,
                                 "base": base, "retargeted": true});
                return Ok(Outcome::next("changed", out));
            }
            if approved_head == head {
                return Ok(Outcome::next(
                    "kept",
                    json!({"note": "Approved at this head", "headSha": head, "base": base}),
                ));
            }
            match (approved["diff"].as_str(), diff.flatten()) {
                (Some(a), Some(b)) if a == b => Ok(Outcome::next(
                    "kept",
                    json!({"note": APPROVAL_KEPT, "approvedHead": approved_head, "headSha": head, "base": base}),
                )),
                _ => Ok(Outcome::next("changed", json!({"approvedHead": approved_head, "headSha": head}))),
            }
        })
    }
}

/// A pull request's head and base branch now (both empty when the forge has none).
fn head_and_base(f: &dyn pdt_forge::Forge, repo: &str, n: u32) -> Result<(String, String), ForgeError> {
    Ok(f.change_request_number(repo, n)?.map(|p| (p.head_sha, p.base_branch)).unwrap_or_default())
}

/// Records the user's approval of #`n` at `head` into its base branch then, with its own diff and the newest review
/// then (changes requested in a later one take it back); `moved` when the head is no longer `head`.
async fn record_approval(
    forge: &std::sync::Arc<dyn pdt_forge::Forge>,
    repo: &str,
    n: u32,
    head: &str,
    set: impl AsyncFnOnce(&Value) -> Result<bool, String>,
) -> Result<Outcome, String> {
    let (r, h) = (repo.to_string(), head.to_string());
    let read = forge_call(forge, move |f| {
        let before = head_and_base(f, &r, n)?;
        let files = f.change_request_files_whole(&r, n)?;
        let reviews = reviews_of(f, &r, n)?;
        let after = head_and_base(f, &r, n)?;
        let seen = reviews.map(|(_, r)| newest_review(&r)).unwrap_or(0);
        // The base the user saw it into: one retargeted while it was read is `changed` at the next check.
        Ok((before.0 == h && after.0 == h).then(|| (files.and_then(|f| own_diff(&f)), seen, before.1)).ok_or(after.0))
    })
    .await?;
    let (diff, seen, base) = match read {
        Ok(read) => read,
        Err(now) => return Ok(Outcome::next("moved", json!({"headSha": now, "quiet": true}))),
    };
    set(&json!({"headSha": head, "base": base, "diff": diff, "at": now_ms(), "reviewsSeen": seen})).await?;
    Ok(Outcome::next("out", json!({"headSha": head, "base": base, "diff": diff, "quiet": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configs_are_checked() {
        let pr = json!({"repo": "{{trigger.repo}}", "number": "{{trigger.number}}"});
        assert!(PrUpdate.check(&pr).is_ok());
        assert!(PrUpdate.check(&json!({"repo": "nope", "number": 3})).is_err());
        let a = |action: &str| json!({"number": 3, "headSha": "{{trigger.headSha}}", "action": action});
        assert!(PrApproval.check(&a("record")).is_ok());
        assert!(PrApproval.check(&a("check")).is_ok());
        assert!(PrApproval.check(&a("forget")).is_ok());
        assert!(PrApproval.check(&a("drop")).unwrap_err().contains("record, check or forget"));
        assert_eq!(key("approval", "O/R", 7), "_pdt.approval.o/r#7");
    }

    #[test]
    fn only_the_users_changes_requested_after_the_approval_take_it_back() {
        let r = |id: u64, author: &str, state: &str| ChangeReview {
            id,
            author: author.into(),
            is_bot: false,
            state: state.into(),
            body: String::new(),
            url: String::new(),
            collaborator: true,
        };
        let reviews = [r(3, "Me", "changes_requested"), r(5, "them", "changes_requested"), r(6, "me", "commented")];
        assert_eq!(newest_review(&reviews), 6);
        assert!(changes_requested_since(&reviews, "me", 2), "any case");
        assert!(!changes_requested_since(&reviews, "me", 3), "from before the approval");
        assert!(!changes_requested_since(&[], "me", 0));
    }
}
