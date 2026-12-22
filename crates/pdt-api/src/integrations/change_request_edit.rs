//! The pull request tools beyond reading and commenting (PDT-879): an agent fixes its pull request's title,
//! description (whole, or one marked section), base and draft state, its labels and reviewers, resolves the review
//! threads it answered, brings its branch up to date and closes (or reopens) one it replaced, through the project's
//! forge instead of `gh`. Each defaults to the session's own pull request ([`super::forge::Here::target`]).
//!
//! Approval: on the session's own pull request a call is a public-posting one (a workflow step runs it, elsewhere the
//! user is asked); on anyone else's, and for the PM, the user answers every call ([`Approval::EachTime`]), as they do
//! every change of a base branch (PDT-883).

use super::action::{Action, ActionCx, Approval, ToolFace};
use super::forge::{CommentOut, Here, here_in, names, pin_number, tool};
use crate::workflow::catalog::BoxFut;
use pdt_core::integration::ToolDecl;
use pdt_core::pr::PrState;
use pdt_core::text::and_list;
use pdt_forge::{ChangeRequest, MAX_COMMENT, Reviewer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a call on pull request `number` (the session's own when None) of `project` (the session's when None) is put to
/// the user.
async fn approval(cx: &ActionCx<'_>, number: Option<u32>, project: Option<&str>) -> Result<Approval, String> {
    let s = cx.session.ok_or("only an agent session can use this tool")?;
    if crate::pm::is_pm_session(cx.st, s).await {
        return Ok(Approval::EachTime);
    }
    let (_, own) = here_in(cx, project).await?.target(number).await?;
    Ok(if own { Approval::Policy } else { Approval::EachTime })
}

/// `#812`, or "the pull request" for the session's own.
fn which(number: Option<u32>) -> String {
    number.map_or_else(|| "the pull request".into(), |n| format!("#{n}"))
}

/// Why `text` is too long for a description, if it is: the forge would cut it (PDT-922), and with a section, perhaps
/// its end marker.
fn fits(what: &str, text: &str) -> Result<(), String> {
    let n = text.chars().count();
    if n > MAX_COMMENT {
        return Err(format!("{what} would be {n} characters; the most is {MAX_COMMENT}: shorten it"));
    }
    Ok(())
}

/// PDT tracks the session's own pull request's change (its state, base, draft) from now, not from the next poll.
async fn refresh(cx: &ActionCx<'_>, h: &Here, own: bool) {
    if own && let Some(a) = &h.attempt {
        crate::github::refresh_attempt(cx.st, a).await;
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub number: u32,
    pub url: String,
    /// What changed, in a line.
    pub message: String,
}

// ---- change_request_edit

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditInput {
    /// The pull request's number; the session's own when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// The project (key or id) whose repository it is in; the session's when left out (the PM names one).
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// Markdown: the new description, or with `section` the new text of that section only.
    #[serde(default)]
    pub body: Option<String>,
    /// A section of the description to replace with `body`, by name: the text between `<!-- name:start -->` and
    /// `<!-- name:end -->` (added at the end when the description has none), so what others wrote stays.
    #[serde(default)]
    pub section: Option<String>,
    /// The branch it merges into.
    #[serde(default)]
    pub base: Option<String>,
    /// true makes it a draft, false marks it ready for review.
    #[serde(default)]
    pub draft: Option<bool>,
}

pub struct ChangeRequestEdit;

impl Action for ChangeRequestEdit {
    type Input = EditInput;
    type Output = Changed;

    fn titles_calls(&self) -> bool {
        true
    }

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new(
                "change_request_edit",
                "Change a pull request's title, description, base branch or draft state",
            )
            .open_world()
            .public()
            .pm(),
            "Edit the pull request",
            "Changes the session's pull request (or one by number): its `title`, its description (`body`; with \
             `section`, only the text between that section's markers, so what others wrote stays), its `base` branch, \
             and `draft` (true: a draft, false: ready for review). Someone else's pull request asks the user first.",
        )
    }

    fn check(&self, i: &EditInput) -> Result<(), String> {
        if i.title.is_none() && i.body.is_none() && i.base.is_none() && i.draft.is_none() {
            return Err("nothing to change: give a title, body, base or draft".into());
        }
        if i.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
            return Err("a pull request's title can't be empty".into());
        }
        if i.base.as_deref().is_some_and(|b| b.trim().is_empty()) {
            return Err("name the base branch".into());
        }
        if let Some(b) = &i.body {
            fits("the description", b)?;
        }
        if let Some(s) = &i.section {
            let name = pdt_core::pr_section::valid_name(s)?;
            let Some(b) = &i.body else { return Err("a section needs its new text in `body`".into()) };
            pdt_core::pr_section::valid_text(&name, b)?;
        }
        Ok(())
    }

    fn pin<'a>(&'a self, cx: &'a ActionCx<'a>, args: &'a mut Value) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pin_number(cx, args))
    }

    fn approval_title(&self, i: &EditInput) -> String {
        let mut parts = vec![];
        if i.title.is_some() {
            parts.push("the title".to_string());
        }
        match (&i.body, &i.section) {
            (Some(_), Some(s)) => parts.push(format!("the {} section of the description", s.trim())),
            (Some(_), None) => parts.push("the description".into()),
            _ => {}
        }
        if i.base.is_some() {
            parts.push("the base branch".into());
        }
        let on = which(i.number);
        let draft = match i.draft {
            Some(true) => Some(format!("make {on} a draft")),
            Some(false) => Some(format!("mark {on} ready for review")),
            None => None,
        };
        match (parts.is_empty(), draft) {
            (true, Some(d)) => d,
            (false, Some(d)) => format!("edit {} of {on}, and {}", and_list(&parts), d.replacen(&on, "it", 1)),
            (_, None) => format!("edit {} of {on}", and_list(&parts)),
        }
    }

    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a EditInput) -> BoxFut<'a, Result<Approval, String>> {
        // A new base changes what Merge merges into (PDT-883): the user answers each one, in a step too.
        if i.base.is_some() {
            return Box::pin(async { Ok(Approval::EachTime) });
        }
        Box::pin(approval(cx, i.number, i.project.as_deref()))
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: EditInput) -> BoxFut<'a, Result<Changed, String>> {
        Box::pin(async move {
            self.check(&i)?;
            let h = here_in(cx, i.project.as_deref()).await?;
            let (pr, own) = h.target(i.number).await?;
            let n = pr.number;
            let body = match (i.body, i.section) {
                (Some(text), Some(section)) => {
                    let section = pdt_core::pr_section::valid_name(&section)?;
                    let now = h.call(move |f, r| f.change_request_body(r, n)).await?;
                    let body = pdt_core::pr_section::replace(&now, &section, &text);
                    fits("the description with that section", &body)?;
                    Some(body)
                }
                (body, _) => body,
            };
            let edit = pdt_forge::ChangeRequestEdit {
                title: i.title.map(|t| t.trim().to_string()),
                body,
                base: i.base.map(|b| b.trim().to_string()),
            };
            let mut done = vec![];
            if edit.title.is_some() {
                done.push("title".to_string());
            }
            if edit.body.is_some() {
                done.push("description".into());
            }
            if let Some(b) = &edit.base {
                done.push(format!("base ({b})"));
            }
            if !done.is_empty() {
                h.call(move |f, r| f.edit_change_request(r, n, &edit)).await?;
            }
            if let Some(d) = i.draft.filter(|d| *d != pr.draft) {
                // The edit is made by then: say so, or the agent may ask for it again (PDT-969).
                if let Err(e) = h.call(move |f, r| f.set_change_request_draft(r, n, d)).await {
                    if done.is_empty() {
                        return Err(e);
                    }
                    refresh(cx, &h, own).await;
                    return Err(format!("{e} (already done: {} changed)", and_list(&done)));
                }
                done.push(if d { "now a draft".into() } else { "ready for review".into() });
            }
            refresh(cx, &h, own).await;
            let message = if done.is_empty() {
                format!("#{n} was already as asked")
            } else {
                format!("#{n}: {}", and_list(&done))
            };
            Ok(Changed { number: n, url: pr.url, message })
        })
    }
}

// ---- change_request_labels

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LabelsInput {
    /// The pull request's number; the session's own when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// The project (key or id) whose repository it is in; the session's when left out (the PM names one).
    #[serde(default)]
    pub project: Option<String>,
    /// Labels to add: the repository's own (any case). One it doesn't have is refused, with its labels close to it,
    /// never made.
    #[serde(default)]
    pub add: Vec<String>,
    /// Labels to remove; one it doesn't have is no error.
    #[serde(default)]
    pub remove: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelsOutput {
    pub number: u32,
    /// Its labels now.
    pub labels: Vec<String>,
}

pub struct ChangeRequestLabels;

impl Action for ChangeRequestLabels {
    type Input = LabelsInput;
    type Output = LabelsOutput;

    fn titles_calls(&self) -> bool {
        true
    }

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_labels", "Add or remove a pull request's labels").open_world().public().pm(),
            "Label the pull request",
            "Adds and removes labels on the session's pull request (or one by number); gives its labels after. \
             Someone else's pull request asks the user first.",
        )
    }

    fn check(&self, i: &LabelsInput) -> Result<(), String> {
        if names(&i.add).is_empty() && names(&i.remove).is_empty() {
            return Err("name labels to `add` or `remove`".into());
        }
        Ok(())
    }

    fn pin<'a>(&'a self, cx: &'a ActionCx<'a>, args: &'a mut Value) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pin_number(cx, args))
    }

    fn approval_title(&self, i: &LabelsInput) -> String {
        let (add, remove) = (names(&i.add), names(&i.remove));
        let on = which(i.number);
        match (add.is_empty(), remove.is_empty()) {
            (false, true) => format!("label {on} {}", and_list(&add)),
            (true, false) => format!("take the labels {} off {on}", and_list(&remove)),
            _ => format!("label {on} {} and take {} off it", and_list(&add), and_list(&remove)),
        }
    }

    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a LabelsInput) -> BoxFut<'a, Result<Approval, String>> {
        Box::pin(approval(cx, i.number, i.project.as_deref()))
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: LabelsInput) -> BoxFut<'a, Result<LabelsOutput, String>> {
        Box::pin(async move {
            self.check(&i)?;
            let h = here_in(cx, i.project.as_deref()).await?;
            let (pr, _) = h.target(i.number).await?;
            let (n, add, remove) = (pr.number, names(&i.add), names(&i.remove));
            let labels = h.call(move |f, r| f.label_change_request(r, n, &add, &remove)).await?;
            Ok(LabelsOutput { number: n, labels })
        })
    }
}

// ---- change_request_reviewers

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewersInput {
    /// The pull request's number; the session's own when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// The project (key or id) whose repository it is in; the session's when left out (the PM names one).
    #[serde(default)]
    pub project: Option<String>,
    /// Logins to ask for a review; a team as `org/team` (GitHub only).
    #[serde(default)]
    pub add: Vec<String>,
    /// Logins (or teams) whose review request is taken back.
    #[serde(default)]
    pub remove: Vec<String>,
}

fn reviewers(list: &[String]) -> Vec<Reviewer> {
    // A login has no `/`: a name with one is a team's.
    names(list).into_iter().map(|n| Reviewer { team: n.contains('/'), name: n }).collect()
}

pub struct ChangeRequestReviewers;

impl Action for ChangeRequestReviewers {
    type Input = ReviewersInput;
    type Output = Changed;

    fn titles_calls(&self) -> bool {
        true
    }

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_reviewers", "Request or take back reviews of a pull request")
                .open_world()
                .public()
                .pm(),
            "Request reviewers",
            "Asks people (logins) or teams (`org/team`, GitHub only) to review the session's pull request (or one by \
             number), or takes the requests of `remove` back. Someone else's pull request asks the user first.",
        )
    }

    fn check(&self, i: &ReviewersInput) -> Result<(), String> {
        if names(&i.add).is_empty() && names(&i.remove).is_empty() {
            return Err("name reviewers to `add` or `remove`".into());
        }
        Ok(())
    }

    fn pin<'a>(&'a self, cx: &'a ActionCx<'a>, args: &'a mut Value) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pin_number(cx, args))
    }

    fn approval_title(&self, i: &ReviewersInput) -> String {
        let (add, remove) = (names(&i.add), names(&i.remove));
        let on = which(i.number);
        match (add.is_empty(), remove.is_empty()) {
            (false, true) => format!("ask {} to review {on}", and_list(&add)),
            (true, false) => format!("take back the review requests of {} on {on}", and_list(&remove)),
            _ => format!("ask {} to review {on}, and take back {}'s requests", and_list(&add), and_list(&remove)),
        }
    }

    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a ReviewersInput) -> BoxFut<'a, Result<Approval, String>> {
        Box::pin(approval(cx, i.number, i.project.as_deref()))
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: ReviewersInput) -> BoxFut<'a, Result<Changed, String>> {
        Box::pin(async move {
            self.check(&i)?;
            let h = here_in(cx, i.project.as_deref()).await?;
            let (pr, _) = h.target(i.number).await?;
            let (n, add, remove) = (pr.number, reviewers(&i.add), reviewers(&i.remove));
            h.call(move |f, r| f.request_reviewers(r, n, &add, &remove)).await?;
            Ok(Changed {
                number: n,
                url: pr.url,
                message: self.approval_title(&ReviewersInput { number: Some(n), ..i }),
            })
        })
    }
}

// ---- change_request_threads

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadsInput {
    /// The pull request's number; the session's own when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// The project (key or id) whose repository it is in; the session's when left out (the PM names one).
    #[serde(default)]
    pub project: Option<String>,
    /// Threads to resolve, by id (from this tool's list).
    #[serde(default)]
    pub resolve: Vec<String>,
    /// Threads to open again, by id.
    #[serde(default)]
    pub unresolve: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadOut {
    /// What `resolve` and `unresolve` name.
    pub id: String,
    pub resolved: bool,
    /// The lines it is on changed since.
    pub outdated: bool,
    /// Fenced, as the diff's file names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Oldest first; answer one with `change_request_comment`'s `replyTo`.
    pub comments: Vec<CommentOut>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadsOutput {
    pub number: u32,
    /// Its review threads, after the changes asked for.
    pub threads: Vec<ThreadOut>,
    /// It has more than are read: some threads, or some comments of one, are left out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Comments by people who aren't collaborators on the repository, left out.
    #[serde(skip_serializing_if = "is_zero")]
    pub left_out: u32,
    /// How to read the fenced blocks: bots' comments came from outside PDT.
    pub outside_text: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

pub struct ChangeRequestThreads;

impl Action for ChangeRequestThreads {
    type Input = ThreadsInput;
    type Output = ThreadsOutput;

    fn titles_calls(&self) -> bool {
        true
    }

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_threads", "List a pull request's review threads and resolve them")
                .open_world()
                .public()
                .pm(),
            "Review threads",
            "Lists the review threads of the session's pull request (or one by number), resolved or not, with their \
             comments by collaborators and bots (others' are left out, bots' fenced as outside input). `resolve` and \
             `unresolve` change threads by id first: resolve the ones you answered (`change_request_comment` with \
             `replyTo`). A thread that can't be changed doesn't stop the others; the error says which were. At most 2,000 threads, and 2,000 comments in each, are read on GitHub; on GitLab, the first 1,000 discussions, general comments included. `truncated` says some were left out. Listing asks nothing; changing someone else's pull request asks the user first.",
        )
    }

    fn pin<'a>(&'a self, cx: &'a ActionCx<'a>, args: &'a mut Value) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pin_number(cx, args))
    }

    fn approval_title(&self, i: &ThreadsInput) -> String {
        let on = which(i.number);
        let (r, u) = (names(&i.resolve).len(), names(&i.unresolve).len());
        let count = |n: usize| if n == 1 { "a review thread".to_string() } else { format!("{n} review threads") };
        match (r, u) {
            (0, 0) => format!("read {on}'s review threads"),
            (r, 0) => format!("resolve {} on {on}", count(r)),
            (0, u) => format!("reopen {} on {on}", count(u)),
            (r, u) => format!("resolve {} and reopen {} on {on}", count(r), count(u)),
        }
    }

    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a ThreadsInput) -> BoxFut<'a, Result<Approval, String>> {
        Box::pin(async move {
            if names(&i.resolve).is_empty() && names(&i.unresolve).is_empty() {
                return Ok(Approval::Never);
            }
            approval(cx, i.number, i.project.as_deref()).await
        })
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: ThreadsInput) -> BoxFut<'a, Result<ThreadsOutput, String>> {
        Box::pin(async move {
            let h = here_in(cx, i.project.as_deref()).await?;
            let (pr, _) = h.target(i.number).await?;
            let n = pr.number;
            let changes = [(names(&i.resolve), true), (names(&i.unresolve), false)];
            if changes.iter().any(|(ids, _)| !ids.is_empty()) {
                // GitHub resolves a thread by id on any pull request, so the approval (asked for this one) holds
                // only for its own threads (PDT-915).
                let own = h.call(move |f, r| f.review_threads(r, n)).await?;
                for id in changes.iter().flat_map(|(ids, _)| ids) {
                    if own.threads.iter().any(|t| &t.id == id) {
                        continue;
                    }
                    // One past the list read is asked about directly, where the forge can (PDT-968).
                    let tid = id.clone();
                    let found = if own.truncated {
                        h.call(move |f, r| f.has_review_thread(r, n, &tid)).await?
                    } else {
                        Some(false)
                    };
                    match found {
                        Some(true) => {}
                        Some(false) => return Err(format!("#{n} has no review thread {id}: name one from its list")),
                        None => {
                            return Err(format!(
                                "#{n} has more review threads than are read, and {id} isn't among them: it can't be \
                                 checked to be this pull request's"
                            ));
                        }
                    }
                }
            }
            // Each thread on its own: one that fails doesn't stop the rest, and the answer says which did what
            // (PDT-969).
            let (mut done, mut failed) = (vec![], vec![]);
            for (ids, resolved) in changes {
                let what = if resolved { "resolved" } else { "reopened" };
                for id in ids {
                    let tid = id.clone();
                    match h.call(move |f, r| f.resolve_review_thread(r, n, &tid, resolved)).await {
                        Ok(()) => done.push(format!("{id} {what}")),
                        Err(e) => failed.push(format!("{id} not {what}: {e}")),
                    }
                }
            }
            if !failed.is_empty() {
                let done = if done.is_empty() { String::new() } else { format!("; {}", done.join(", ")) };
                return Err(format!("#{n}: {}{done}", failed.join("; ")));
            }
            let all = h.call(move |f, r| f.review_threads(r, n)).await?;
            let (threads, truncated) = (all.threads, all.truncated);
            // As `change_request_view` (PDT-202, PDT-415): outsiders' comments left out, bots' fenced.
            let fence = pdt_core::fence::Fence::random();
            let mut left_out = 0u32;
            let threads = threads
                .into_iter()
                .map(|t| ThreadOut {
                    id: t.id,
                    resolved: t.resolved,
                    outdated: t.outdated,
                    path: t.path.map(|p| fence.wrap(&p)),
                    line: t.line,
                    comments: t
                        .comments
                        .into_iter()
                        .filter(|c| {
                            let keep = c.collaborator || c.is_bot;
                            left_out += u32::from(!keep);
                            keep
                        })
                        .map(|c| {
                            let mut out = CommentOut::new(c, &fence);
                            if out.bot {
                                out.body = fence.wrap(&out.body);
                            }
                            out
                        })
                        .collect(),
                })
                .collect();
            Ok(ThreadsOutput { number: n, threads, truncated, left_out, outside_text: fence.note() })
        })
    }
}

// ---- change_request_update_branch

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateBranchInput {
    /// The pull request's number; the session's own when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// The project (key or id) whose repository it is in; the session's when left out (the PM names one).
    #[serde(default)]
    pub project: Option<String>,
}

pub struct ChangeRequestUpdateBranch;

impl Action for ChangeRequestUpdateBranch {
    type Input = UpdateBranchInput;
    type Output = Changed;

    fn titles_calls(&self) -> bool {
        true
    }

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new(
                "change_request_update_branch",
                "Bring a pull request's base branch into it through the forge",
            )
            .open_world()
            .public()
            .pm(),
            "Update the pull request's branch",
            "Brings the base branch into the session's pull request (or one by number) on the forge, only while its \
             head is the one just read. GitHub merges the base in: `git pull` before you push again. GitLab rebases \
             (it rewrites the branch; PDT waits for it to finish): `git fetch && git reset --hard origin/<branch>` \
             (or `git pull --rebase`) before you push again, never a plain `git pull`. On a conflict the forge refuses \
             and says why: then merge the base in yourself, resolve it and push. Someone else's pull request asks the \
             user first.",
        )
    }

    fn pin<'a>(&'a self, cx: &'a ActionCx<'a>, args: &'a mut Value) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pin_number(cx, args))
    }

    fn approval_title(&self, i: &UpdateBranchInput) -> String {
        format!("bring the base branch into {}", which(i.number))
    }

    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a UpdateBranchInput) -> BoxFut<'a, Result<Approval, String>> {
        Box::pin(approval(cx, i.number, i.project.as_deref()))
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: UpdateBranchInput) -> BoxFut<'a, Result<Changed, String>> {
        Box::pin(async move {
            let h = here_in(cx, i.project.as_deref()).await?;
            let (pr, own) = h.target(i.number).await?;
            open(&pr)?;
            let (n, head) = (pr.number, Some(pr.head_sha.clone()).filter(|h| !h.is_empty()));
            h.call(move |f, r| f.update_change_request_branch(r, n, head.as_deref())).await?;
            refresh(cx, &h, own).await;
            let base = &pr.base_branch;
            let branch = if own { h.branch(None).ok() } else { None }.unwrap_or_else(|| "<branch>".into());
            // A rebase gives the branch new history, so a plain pull would merge the old commits back in.
            let message = if h.update_rebases() {
                format!(
                    "#{n}: {} rebased it onto {base}; run `git fetch && git reset --hard origin/{branch}` (or \
                     `git pull --rebase`) before you push again",
                    h.forge_name()
                )
            } else {
                format!("#{n}: {} is bringing {base} in; `git pull` before you push again", h.forge_name())
            };
            Ok(Changed { number: n, url: pr.url, message })
        })
    }
}

fn open(pr: &ChangeRequest) -> Result<(), String> {
    match pr.state {
        PrState::Open => Ok(()),
        PrState::Merged => Err(format!("#{} is merged", pr.number)),
        PrState::Closed => Err(format!("#{} is closed", pr.number)),
    }
}

// ---- change_request_close

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseInput {
    /// The pull request's number; the session's own when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// The project (key or id) whose repository it is in; the session's when left out (the PM names one).
    #[serde(default)]
    pub project: Option<String>,
    /// Markdown: why (e.g. "Replaced by #812"), posted on it once it is closed (or reopened).
    pub comment: String,
    /// Reopen it instead (one closed, not merged).
    #[serde(default)]
    pub reopen: bool,
}

pub struct ChangeRequestClose;

impl Action for ChangeRequestClose {
    type Input = CloseInput;
    type Output = Changed;

    fn titles_calls(&self) -> bool {
        true
    }

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_close", "Close a pull request without merging it, or reopen it")
                .open_world()
                .public()
                .pm(),
            "Close the pull request",
            "Closes the session's pull request (or one by number) without merging it, then posts `comment` on it to \
             say why (e.g. \"Replaced by #812\"); `reopen` opens a closed one again. Someone else's pull request asks \
             the user first.",
        )
    }

    fn check(&self, i: &CloseInput) -> Result<(), String> {
        if i.comment.trim().is_empty() { Err("say why in `comment`".into()) } else { Ok(()) }
    }

    fn pin<'a>(&'a self, cx: &'a ActionCx<'a>, args: &'a mut Value) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pin_number(cx, args))
    }

    fn approval_title(&self, i: &CloseInput) -> String {
        let verb = if i.reopen { "reopen" } else { "close" };
        let why: String = i.comment.trim().lines().next().unwrap_or_default().chars().take(80).collect();
        format!("{verb} {}: {why}", which(i.number))
    }

    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a CloseInput) -> BoxFut<'a, Result<Approval, String>> {
        Box::pin(approval(cx, i.number, i.project.as_deref()))
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: CloseInput) -> BoxFut<'a, Result<Changed, String>> {
        Box::pin(async move {
            self.check(&i)?;
            let h = here_in(cx, i.project.as_deref()).await?;
            let (pr, own) = h.target(i.number).await?;
            let n = pr.number;
            match (i.reopen, pr.state) {
                (false, PrState::Open) | (true, PrState::Closed) => {}
                (true, PrState::Open) => return Err(format!("#{n} is open")),
                (_, _) => open(&pr)?,
            }
            // The state first, then the why (PDT-922): a close that fails leaves no "Closing: …" on an open pull
            // request, and a retry posts it once.
            if i.reopen {
                h.call(move |f, r| f.reopen_change_request(r, n)).await?;
            } else {
                h.call(move |f, r| f.close_change_request(r, n)).await?;
            }
            refresh(cx, &h, own).await;
            let did = if i.reopen { "reopened" } else { "closed" };
            let body = i.comment;
            let message = match h.call(move |f, r| f.comment_change_request(r, n, &body)).await {
                Ok(posted) => format!("#{n} {did}; said why at {posted}"),
                Err(e) => format!(
                    "#{n} {did}, but the comment saying why wasn't posted ({e}): post it with change_request_comment"
                ),
            };
            Ok(Changed { number: n, url: pr.url, message })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_titles_say_what_changes_on_which_pull_request() {
        let edit = |title: Option<&str>, body: Option<&str>, section: Option<&str>, draft: Option<bool>| EditInput {
            number: Some(812),
            project: None,
            title: title.map(String::from),
            body: body.map(String::from),
            section: section.map(String::from),
            base: None,
            draft,
        };
        let e = ChangeRequestEdit;
        assert_eq!(e.approval_title(&edit(None, Some("x"), None, None)), "edit the description of #812");
        assert_eq!(
            e.approval_title(&edit(Some("t"), Some("x"), Some("notes"), Some(false))),
            "edit the title and the notes section of the description of #812, and mark it ready for review"
        );
        assert_eq!(e.approval_title(&edit(None, None, None, Some(true))), "make #812 a draft");
        let labels = LabelsInput { number: None, project: None, add: vec!["bug".into(), " ".into()], remove: vec![] };
        assert_eq!(ChangeRequestLabels.approval_title(&labels), "label the pull request bug");
        let close =
            CloseInput { number: Some(7), project: None, comment: "Replaced by #812\nmore".into(), reopen: false };
        assert_eq!(ChangeRequestClose.approval_title(&close), "close #7: Replaced by #812");
        let who =
            ReviewersInput { number: Some(7), project: None, add: vec!["al".into(), "o/core".into()], remove: vec![] };
        assert_eq!(ChangeRequestReviewers.approval_title(&who), "ask al and o/core to review #7");
        assert_eq!(
            reviewers(&who.add),
            [Reviewer { name: "al".into(), team: false }, Reviewer { name: "o/core".into(), team: true }]
        );
    }

    #[test]
    fn calls_with_nothing_to_do_are_refused_before_asking() {
        let none =
            EditInput { number: None, project: None, title: None, body: None, section: None, base: None, draft: None };
        assert!(ChangeRequestEdit.check(&none).is_err());
        let section = EditInput { section: Some("notes".into()), draft: Some(true), ..none };
        assert!(ChangeRequestEdit.check(&section).unwrap_err().contains("body"));
        let bad = EditInput { body: Some("x".into()), section: Some("a -->".into()), ..section };
        assert!(ChangeRequestEdit.check(&bad).is_err());
        // PDT-922: text the forge would cut, or a section holding its own end marker, is refused, not sent.
        let long = EditInput { body: Some("x".repeat(MAX_COMMENT + 1)), section: None, ..bad };
        assert!(ChangeRequestEdit.check(&long).unwrap_err().contains("the most is"));
        let marker = EditInput { body: Some("a\n<!-- pdt:end -->\nb".into()), section: Some("pdt".into()), ..long };
        assert!(ChangeRequestEdit.check(&marker).unwrap_err().contains("<!-- pdt:end -->"));
        assert!(
            ChangeRequestLabels
                .check(&LabelsInput { number: None, project: None, add: vec![" ".into()], remove: vec![] })
                .is_err()
        );
        assert!(
            ChangeRequestClose
                .check(&CloseInput { number: None, project: None, comment: " ".into(), reopen: false })
                .is_err()
        );
    }
}
