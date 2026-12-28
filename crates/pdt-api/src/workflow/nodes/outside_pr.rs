//! Pull requests PDT didn't open (PDT-269), through the GitHub forge (the run's project's, else GitHub's account, as
//! the issue actions): `github.pr.ticket` (the external ticket that is the pull request's home in PDT),
//! `github.pr.merge` (set it to merge: auto-merge or the merge queue), `github.pr.review` (submit a review) and
//! `github.pr.close`. None of them touches the contributor's branch. A ticket links a pull request as `owner/name#12`,
//! as an issue ([`pdt_core::github_issue`]: they share numbers); linking is the dedupe.

use crate::routes::{AppState, now_ms};
use crate::workflow::catalog::{
    BoxFut, Category, KindSpec, NodeKind, Outcome, StepCx, nonblank, parse, setup_error, spec,
};
use pdt_core::forge::ForgeKind;
use pdt_core::github_issue::{GITHUB, issue_key, repo_id, valid_repo};
use pdt_core::issue_link::LinkOrigin;
use pdt_core::pr::{Mergeable, PrState};
use pdt_core::ticket::{Actor, NewTicket};
use pdt_core::workflow::doc::WorkflowDoc;
use pdt_core::workflow::dry::is_stand_in;
use pdt_core::workflow::validate::{Issue, Severity};
use pdt_forge::{Forge, ForgeError, ReviewVerdict};
use pdt_store::StoredExternalLink;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use ts_rs::TS;

/// Runs a call on GitHub off the async threads: the run's project's forge when it is on GitHub, else GitHub's account.
async fn gh<T: Send + 'static>(
    cx: &StepCx<'_>,
    f: impl FnOnce(&dyn Forge) -> Result<T, ForgeError> + Send + 'static,
) -> Result<T, String> {
    let api: Arc<dyn Forge> = crate::forge::forge_for(cx.st, &ForgeKind::GITHUB, cx.run.project_id.as_deref()).await?;
    super::forge_call::forge_call(&api, f).await
}

fn templated(s: &str) -> bool {
    s.contains("{{")
}

/// A pull request's repository and number as a config names them (`{{trigger.repo}}`, `{{trigger.number}}`).
struct PrRef<'a> {
    repo: &'a str,
    number: &'a Value,
}

impl PrRef<'_> {
    /// Checks what isn't a reference yet.
    fn check(&self) -> Result<(), String> {
        let repo = self.repo.trim();
        if repo.is_empty() {
            return Err("repo is empty: name the repository (owner/name)".into());
        }
        if !templated(repo) && valid_repo(repo).is_none() {
            return Err(format!("{repo:?} is not owner/name"));
        }
        match self.number {
            Value::String(s) if templated(s) => Ok(()),
            _ => self.number().map(|_| ()),
        }
    }

    fn number(&self) -> Result<u32, String> {
        let text = match self.number {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().trim_start_matches('#').to_string(),
            _ => String::new(),
        };
        text.parse().map_err(|_| format!("{text:?} is not a pull request number"))
    }

    /// The repository and number, filled in.
    fn resolved(&self) -> Result<(String, u32), String> {
        let repo = self.repo.trim();
        valid_repo(repo).ok_or_else(|| format!("{repo:?} is not owner/name"))?;
        Ok((repo.to_string(), self.number()?))
    }
}

/// The configs that name a pull request.
macro_rules! names_a_pr {
    ($($t:ty),*) => {$(
        impl $t {
            fn pr(&self) -> PrRef<'_> {
                PrRef { repo: &self.repo, number: &self.number }
            }
        }
    )*};
}
names_a_pr!(PrTicketConfig, PrMergeConfig, PrReviewConfig, PrCloseConfig, PrLabelConfig);

// ---- github.pr.ticket ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct PrTicketConfig {
    /// The repository (`owner/name`, `{{trigger.repo}}`).
    pub repo: String,
    /// The pull request's number (`{{trigger.number}}`).
    #[ts(type = "number | string")]
    pub number: Value,
    /// The PDT project the ticket goes in (`{{trigger.projectId}}`).
    pub project: String,
    /// The pull request's title (`{{trigger.title}}`), its link and author, and its text: the new ticket's.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub body: String,
    /// Make the ticket when there is none (else leave by `none`).
    #[serde(default = "yes")]
    pub create: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PrTicketOutput {
    pub ticket_id: String,
    pub ticket_key: String,
    /// `owner/name#12`.
    pub pr: String,
    /// The ticket's stage.
    pub stage: pdt_core::ticket::TicketStage,
    /// It is Done or Won't do.
    pub closed: bool,
}

/// The new ticket's description: the pull request's text, then who opened it where.
fn pr_description(c: &PrTicketConfig, key: &str) -> String {
    let at = if c.url.trim().is_empty() { key } else { c.url.trim() };
    let from = match c.author.trim() {
        "" => format!("Pull request {at}"),
        a => format!("Pull request by @{a}: {at}"),
    };
    let body = c.body.trim();
    let text = if body.is_empty() { from } else { format!("{body}\n\n---\n{from}") };
    text.chars().take(pdt_core::ticket::MAX_DESCRIPTION).collect()
}

pub struct PrTicket;

impl NodeKind for PrTicket {
    fn spec(&self) -> KindSpec {
        spec::<PrTicketConfig, PrTicketOutput>(
            "github.pr.ticket",
            1,
            Category::Action,
            "The pull request's ticket",
            "Finds the ticket linked to a GitHub pull request (`exists`), or makes one (`created`): an external \
             Draft in `project` with the pull request's title, text, author and link, linked to it, so it is never \
             made twice. Without `create`, a pull request with no ticket leaves by `none`. Output: `ticketId`, \
             `ticketKey`, `pr` (owner/name#12), `stage` and `closed` (Done or Won't do).",
            &[("created", "Made"), ("exists", "Already a ticket"), ("none", "No ticket")],
            false,
        )
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: PrTicketConfig = parse(config)?;
        if c.project.trim().is_empty() {
            return Err("project is empty: name the PDT project ({{trigger.projectId}})".into());
        }
        c.pr().check()
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: PrTicketConfig = parse(&input)?;
            let (repo, number) = c.pr().resolved()?;
            let key = issue_key(&repo, u64::from(number));
            if cx.dry_run {
                // Later steps name the ticket: a dry run's is blank.
                let would = format!("find or make the ticket of {key}");
                return Ok(Outcome::next(
                    "created",
                    json!({"would": would, "ticketId": "", "ticketKey": "", "pr": key, "closed": false}),
                ));
            }
            let store = &cx.st.store;
            let output = |t: &pdt_core::ticket::TicketSummary| PrTicketOutput {
                ticket_id: t.id.clone(),
                ticket_key: t.key.clone(),
                pr: key.clone(),
                stage: t.stage,
                closed: t.stage.is_closed(),
            };
            let linked =
                store.ticket_for_external(GITHUB, &repo_id(&repo), &key).await.map_err(crate::workflow::err)?;
            if let Some(id) = linked {
                let t =
                    store.get_ticket_summary(&id).await.map_err(crate::workflow::err)?.ok_or("the ticket is gone")?;
                return Ok(Outcome::next("exists", output(&t)));
            }
            if !c.create {
                return Ok(Outcome::Next { port: "none".into(), output: json!({"pr": key, "quiet": true}) });
            }
            let project = c.project.trim();
            if project.is_empty() {
                return Err("project is empty: the pull request's repository is no PDT project's".into());
            }
            let title: String = match c.title.trim() {
                "" => key.clone(),
                t => t.chars().take(pdt_core::ticket::MAX_TITLE).collect(),
            };
            let new = NewTicket { title, description: Some(pr_description(&c, &key)), ..Default::default() };
            let valid = new.validate().map_err(crate::workflow::err)?;
            let url = match c.url.trim() {
                "" => format!("https://github.com/{repo}/pull/{number}"),
                u => u.to_string(),
            };
            let link = StoredExternalLink::new("", GITHUB, repo_id(&repo), &key, url, LinkOrigin::Imported);
            let id = uuid::Uuid::now_v7().to_string();
            match store.create_linked_ticket(&id, project, &valid, &link, Actor::System, now_ms()).await {
                Ok(Ok(t)) => {
                    crate::untrusted::record_run_on_ticket(cx.st, cx.run, &t.summary.id).await;
                    Ok(Outcome::next("created", output(&t.summary)))
                }
                Ok(Err(other)) => {
                    let t = store.get_ticket_summary(&other).await.map_err(crate::workflow::err)?.ok_or("gone")?;
                    Ok(Outcome::next("exists", output(&t)))
                }
                Err(e) => Err(e.to_string()),
            }
        })
    }

    /// A second run would find the first one's ticket.
    fn rerun_safe(&self, _input: &Value) -> bool {
        true
    }
}

// ---- github.pr.merge ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct PrMergeConfig {
    /// The repository (`owner/name`, `{{trigger.repo}}`).
    pub repo: String,
    /// The pull request's number (`{{trigger.number}}`).
    #[ts(type = "number | string")]
    pub number: Value,
    /// Merge only while its head is this commit (`{{trigger.headSha}}`: the one reviewed and approved). A push since
    /// leaves by `refused` with `code` `head_moved`, and GitHub is told the commit too, so one in between is refused.
    #[serde(default)]
    pub head_sha: Option<String>,
    /// Merge only while it targets this base branch (the one it was approved into: `{{steps.approval.base}}`). One
    /// retargeted since leaves by `refused` with `code` `retargeted`.
    #[serde(default)]
    pub base: Option<String>,
}

pub struct PrMerge;

impl NodeKind for PrMerge {
    fn spec(&self) -> KindSpec {
        spec::<PrMergeConfig, Value>(
            "github.pr.merge",
            1,
            Category::Action,
            "Merge a GitHub pull request",
            "Sets a pull request PDT didn't open to merge, as Merge does for an attempt's: auto-merge (GitHub holds it \
             until the base branch's required checks pass) or the merge queue, with the strategy the repository \
             allows (`queued`), or merged at once when GitHub can (`merged`). With `headSha`, only while its head is \
             that commit (the one approved): `refused` with `code` `head_moved` otherwise; with `base`, only while it \
             targets that branch: `refused` with `code` `retargeted` otherwise. It never pushes to the \
             pull request's branch: one that is closed, a draft or in conflict with its base leaves by `refused` with \
             `code` and `reason`, as does a merge GitHub refuses.",
            &[("queued", "Set to merge"), ("merged", "Merged"), ("refused", "Refused")],
            false,
        )
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        parse::<PrMergeConfig>(config)?.pr().check()
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: PrMergeConfig = parse(&input)?;
            let (repo, number) = c.pr().resolved()?;
            if cx.dry_run {
                return Ok(Outcome::would("queued", format!("merge {repo}#{number}")));
            }
            let refused = |code: &str, reason: String| {
                Ok(Outcome::next("refused", json!({"code": code, "reason": reason, "repo": repo, "number": number})))
            };
            let r = repo.clone();
            let Some(pr) = gh(cx, move |f| f.change_request_number(&r, number)).await? else {
                return refused("missing", format!("GitHub has no pull request {repo}#{number}"));
            };
            match pr.state {
                PrState::Merged => {
                    return Ok(Outcome::next("merged", json!({"already": true, "url": pr.url})));
                }
                PrState::Closed => return refused("closed", format!("{repo}#{number} is closed")),
                PrState::Open => {}
            }
            if pr.draft {
                return refused("draft", format!("{repo}#{number} is a draft"));
            }
            if pr.mergeable == Mergeable::Conflicting {
                return refused(
                    "conflict",
                    format!("{repo}#{number} conflicts with {}: its author has to resolve it", pr.base_branch),
                );
            }
            let head = nonblank(&c.head_sha).map(String::from);
            if let Some(h) = head.as_deref().filter(|h| *h != pr.head_sha) {
                return refused(
                    "head_moved",
                    format!("{repo}#{number} was pushed to since {h} was approved: its head is {}", pr.head_sha),
                );
            }
            // Its base changed by an edit (no push): the user approved it into another branch (PDT-775).
            if let Some(b) = nonblank(&c.base).filter(|b| *b != pr.base_branch) {
                return refused(
                    "retargeted",
                    format!(
                        "{repo}#{number} was approved into {b} but now targets {}: approve it again to merge it there",
                        pr.base_branch
                    ),
                );
            }
            if pr.auto_merge || pr.in_merge_queue {
                return Ok(Outcome::next("queued", json!({"already": true, "url": pr.url})));
            }
            let (r, base) = (repo.clone(), pr.base_branch.clone());
            let merged = gh(cx, move |f| {
                let strategy = f.merge_settings(&r, &base)?.strategy();
                f.merge_head(&r, number, strategy, head.as_deref())?;
                Ok(f.change_request_number(&r, number)?.is_some_and(|p| p.state == PrState::Merged))
            })
            .await;
            match merged {
                Ok(true) => Ok(Outcome::next("merged", json!({"url": pr.url}))),
                Ok(false) => Ok(Outcome::next("queued", json!({"url": pr.url}))),
                Err(e) => refused("forge", e),
            }
        })
    }
}

// ---- github.pr.review ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct PrReviewConfig {
    /// The repository (`owner/name`, `{{trigger.repo}}`).
    pub repo: String,
    /// The pull request's number (`{{trigger.number}}`).
    #[ts(type = "number | string")]
    pub number: Value,
    /// `request_changes` (the default), `comment` or `approve`.
    #[serde(default)]
    pub verdict: Option<String>,
    /// Markdown (e.g. the user's note with their choice: `{{steps.ask.text}}`).
    #[serde(default)]
    #[schemars(extend("x-format" = "markdown"))]
    pub body: Option<String>,
    /// The text when `body` comes to nothing (e.g. the user's note, else the review: `{{steps.review.summary}}`).
    #[serde(default)]
    #[schemars(extend("x-format" = "markdown"))]
    pub fallback: Option<String>,
}

fn verdict_of(v: &Option<String>) -> Result<ReviewVerdict, String> {
    match nonblank(v) {
        None => Ok(ReviewVerdict::RequestChanges),
        Some(t) => ReviewVerdict::parse(t)
            .ok_or_else(|| format!("{t:?} is not a verdict: request_changes, comment or approve")),
    }
}

pub struct PrReview;

impl NodeKind for PrReview {
    fn spec(&self) -> KindSpec {
        spec::<PrReviewConfig, Value>(
            "github.pr.review",
            1,
            Category::Action,
            "Review a GitHub pull request",
            "Submits a review of a pull request as PDT's GitHub login: `request_changes` (the default), `comment` or \
             `approve`, with `body` (or `fallback` when it comes to nothing). Its URL is `{{steps.<id>.url}}`.",
            &[("out", "Then")],
            false,
        )
    }

    fn outward(&self, _config: &Value) -> bool {
        true
    }

    /// Submitted twice, it shows twice.
    fn rerun_safe(&self, _input: &Value) -> bool {
        false
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: PrReviewConfig = parse(config)?;
        if c.verdict.as_deref().is_some_and(|v| !templated(v)) {
            verdict_of(&c.verdict)?;
        }
        if nonblank(&c.body).is_none() && nonblank(&c.fallback).is_none() {
            return Err("body is empty".into());
        }
        c.pr().check()
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: PrReviewConfig = parse(&input)?;
            let (repo, number) = c.pr().resolved()?;
            let verdict = verdict_of(&c.verdict)?;
            let body = nonblank(&c.body).or(nonblank(&c.fallback)).ok_or("the review has no text")?.to_string();
            if cx.dry_run {
                return Ok(Outcome::would("out", format!("review {repo}#{number} ({}): {body}", verdict.as_str())));
            }
            let (r, text) = (repo.clone(), body.clone());
            let url = gh(cx, move |f| f.review_change_request(&r, number, verdict, &text)).await?;
            Ok(Outcome::next("out", json!({"url": url, "verdict": verdict.as_str(), "body": body})))
        })
    }
}

// ---- github.pr.close ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct PrCloseConfig {
    /// The repository (`owner/name`, `{{trigger.repo}}`).
    pub repo: String,
    /// The pull request's number (`{{trigger.number}}`).
    #[ts(type = "number | string")]
    pub number: Value,
    /// A comment to add first (Markdown).
    #[serde(default)]
    #[schemars(extend("x-format" = "markdown"))]
    pub comment: Option<String>,
}

pub struct PrClose;

impl NodeKind for PrClose {
    fn spec(&self) -> KindSpec {
        spec::<PrCloseConfig, Value>(
            "github.pr.close",
            1,
            Category::Action,
            "Close a GitHub pull request",
            "Closes a pull request without merging it, adding `comment` first. One already closed or merged counts as \
             done: nothing is changed.",
            &[("out", "Then")],
            false,
        )
    }

    fn outward(&self, _config: &Value) -> bool {
        true
    }

    /// A comment added before it was cut short would be added again.
    fn rerun_safe(&self, _input: &Value) -> bool {
        false
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        parse::<PrCloseConfig>(config)?.pr().check()
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: PrCloseConfig = parse(&input)?;
            let (repo, number) = c.pr().resolved()?;
            let comment = nonblank(&c.comment).map(String::from);
            if cx.dry_run {
                let mut would = format!("close {repo}#{number}");
                if let Some(t) = &comment {
                    would.push_str(&format!(", commenting: {t}"));
                }
                return Ok(Outcome::would("out", would));
            }
            let r = repo.clone();
            let open = gh(cx, move |f| f.change_request_number(&r, number)).await?.filter(|p| p.state == PrState::Open);
            if open.is_none() {
                return Ok(Outcome::next("out", json!({"alreadyClosed": true, "quiet": true})));
            }
            let r = repo.clone();
            let url = gh(cx, move |f| {
                let url = match comment {
                    Some(body) => Some(f.comment_change_request(&r, number, &body)?),
                    None => None,
                };
                f.close_change_request(&r, number)?;
                Ok(url)
            })
            .await?;
            Ok(Outcome::next("out", json!({"pr": issue_key(&repo, u64::from(number)), "commentUrl": url})))
        })
    }
}

// ---- github.pr.label ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct PrLabelConfig {
    /// The repository (`owner/name`, `{{trigger.repo}}`).
    pub repo: String,
    /// The pull request's number (`{{trigger.number}}`).
    #[ts(type = "number | string")]
    pub number: Value,
    /// The labels to add: a list, or text with commas (`{{steps.review.data.labels}}`).
    #[serde(default)]
    #[ts(type = "Array<string> | string | null")]
    pub labels: Value,
    /// Only these may be added (others are left out, as `dropped`): a list, or text with commas. Empty: any.
    #[serde(default)]
    #[ts(type = "Array<string> | string | null")]
    pub allowed: Value,
    /// The labels to add when `labels` comes to none (after `allowed`).
    #[serde(default)]
    #[ts(type = "Array<string> | string | null")]
    pub fallback: Value,
    /// Labels it is known to have (`{{trigger.labels}}`), besides those GitHub says it has now: left out, as adding
    /// one again starts nothing.
    #[serde(default)]
    #[ts(type = "Array<string> | string | null")]
    pub has: Value,
    /// The output of this step's last visit in the run (`{{steps.<this node>}}`): when every label is on already,
    /// those it added keep its `at` (as `kept`), so a CI run from before them still doesn't count (PDT-914).
    #[serde(default)]
    #[ts(type = "unknown")]
    pub previous: Value,
}

/// How far `at` is set back, for a clock a little ahead of the forge's.
const CLOCK_SLACK_MS: i64 = 60_000;

/// A label list as a config gives it: a list, or text with commas; blanks and repeats dropped.
fn label_list(v: &Value) -> Vec<String> {
    let items: Vec<String> = match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        Value::String(s) => s.split([',', '\n']).map(String::from).collect(),
        _ => vec![],
    };
    let mut out: Vec<String> = vec![];
    for l in items.iter().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.contains("{{")) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(l)) {
            out.push(l.to_string());
        }
    }
    out
}

/// The labels to add, and those `allowed` leaves out.
fn labels_to_add(c: &PrLabelConfig) -> (Vec<String>, Vec<String>) {
    let allowed = label_list(&c.allowed);
    let ok = |l: &String| allowed.is_empty() || allowed.iter().any(|a| a.eq_ignore_ascii_case(l));
    let (mut add, dropped): (Vec<String>, Vec<String>) = label_list(&c.labels).into_iter().partition(ok);
    if add.is_empty() {
        add = label_list(&c.fallback).into_iter().filter(ok).collect();
    }
    (add, dropped)
}

pub struct PrLabel;

const PR_LABEL: &str = "github.pr.label";

/// The code of [`label_issues`]' warnings.
pub const UNKNOWN_LABEL: &str = "unknown_label";

impl NodeKind for PrLabel {
    fn spec(&self) -> KindSpec {
        spec::<PrLabelConfig, Value>(
            PR_LABEL,
            1,
            Category::Action,
            "Label a GitHub pull request",
            "Adds labels to a pull request, keeping those it has (a label can turn on more CI, such as `windows`). \
             With `allowed`, only those: the rest are left out (`dropped`). When `labels` comes to none, `fallback`'s \
             are added. Those it has already (GitHub's, and `has`) aren't added again (`already`). Output: `added`, \
             `dropped`, `already`, `names` (those added or kept, as text), and `at` (ms, a minute early for clocks apart) \
             when one was new, to tell CI runs since. Run again after it saved what it adds (a retry, a restart), it \
             keeps that `at`, and puts back any of them taken off since. With `previous` (its last visit's output), \
             labels that visit added and still on keep its `at` (`kept`). A label the repository doesn't have is never made: \
             nothing is added and the step fails, naming it.",
            &[("out", "Then")],
            false,
        )
    }

    fn outward(&self, _config: &Value) -> bool {
        true
    }

    /// A label added twice is there once.
    fn rerun_safe(&self, _input: &Value) -> bool {
        true
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        parse::<PrLabelConfig>(config)?.pr().check()
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: PrLabelConfig = parse(&input)?;
            let (repo, number) = c.pr().resolved()?;
            let (add, dropped) = labels_to_add(&c);
            if cx.dry_run {
                // A label the repository lacks stops the real step after the user approved (PDT-970): said now.
                // GitHub not answering leaves it to the real run.
                let check: Vec<String> = add.iter().filter(|l| !is_stand_in(l)).cloned().collect();
                let r = repo.clone();
                if let Ok(Some(m)) = gh(cx, move |f| refusal(f, &r, &check)).await {
                    return Err(setup_error(format!("would refuse: {m}")));
                }
                let would = format!("label {repo}#{number}: {}", add.join(", "));
                return Ok(Outcome::next("out", json!({"would": would, "added": add, "dropped": dropped})));
            }
            // A step run again (a retry, or a restart) after its first attempt saved what it adds: GitHub may have
            // applied them already, so that attempt's `at` and `already` stand, or the head's CI from before the labels
            // would count for them (PDT-852).
            let first: Option<LabelProgress> = serde_json::from_value(cx.step.output.clone()).ok();
            // GitHub's labels now: those it has already, as adding one again starts no CI, so nothing would come
            // after `at`. Only when GitHub can't be read, those the run started with (`has`).
            let r = repo.clone();
            let now = match gh(cx, move |f| f.issue(&r, u64::from(number))).await {
                Ok(Some(i)) => Some(i.issue.labels),
                Ok(None) | Err(_) => None,
            };
            let on = |labels: &[String], l: &String| labels.iter().any(|h| h.eq_ignore_ascii_case(l));
            let mut p = match first {
                Some(p) => p,
                None => {
                    let has = now.clone().unwrap_or_else(|| label_list(&c.has));
                    let (already, add): (Vec<String>, Vec<String>) = add.into_iter().partition(|l| on(&has, l));
                    // One the repository lacks would be made, and CI that runs on it would skip its jobs (PDT-916):
                    // the template is wrong, so no retry. Those it has go on as it spells them.
                    let (r, l) = (repo.clone(), add);
                    let add = gh(cx, move |f| match f.known_labels(&r, &l) {
                        Err(ForgeError::Refused(m)) => Ok(Err(m)),
                        other => other.map(Ok),
                    })
                    .await?
                    .map_err(setup_error)?;
                    if add.is_empty() {
                        let mut out = json!({"added": add, "dropped": dropped, "already": already});
                        if let Some((at, kept)) = carried(&c.previous, &already) {
                            out["at"] = json!(at);
                            out["names"] = json!(kept.join(", "));
                            out["kept"] = json!(kept);
                        }
                        return Ok(Outcome::next("out", out));
                    }
                    LabelProgress { added: add, already, at: 0 }
                }
            };
            // Each one not on it now goes on: one the first attempt didn't get to, or one removed since.
            let missing: Vec<String> = match &now {
                Some(now) => p.added.iter().chain(&p.already).filter(|l| !on(now, l)).cloned().collect(),
                None => p.added.clone(),
            };
            // A fresh `at` unless one of its labels may have gone on already: then the first attempt's.
            let none_on = now.is_some() && p.added.iter().all(|l| missing.iter().any(|m| m.eq_ignore_ascii_case(l)));
            if p.at == 0 || none_on {
                p.at = now_ms() - CLOCK_SLACK_MS;
            }
            let out = json!({"added": p.added, "dropped": dropped, "already": p.already, "at": p.at,
                             "names": p.added.join(", ")});
            if !missing.is_empty() {
                // Saved before GitHub is asked: a timeout or a restart after it applied them keeps this `at`.
                cx.save_progress(&out).await?;
                let (r, labels) = (repo.clone(), missing);
                gh(cx, move |f| f.add_labels(&r, u64::from(number), &labels)).await?;
            }
            Ok(Outcome::next("out", out))
        })
    }
}

/// Why `repo` would refuse `labels` (it lacks some: [`Forge::known_labels`]), if it would.
fn refusal(f: &dyn Forge, repo: &str, labels: &[String]) -> Result<Option<String>, ForgeError> {
    match f.known_labels(repo, labels) {
        Err(ForgeError::Refused(m)) => Ok(Some(m)),
        other => other.map(|_| None),
    }
}

/// Label steps' labels checked against their repository ([`label_issues`]), by repository and labels.
pub type LabelChecks = Arc<Mutex<HashMap<String, LabelCheck>>>;

/// One entry of [`LabelChecks`].
#[derive(Default)]
pub struct LabelCheck {
    /// When it was last checked, and the refusal if any (none when GitHub couldn't be read).
    checked: Option<(Instant, Option<String>)>,
    /// The check under way, which says when it is done: one at a time, however often the page polls (PDT-1022).
    running: Option<watch::Receiver<bool>>,
}

/// How long a check in [`LabelChecks`] stands: the workflow's page polls, and a label added on GitHub shows soon.
const LABELS_CHECKED_FOR: Duration = Duration::from_secs(5 * 60);

/// How long a check waits on GitHub (which can page through the repository's labels) before it counts as unanswered.
const LABEL_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// How long saving a workflow waits for its checks, so its answer has their warnings: a read waits on none.
pub(crate) const LABELS_WAIT_ON_SAVE: Duration = Duration::from_secs(5);

/// Warnings for the labels a workflow's label steps name that their repository doesn't have (PDT-970): those written in
/// the step (`labels`, `allowed`, `fallback`; a template's params are written in), checked against the step's `repo`,
/// else the workflow's project's on GitHub. Found when the workflow is saved, not when a pull request the user approved
/// reaches the step. Nothing when GitHub can't be read.
///
/// GitHub is asked in the background (PDT-1022): this waits up to `wait` for a check it needs, and otherwise answers
/// from the last one (none before the first).
pub(crate) async fn label_issues(
    st: &AppState,
    project: Option<&str>,
    doc: &WorkflowDoc,
    wait: Option<Duration>,
) -> Vec<Issue> {
    let mut out = vec![];
    for n in doc.nodes.iter().filter(|n| n.kind == PR_LABEL) {
        let Ok(c) = serde_json::from_value::<PrLabelConfig>(n.config.clone()) else { continue };
        let mut labels: Vec<String> = vec![];
        for l in [&c.labels, &c.allowed, &c.fallback].into_iter().flat_map(label_list) {
            if !labels.iter().any(|o| o.eq_ignore_ascii_case(&l)) {
                labels.push(l);
            }
        }
        if labels.is_empty() {
            continue;
        }
        let repo = Some(c.repo.trim().to_string()).filter(|r| !templated(r));
        let Ok(of) = super::repo_of::repo_for(st, project, &repo).await else { continue };
        if let Some(m) = label_refusal(&st.label_checks, of.forge, of.repo, labels, wait).await {
            let step = if n.title.trim().is_empty() { &n.id } else { &n.title };
            out.push(Issue {
                severity: Severity::Warning,
                code: UNKNOWN_LABEL.into(),
                node: Some(n.id.clone()),
                message: format!("{step}: {m}. The step would stop there: fix its labels, or add them on GitHub"),
            });
        }
    }
    out
}

/// Why `repo` would refuse `labels`, from [`LabelChecks`]: a check is started when the last one is stale and none is
/// under way, and waited on up to `wait`.
async fn label_refusal(
    checks: &LabelChecks,
    forge: Arc<dyn Forge>,
    repo: String,
    labels: Vec<String>,
    wait: Option<Duration>,
) -> Option<String> {
    let key = format!("{repo}\n{}", labels.join("\n"));
    let lock = || checks.lock().unwrap_or_else(|e| e.into_inner());
    let mut done = {
        let mut all = lock();
        // Checks that have run out and aren't running again are dropped (steps edited or deleted leave theirs
        // behind), except this one's: its last answer stands while the next is asked.
        all.retain(|k, e| {
            *k == key
                || e.running.is_some()
                || e.checked.as_ref().is_some_and(|(at, _)| at.elapsed() < LABELS_CHECKED_FOR)
        });
        let e = all.entry(key.clone()).or_default();
        if let Some((at, refused)) = &e.checked
            && at.elapsed() < LABELS_CHECKED_FOR
        {
            return refused.clone();
        }
        match &e.running {
            // A check whose task is gone (it panicked) is never done: another starts.
            Some(rx) if rx.has_changed().is_ok() => rx.clone(),
            _ => {
                let (tx, rx) = watch::channel(false);
                e.running = Some(rx.clone());
                let (checks, key) = (checks.clone(), key.clone());
                tokio::spawn(async move {
                    let call = super::forge_call::forge_call(&forge, move |f| refusal(f, &repo, &labels));
                    let refused = match tokio::time::timeout(LABEL_CHECK_TIMEOUT, call).await {
                        Ok(Ok(refused)) => refused,
                        Ok(Err(e)) => {
                            tracing::debug!(error = %e, "could not check a label step's labels");
                            None
                        }
                        Err(_) => {
                            tracing::debug!("checking a label step's labels timed out");
                            None
                        }
                    };
                    let mut all = checks.lock().unwrap_or_else(|e| e.into_inner());
                    let e = all.entry(key).or_default();
                    e.checked = Some((Instant::now(), refused));
                    e.running = None;
                    drop(all);
                    let _ = tx.send(true);
                });
                rx
            }
        }
    };
    if let Some(wait) = wait {
        let _ = tokio::time::timeout(wait, done.wait_for(|d| *d)).await;
    }
    lock().get(&key).and_then(|e| e.checked.as_ref()).and_then(|(_, refused)| refused.clone())
}

/// The `at` of a last visit that added (or kept) some of `already` (those on now), and those labels: still on, so CI
/// counts only from then, as it did for that visit. None when it added none of them (they were on before it).
fn carried(previous: &Value, already: &[String]) -> Option<(i64, Vec<String>)> {
    let at = previous["at"].as_i64().filter(|at| *at > 0)?;
    let mut theirs = label_list(&previous["added"]);
    theirs.extend(label_list(&previous["kept"]));
    let kept: Vec<String> =
        already.iter().filter(|a| theirs.iter().any(|l| l.eq_ignore_ascii_case(a))).cloned().collect();
    (!kept.is_empty()).then_some((at, kept))
}

/// What a label step saved before adding its labels ([`StepCx::save_progress`]), for its next attempt.
#[derive(Deserialize)]
struct LabelProgress {
    added: Vec<String>,
    already: Vec<String>,
    at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PDT-822: only the allowed labels go on, the fallback's when none of the given ones does.
    #[test]
    fn labels_are_kept_to_the_allowed_ones() {
        let c = |labels: Value, allowed: Value, fallback: Value| PrLabelConfig {
            repo: "o/r".into(),
            number: json!(1),
            labels,
            allowed,
            fallback,
            has: Value::Null,
            previous: Value::Null,
        };
        let known = json!(["windows", "macos"]);
        assert_eq!(
            labels_to_add(&c(json!(["Windows", "ship-it", "windows"]), known.clone(), Value::Null)),
            (vec!["Windows".to_string()], vec!["ship-it".to_string()])
        );
        assert_eq!(labels_to_add(&c(json!("macos, windows"), known.clone(), Value::Null)).0, ["macos", "windows"]);
        assert_eq!(labels_to_add(&c(Value::Null, known.clone(), known.clone())).0, ["windows", "macos"]);
        assert_eq!(labels_to_add(&c(json!(["nope"]), known.clone(), known.clone())).0, ["windows", "macos"]);
        assert_eq!(labels_to_add(&c(json!("{{steps.review.data.labels}}"), json!([]), Value::Null)).0, [] as [&str; 0]);
        assert_eq!(labels_to_add(&c(json!(["any"]), Value::Null, Value::Null)).0, ["any"]);
        assert!(PrLabel.check(&json!({"repo": "{{trigger.repo}}", "number": "{{trigger.number}}"})).is_ok());
    }

    /// PDT-914: labels a last visit added, still on, keep its `at`; those on before it, or none added, carry nothing.
    #[test]
    fn a_last_visits_labels_keep_its_at() {
        let prev = json!({"added": ["windows"], "already": ["macos"], "at": 5});
        assert_eq!(carried(&prev, &["Windows".into(), "macos".into()]), Some((5, vec!["Windows".into()])));
        let again = json!({"added": [], "already": ["windows"], "kept": ["windows"], "at": 5});
        assert_eq!(carried(&again, &["windows".into()]), Some((5, vec!["windows".into()])), "a third visit");
        assert_eq!(carried(&prev, &["macos".into()]), None, "on before that visit");
        assert_eq!(carried(&json!({"added": [], "already": ["windows"]}), &["windows".into()]), None);
        assert_eq!(carried(&Value::Null, &["windows".into()]), None, "no visit before");
        assert_eq!(carried(&json!("{{steps.labels}}"), &["windows".into()]), None);
    }

    #[test]
    fn configs_are_checked() {
        let pr = json!({"repo": "{{trigger.repo}}", "number": "{{trigger.number}}"});
        let with = |extra: Value| {
            let mut v = pr.clone();
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            v
        };
        assert!(PrMerge.check(&pr).is_ok());
        assert!(PrMerge.check(&json!({"repo": "o/r", "number": 4})).is_ok());
        assert!(PrMerge.check(&json!({"repo": "nope", "number": 4})).unwrap_err().contains("owner/name"));
        assert!(PrMerge.check(&json!({"repo": "o/r", "number": "x"})).is_err());
        assert!(PrClose.check(&with(json!({"comment": "Thanks"}))).is_ok());
        assert!(PrReview.check(&with(json!({"body": "Add tests"}))).is_ok());
        assert!(PrReview.check(&with(json!({"body": "", "fallback": "{{steps.review.summary}}"}))).is_ok());
        assert!(PrReview.check(&with(json!({"body": " "}))).unwrap_err().contains("empty"));
        assert!(PrReview.check(&with(json!({"body": "x", "verdict": "lgtm"}))).unwrap_err().contains("verdict"));
        assert!(PrTicket.check(&with(json!({"project": "{{trigger.projectId}}"}))).is_ok());
        assert!(PrTicket.check(&with(json!({"project": " "}))).unwrap_err().contains("project"));
    }

    #[test]
    fn a_ticket_describes_the_pull_request() {
        let c: PrTicketConfig = serde_json::from_value(json!({
            "repo": "o/r", "number": 7, "project": "p", "title": "Fix it", "author": "ann",
            "url": "https://github.com/o/r/pull/7", "body": "It was broken."}))
        .unwrap();
        assert!(c.create, "makes one by default");
        assert_eq!(
            pr_description(&c, "o/r#7"),
            "It was broken.\n\n---\nPull request by @ann: https://github.com/o/r/pull/7"
        );
    }
}
