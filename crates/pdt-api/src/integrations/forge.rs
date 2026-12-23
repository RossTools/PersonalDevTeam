//! The forge tools (PDT-177): agents read their change request and its diff, and comment, through the session's project
//! forge ([`crate::forge::project_forge`]) instead of a forge's CLI (`gh`). Each is an action with only a tool face; the
//! change request defaults to the session's branch (its ticket attempt's, else its worktree's). PDT-185: an agent opens
//! its branch's change request, and asks for its attempt's merge again once a merge queue dropped it. The CI tools are
//! in [`super::ci_jobs`], the issue tools in [`super::issues`]; [`ForgeTools`] lists them all.

use super::Integration;
use super::action::{Action, ActionCx, AnyAction, Approval, ToolFace};
use crate::forge::ProjectForge;
use crate::workflow::catalog::BoxFut;
use pdt_core::integration::ToolDecl;
use pdt_core::policy::Merger;
use pdt_core::pr::PrState;
use pdt_core::review::{MergeOutcome, MergeRequest};
use pdt_forge::{ChangeComment, ChangeRequest, CiProvider, Forge, ForgeError, NewChangeRequest};
use pdt_store::AttemptInfo;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

pub struct ForgeTools;

impl Integration for ForgeTools {
    fn id(&self) -> &'static str {
        "forge"
    }

    fn actions(&self) -> Vec<Arc<dyn AnyAction>> {
        vec![
            Arc::new(ChangeRequestView),
            Arc::new(ChangeRequestDiff),
            Arc::new(ChangeRequestComment),
            Arc::new(ChangeRequestOpen),
            Arc::new(ChangeRequestMerge),
            Arc::new(super::ci_jobs::CiRuns),
            Arc::new(super::ci_jobs::CiFailedLogs),
            Arc::new(super::ci_jobs::CiJobs),
            Arc::new(super::ci_jobs::CiRetry),
            Arc::new(super::issues::IssueView),
            Arc::new(super::issues::IssueComment),
            Arc::new(super::change_request_edit::ChangeRequestEdit),
            Arc::new(super::change_request_edit::ChangeRequestLabels),
            Arc::new(super::change_request_edit::ChangeRequestReviewers),
            Arc::new(super::change_request_edit::ChangeRequestThreads),
            Arc::new(super::change_request_edit::ChangeRequestUpdateBranch),
            Arc::new(super::change_request_edit::ChangeRequestClose),
            Arc::new(super::issue_edit::IssueEdit),
        ]
    }

    /// PDT-879: a call that changes a pull request or an issue is titled with what it changes and on which ("edit the
    /// description of #812"), on its approval card, Inbox item and in the transcript.
    fn approval_title(&self, tool: &str, input: &Value) -> Option<String> {
        self.actions().into_iter().find(|a| a.decl().name == tool && a.titles_calls())?.call_title(input)
    }
}

/// Names trimmed, a leading `@` dropped, empty ones left out, each once.
pub(super) fn names(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in list.iter().map(|n| n.trim().trim_start_matches('@')).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    out
}

/// The calling session's project forge and branch, and its own ticket attempt (not a workflow step's: a Reviewer's
/// session reads that attempt's CI but opens and merges nothing).
pub(super) struct Here {
    forge: ProjectForge,
    /// The project's CI providers (PDT-242).
    pub(super) ci: Vec<Arc<dyn CiProvider>>,
    branch: Option<String>,
    /// The branch is the session's own (its attempt's or its worktree's), not a workflow step's attempt's.
    own_branch: bool,
    pub(super) attempt: Option<AttemptInfo>,
}

pub(super) async fn here(cx: &ActionCx<'_>) -> Result<Here, String> {
    here_in(cx, None).await
}

/// [`here`], or project `project`'s forge (its key or id; PDT-879: the PM names one, as it works in none) with no
/// branch of the session's.
pub(super) async fn here_in(cx: &ActionCx<'_>, project: Option<&str>) -> Result<Here, String> {
    let s = cx.session.ok_or("only an agent session can use this tool")?;
    let st = cx.st;
    let other = match project.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => Some(crate::pm::project_id(st, p).await?).filter(|id| *id != s.project_id),
        None => None,
    };
    let id = other.as_deref().unwrap_or(&s.project_id);
    let project = st.store.get_project(id).await.map_err(crate::workflow::err)?.ok_or("the project is gone")?;
    let forge = crate::forge::project_forge(st, &project.id, &project.repo_path)
        .await
        .ok_or("this project has no forge: its .pdt/project.toml says `forge = \"none\"`, or its origin is on no forge PDT knows (the PM names a `project`)")?;
    if other.is_some() {
        let ci = crate::ci::project_ci(st, &project.id, &project.repo_path, Some(&forge)).await;
        return Ok(Here { forge, ci, branch: None, own_branch: false, attempt: None });
    }
    let attempt = match &s.attempt_id {
        Some(a) => st.store.get_attempt(a).await.ok().flatten(),
        None => None,
    };
    let (branch, own_branch) = match attempt.as_ref().map(|a| a.attempt.branch.clone()) {
        Some(b) => (Some(b), true),
        None => match crate::workflow::agent::step_attempt_branch(st, s).await {
            Some(b) => (Some(b), false),
            None => match &s.worktree_id {
                Some(w) => (st.store.get_worktree(w).await.ok().flatten().map(|w| w.branch), true),
                None => (None, true),
            },
        },
    };
    let ci = crate::ci::project_ci(st, &project.id, &project.repo_path, Some(&forge)).await;
    Ok(Here { forge, ci, branch, own_branch, attempt })
}

impl Here {
    pub(super) fn branch(&self, given: Option<String>) -> Result<String, String> {
        given
            .filter(|b| !b.trim().is_empty())
            .or_else(|| self.branch.clone())
            .ok_or_else(|| "this session has no branch: name one".into())
    }

    /// The forge's name for the repository.
    pub(super) fn repo(&self) -> String {
        self.forge.repo.clone()
    }

    /// The forge's name (`GitHub`), and whether its update-branch rebases ([`Forge::update_rebases`]).
    pub(super) fn forge_name(&self) -> &'static str {
        self.forge.api.name()
    }
    pub(super) fn update_rebases(&self) -> bool {
        self.forge.api.update_rebases()
    }

    /// Runs a forge call off the async runtime.
    pub(super) async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Forge, &str) -> Result<T, ForgeError> + Send + 'static,
    ) -> Result<T, String> {
        let (api, repo) = (self.forge.api.clone(), self.forge.repo.clone());
        tokio::task::spawn_blocking(move || f(api.as_ref(), &repo)).await.map_err(crate::workflow::err)?.map_err(|e| {
            match e {
                // PDT-879: a forge that can't do it says so in a way the agent can tell apart from a failure.
                ForgeError::Unsupported(m) => format!("not_supported: {m}"),
                e => e.to_string(),
            }
        })
    }

    /// The pull request a call acts on (`number`, else the session's branch's), and whether it is the session's own:
    /// its branch's (its attempt's, its worktree's or its workflow step's attempt's).
    pub(super) async fn target(&self, number: Option<u32>) -> Result<(ChangeRequest, bool), String> {
        let own = match self.branch.clone() {
            Some(b) => self.call(move |f, r| f.change_request(r, &b)).await?,
            None => None,
        };
        match (number, own) {
            (None, Some(pr)) => Ok((pr, true)),
            (Some(n), Some(pr)) if pr.number == n => Ok((pr, true)),
            (Some(n), _) => Ok((self.change_request(Some(n), None).await?, false)),
            (None, None) => Err(match &self.branch {
                Some(b) => format!("{b} has no pull request yet"),
                None => "this session has no branch: name the pull request's `number`".into(),
            }),
        }
    }

    /// Change request `number`, else the branch's.
    pub(super) async fn change_request(
        &self,
        number: Option<u32>,
        branch: Option<String>,
    ) -> Result<ChangeRequest, String> {
        match number {
            Some(n) => self.call(move |f, r| f.change_request_number(r, n)).await?.ok_or(format!("there is no #{n}")),
            None => {
                let b = self.branch(branch)?;
                let on = b.clone();
                self.call(move |f, r| f.change_request(r, &on)).await?.ok_or(format!("{b} has no pull request yet"))
            }
        }
    }
}

/// [`Action::pin`] for a tool on the session's own pull request by default: a call that names no `number` gets the
/// one its branch's pull request has now, so a late Allow runs on that one, not on whichever the branch has by then.
pub(super) async fn pin_number(cx: &ActionCx<'_>, args: &mut Value) -> Result<(), String> {
    if args.get("number").is_some_and(|n| !n.is_null()) {
        return Ok(());
    }
    let project = args.get("project").and_then(Value::as_str).map(String::from);
    let (pr, _) = here_in(cx, project.as_deref()).await?.target(None).await?;
    if let Some(a) = args.as_object_mut() {
        a.insert("number".into(), pr.number.into());
    }
    Ok(())
}

pub(super) fn tool(decl: ToolDecl, title: &'static str, description: &'static str) -> ToolFace {
    ToolFace { decl, title, description }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommentOut {
    pub id: u64,
    pub author: String,
    pub bot: bool,
    pub body: String,
    pub url: String,
    /// A review comment's file (fenced: the pull request's author named it) and line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// A review comment (answer it with `replyTo`), not one on the conversation.
    pub review_comment: bool,
}

impl CommentOut {
    /// `c` as an agent reads it, its file name fenced as the diff's are (PDT-885); its text is the caller's to fence.
    pub(super) fn new(c: ChangeComment, fence: &pdt_core::fence::Fence) -> Self {
        CommentOut {
            id: c.id,
            author: c.author,
            bot: c.is_bot,
            body: c.body,
            url: c.url,
            path: c.path.map(|p| fence.wrap(&p)),
            line: c.line,
            review_comment: c.in_review,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewOut {
    pub id: u64,
    pub author: String,
    /// `approved`, `changes_requested` or `commented`.
    pub state: String,
    pub body: String,
    pub url: String,
}

fn name_of<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

// ---- change_request_view

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ViewInput {
    /// The pull request's number; the session's branch's when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// A branch whose pull request to show, instead of the session's.
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewOutput {
    pub number: u32,
    pub url: String,
    /// Fenced: whoever opened the pull request wrote it.
    pub title: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub draft: bool,
    pub base_branch: String,
    pub head_sha: String,
    /// `mergeable`, `conflicting` or `unknown`.
    pub mergeable: String,
    pub behind: bool,
    pub auto_merge: bool,
    pub in_merge_queue: bool,
    pub comments: Vec<CommentOut>,
    /// The forge had more comments than are read (PDT-979): the oldest are left out of `comments`.
    pub truncated: bool,
    pub reviews: Vec<ReviewOut>,
    /// Comments and reviews by people who aren't collaborators on the repository, left out (PDT-202: the ticket's
    /// timeline in PDT shows them).
    #[serde(skip_serializing_if = "is_zero")]
    pub left_out: u32,
    /// How to read the fenced blocks: the title, and bots' comments and reviews, came from outside PDT (a bot can
    /// relay what anyone wrote).
    pub outside_text: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

pub struct ChangeRequestView;

impl Action for ChangeRequestView {
    type Input = ViewInput;
    type Output = ViewOutput;

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_view", "Read a pull request with its comments and reviews")
                .read_only()
                .open_world(),
            "View the pull request",
            "The session's pull request (or one by number or branch) on the project's forge: its state, whether it \
             can merge, and every comment and review by the repository's collaborators and bots (others' are left \
             out: `leftOut` counts them; the title and bots' text are fenced as outside input). Review comments have an id to answer with `change_request_comment`'s \
             `replyTo`. A long-lived pull request's oldest comments can be left out (`truncated` says so): GitHub's \
             newest 1,000 conversation comments and 1,000 review comments are read, GitLab's newest 1,000 discussions.",
        )
    }

    fn approval_title(&self, i: &ViewInput) -> String {
        i.number.map_or_else(|| "read the pull request".into(), |n| format!("read pull request #{n}"))
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: ViewInput) -> BoxFut<'a, Result<ViewOutput, String>> {
        Box::pin(async move {
            let h = here(cx).await?;
            let pr = h.change_request(i.number, i.branch).await?;
            let n = pr.number;
            let pdt_forge::ChangeComments { comments, truncated } = h.call(move |f, r| f.change_comments(r, n)).await?;
            let reviews = h.call(move |f, r| f.change_reviews(r, n)).await?;
            let left_out = u32::try_from(
                comments.iter().filter(|c| !(c.collaborator || c.is_bot)).count()
                    + reviews.iter().filter(|r| !(r.collaborator || r.is_bot)).count(),
            )
            .unwrap_or(u32::MAX);
            // A bot's text is outside text (PDT-415), whatever its role: it can relay what an outsider wrote.
            let fence = pdt_core::fence::Fence::random();
            let fenced = |bot: bool, body: String| if bot { fence.wrap(&body) } else { body };
            let comments: Vec<CommentOut> = comments
                .into_iter()
                .filter(|c| c.collaborator || c.is_bot)
                .map(|c| {
                    let mut out = CommentOut::new(c, &fence);
                    out.body = fenced(out.bot, out.body);
                    out
                })
                .collect();
            let reviews: Vec<ReviewOut> = reviews
                .into_iter()
                .filter(|r| r.collaborator || r.is_bot)
                .map(|r| ReviewOut {
                    id: r.id,
                    author: r.author,
                    state: r.state,
                    body: fenced(r.is_bot, r.body),
                    url: r.url,
                })
                .collect();
            Ok(ViewOutput {
                number: pr.number,
                url: pr.url,
                // Anyone can open a pull request, and its number can be any (PDT-645): its title is outside text.
                title: fence.wrap(&pr.title),
                state: name_of(&pr.state),
                draft: pr.draft,
                base_branch: pr.base_branch,
                head_sha: pr.head_sha,
                mergeable: name_of(&pr.mergeable),
                behind: pr.behind,
                auto_merge: pr.auto_merge,
                in_merge_queue: pr.in_merge_queue,
                left_out,
                comments,
                truncated,
                reviews,
                outside_text: fence.note(),
            })
        })
    }
}

// ---- change_request_diff

/// The most diff text [`ChangeRequestDiff`] gives (characters); the files after it are listed without their diff.
pub const MAX_DIFF: usize = 150_000;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffInput {
    /// The pull request's number.
    pub number: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileOut {
    /// Fenced: whoever pushed the commits named the file (git allows spaces and newlines in a name).
    pub path: String,
    /// `added`, `modified`, `removed`, `renamed`, …
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
    /// Fenced, as `path`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffOutput {
    pub number: u32,
    pub url: String,
    /// Fenced: whoever opened the pull request wrote it.
    pub title: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub draft: bool,
    pub base_branch: String,
    pub head_sha: String,
    /// `mergeable`, `conflicting` or `unknown`.
    pub mergeable: String,
    pub files: Vec<DiffFileOut>,
    /// Every file's diff, one `diff --git` block each, fenced (it is outside input). A binary file, or one too large
    /// for the forge to show, says so instead.
    pub diff: String,
    /// The diff was cut at [`MAX_DIFF`] characters: the later files are in `files` only.
    pub truncated: bool,
    /// How to read the fenced blocks.
    pub outside_text: String,
}

/// The files' diffs as one text, at most `max` characters (whole files only), and whether some were left out.
pub(crate) fn diff_text(files: &[pdt_forge::ChangeFile], max: usize) -> (String, bool) {
    let mut out = String::new();
    for f in files {
        let from = f.previous_path.as_deref().unwrap_or(&f.path);
        let mut block = format!("diff --git a/{from} b/{} ({}, +{} -{})\n", f.path, f.status, f.additions, f.deletions);
        match f.patch.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => {
                block.push_str(p);
                block.push('\n');
            }
            None if f.status == "renamed" && f.additions + f.deletions == 0 => block.push_str("(renamed only)\n"),
            None => block.push_str("(no diff: a binary file, or too large for the forge to show)\n"),
        }
        if out.chars().count() + block.chars().count() > max {
            return (out, true);
        }
        out.push_str(&block);
    }
    (out, false)
}

pub struct ChangeRequestDiff;

impl Action for ChangeRequestDiff {
    type Input = DiffInput;
    type Output = DiffOutput;

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_diff", "Read a pull request's diff through the forge")
                .read_only()
                .open_world(),
            "Read a pull request's diff",
            "A pull request of the project's repository by number, read through the forge's API (nothing is checked \
             out or run): its state, base, head commit, whether it can merge, its files and their diffs. The title, \
             the files' names and the diff are fenced as outside input.",
        )
    }

    fn approval_title(&self, i: &DiffInput) -> String {
        format!("read pull request #{}'s diff", i.number)
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: DiffInput) -> BoxFut<'a, Result<DiffOutput, String>> {
        Box::pin(async move {
            let h = here(cx).await?;
            let pr = h.change_request(Some(i.number), None).await?;
            let n = pr.number;
            let files = h.call(move |f, r| f.change_request_files(r, n)).await?;
            let (diff, truncated) = diff_text(&files, MAX_DIFF);
            // A pull request from outside is outside input (PDT-202): what its author wrote is fenced.
            let fence = pdt_core::fence::Fence::random();
            Ok(DiffOutput {
                outside_text: fence.note(),
                number: pr.number,
                url: pr.url,
                title: fence.wrap(&pr.title),
                state: name_of(&pr.state),
                draft: pr.draft,
                base_branch: pr.base_branch,
                head_sha: pr.head_sha,
                mergeable: name_of(&pr.mergeable),
                files: files
                    .into_iter()
                    .map(|f| DiffFileOut {
                        path: fence.wrap(&f.path),
                        status: f.status,
                        additions: f.additions,
                        deletions: f.deletions,
                        previous_path: f.previous_path.as_deref().map(|p| fence.wrap(p)),
                    })
                    .collect(),
                diff: fence.wrap(&diff),
                truncated,
            })
        })
    }
}

// ---- change_request_comment

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommentInput {
    /// Markdown.
    pub body: String,
    /// The pull request's number; the session's branch's when left out.
    #[serde(default)]
    pub number: Option<u32>,
    /// A review comment's id (`change_request_view`): the comment answers it in its thread instead of going on the
    /// conversation.
    #[serde(default)]
    pub reply_to: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Posted {
    /// The new comment's URL.
    pub url: String,
}

pub struct ChangeRequestComment;

impl Action for ChangeRequestComment {
    type Input = CommentInput;
    type Output = Posted;

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_comment", "Comment on a pull request or answer a review comment")
                .open_world()
                .public(),
            "Comment on the pull request",
            "Adds a comment to the session's pull request (or one by number), or with `replyTo` answers a review \
             comment in its thread. It is posted as the user's GitHub login.",
        )
    }

    fn check(&self, i: &CommentInput) -> Result<(), String> {
        if i.body.trim().is_empty() { Err("the comment is empty".into()) } else { Ok(()) }
    }

    fn pin<'a>(&'a self, cx: &'a ActionCx<'a>, args: &'a mut Value) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pin_number(cx, args))
    }

    fn approval_title(&self, i: &CommentInput) -> String {
        match i.reply_to {
            Some(c) => format!("answer review comment {c}"),
            None => "comment on the pull request".into(),
        }
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: CommentInput) -> BoxFut<'a, Result<Posted, String>> {
        Box::pin(async move {
            self.check(&i)?;
            let h = here(cx).await?;
            let n = match i.number {
                Some(n) => n,
                None => h.change_request(None, None).await?.number,
            };
            let body = i.body;
            let url = match i.reply_to {
                Some(c) => h.call(move |f, r| f.reply_review_comment(r, n, c, &body)).await?,
                None => h.call(move |f, r| f.comment_change_request(r, n, &body)).await?,
            };
            Ok(Posted { url })
        })
    }
}

// ---- change_request_open

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenInput {
    pub title: String,
    /// Markdown: what changed and why, and how it was checked.
    #[serde(default)]
    pub body: String,
    /// The branch it merges into; the ticket attempt's base when left out.
    #[serde(default)]
    pub base: Option<String>,
    /// Open it as a draft.
    #[serde(default)]
    pub draft: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenOutput {
    pub number: u32,
    pub url: String,
    pub branch: String,
    pub base: String,
    /// The branch already had an open pull request: that one, nothing new was opened.
    pub existing: bool,
}

pub struct ChangeRequestOpen;

impl Action for ChangeRequestOpen {
    type Input = OpenInput;
    type Output = OpenOutput;

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("change_request_open", "Open a pull request for the session's branch").open_world().public(),
            "Open a pull request",
            "Opens a pull request from the session's branch (push it first) into the ticket attempt's base branch, or \
             `base` (another base than the attempt's asks the user first), with a title and a Markdown body; `draft` \
             opens it as a draft. A branch that already has an open one gets that one back. It is opened as the user's \
             GitHub login.",
        )
    }

    fn check(&self, i: &OpenInput) -> Result<(), String> {
        if i.title.trim().is_empty() { Err("the pull request needs a title".into()) } else { Ok(()) }
    }

    fn approval_title(&self, i: &OpenInput) -> String {
        match i.base.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            Some(b) => format!("open a pull request into {b}: {}", i.title.trim()),
            None => format!("open a pull request: {}", i.title.trim()),
        }
    }

    /// A base other than the ticket attempt's asks the user each time (PDT-883): Merge would merge into it.
    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a OpenInput) -> BoxFut<'a, Result<Approval, String>> {
        Box::pin(async move {
            let Some(base) = i.base.as_deref().map(str::trim).filter(|b| !b.is_empty()) else {
                return Ok(Approval::Policy);
            };
            let h = here(cx).await?;
            Ok(match &h.attempt {
                Some(a) if a.attempt.base_branch != base => Approval::EachTime,
                _ => Approval::Policy,
            })
        })
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: OpenInput) -> BoxFut<'a, Result<OpenOutput, String>> {
        Box::pin(async move {
            self.check(&i)?;
            let h = here(cx).await?;
            if !h.own_branch {
                return Err("only the session working on the branch opens its pull request".into());
            }
            let branch = h.branch(None)?;
            let base = i
                .base
                .map(|b| b.trim().to_string())
                .filter(|b| !b.is_empty())
                .or_else(|| h.attempt.as_ref().map(|a| a.attempt.base_branch.clone()))
                .ok_or("this session has no ticket attempt: name the `base` branch")?;
            if base == branch {
                return Err(format!("{branch} can't merge into itself: name another `base`"));
            }
            let on = branch.clone();
            if let Some(pr) = h.call(move |f, r| f.change_request(r, &on)).await?.filter(|p| p.state == PrState::Open) {
                return Ok(OpenOutput { number: pr.number, url: pr.url, branch, base: pr.base_branch, existing: true });
            }
            let new = NewChangeRequest {
                head: branch.clone(),
                base: base.clone(),
                title: i.title.trim().to_string(),
                body: i.body,
                draft: i.draft,
            };
            let opened = h.call(move |f, r| f.open_change_request(r, &new)).await?;
            // PDT tracks it (CI, notices, Merge…) from now, not from the next poll.
            if let Some(a) = &h.attempt {
                crate::github::refresh_attempt(cx.st, a).await;
            }
            Ok(OpenOutput { number: opened.number, url: opened.url, branch, base, existing: false })
        })
    }
}

// ---- change_request_merge

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeInput {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeOutput {
    pub number: u32,
    /// `queued`: set to merge (auto-merge or the merge queue); `merged`; `already`: it was set to merge already;
    /// `waitingForCi`: CI on its head hasn't passed yet.
    pub outcome: String,
    pub message: String,
}

pub struct ChangeRequestMerge;

impl Action for ChangeRequestMerge {
    type Input = MergeInput;
    type Output = MergeOutput;

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new(
                "change_request_merge",
                "Ask again for the merge of the session's pull request after it dropped out (a merge queue, failed CI)",
            )
            .open_world(),
            "Merge the pull request again",
            "Sets the session's ticket attempt's pull request to merge again (auto-merge, back into the merge \
             queue, or merged once CI passes where the repository has no auto-merge) once you have fixed and pushed what made it drop out. Only for a pull request that was already \
             set to merge: the user or the project's workflow decides the first merge. The project's merge policy \
             applies (it may wait for CI on the push).",
        )
    }

    fn approval_title(&self, _: &MergeInput) -> String {
        "set the pull request to merge again".into()
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, _: MergeInput) -> BoxFut<'a, Result<MergeOutput, String>> {
        Box::pin(async move {
            let h = here(cx).await?;
            let info = h.attempt.as_ref().ok_or("only a ticket attempt's own session can merge its pull request")?;
            crate::github::refresh_attempt(cx.st, info).await;
            let pr = crate::github::watched_pr(cx.st, &info.attempt.id)
                .filter(|p| p.state == PrState::Open)
                .ok_or(format!("{} has no open pull request", info.attempt.branch))?;
            // Read again: the refresh may have recorded auto-merge or the queue.
            let info = cx
                .st
                .store
                .get_attempt(&info.attempt.id)
                .await
                .map_err(crate::workflow::err)?
                .ok_or("the attempt is gone")?;
            if !crate::github::merge_requested(&info, &pr) {
                return Err(format!(
                    "PR #{} was never set to merge (or someone took it out by hand): the user merges it (Merge… on the \
                     ticket), or the project's workflow does",
                    pr.number
                ));
            }
            let n = pr.number;
            if pr.auto_merge || pr.in_merge_queue {
                let message = format!("PR #{n} is set to merge already");
                return Ok(MergeOutput { number: n, outcome: "already".into(), message });
            }
            match crate::review::merge_attempt(cx.st, &info.attempt.id, &MergeRequest::default(), Merger::Automated)
                .await
                .map_err(|e| e.message().to_string())?
            {
                Ok(r) => {
                    let (outcome, message) = match r.outcome {
                        MergeOutcome::Merged => ("merged", format!("PR #{n} merged")),
                        MergeOutcome::Queued => ("queued", format!("PR #{n} is set to merge again")),
                    };
                    Ok(MergeOutput { number: n, outcome: outcome.into(), message })
                }
                Err(r) if r.code == "ci_pending" => {
                    // Still set to merge, so CI passing merges it (PR notices, PDT-104; PDT itself, PDT-297).
                    if let Err(e) = cx.st.store.set_attempt_merge_requested(&info.attempt.id).await {
                        tracing::warn!(attempt = %info.attempt.id, error = %e, "could not record a merge waiting for CI");
                    }
                    let message = format!(
                        "{}. Ask again once CI on the push passes (`ci_runs`); PDT also sets it to merge when it \
                         passes and no workflow step is on the ticket",
                        r.reason
                    );
                    Ok(MergeOutput { number: n, outcome: "waitingForCi".into(), message })
                }
                Err(r) => Err(r.reason),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every tool the PM has that changes a pull request or an issue is titled by each call, and its calls have a title.
    #[test]
    fn the_pms_edit_tools_title_each_call() {
        let mut titled = 0;
        for a in ForgeTools.actions() {
            let d = a.decl();
            assert_eq!(a.titles_calls(), d.pm && !d.read_only, "{}", d.name);
            let title = [json!({"number": 7}), json!({"number": 7, "comment": "c"})]
                .iter()
                .find_map(|args| ForgeTools.approval_title(d.name, args));
            assert_eq!(title.is_some(), a.titles_calls(), "{}: {title:?}", d.name);
            titled += usize::from(a.titles_calls());
        }
        assert_eq!(titled, 7);
    }

    #[test]
    fn names_are_trimmed_and_given_once() {
        let given = [" al ".into(), "@al".into(), "".into(), "o/core".into()];
        assert_eq!(names(&given), ["al", "o/core"]);
    }
}
