//! `issue_edit` (PDT-879): an issue's title, description, labels and assignees, and closing or reopening it, through
//! the project's forge. A session on a ticket edits the issues linked to that ticket (a public-posting call: a workflow
//! step runs it, elsewhere the user is asked); the PM edits any issue, with the user's yes to each call.

use super::action::{Action, ActionCx, Approval, ToolFace};
use super::forge::{here_in, tool};
use crate::workflow::catalog::BoxFut;
use pdt_core::github_issue::CloseReason;
use pdt_core::integration::ToolDecl;
use pdt_forge::IssueStateChange;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueEditInput {
    /// The issue's number.
    pub number: u64,
    /// The project (key or id) whose repository it is in; the session's when left out (the PM names one).
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// Markdown: the whole new description.
    #[serde(default)]
    pub body: Option<String>,
    /// Labels to add: the repository's own (any case). One it doesn't have is refused, with its labels close to it,
    /// never made.
    #[serde(default)]
    pub add_labels: Vec<String>,
    #[serde(default)]
    pub remove_labels: Vec<String>,
    /// Logins.
    #[serde(default)]
    pub add_assignees: Vec<String>,
    #[serde(default)]
    pub remove_assignees: Vec<String>,
    /// Close it: `completed` or `not_planned`.
    #[serde(default)]
    pub close: Option<String>,
    /// Reopen it.
    #[serde(default)]
    pub reopen: bool,
    /// Markdown: a comment saying why, posted once the rest is changed.
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IssueEditOutput {
    pub number: u64,
    pub url: String,
    pub closed: bool,
    pub labels: Vec<String>,
    /// The comment's URL, when one was posted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_url: Option<String>,
    /// Why the comment wasn't posted, though the rest was changed: post it with `issue_comment`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_error: Option<String>,
}

fn names(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in list.iter().map(|n| n.trim().trim_start_matches('@')).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    out
}

/// The close reason asked for: completed or not planned (a duplicate is closed by triage, which names the original).
fn close_reason(given: &str) -> Result<CloseReason, String> {
    match CloseReason::parse(given) {
        Some(r @ (CloseReason::Completed | CloseReason::NotPlanned)) => Ok(r),
        _ => Err(format!("close is `completed` or `not_planned`, not {}", given.trim())),
    }
}

impl IssueEditInput {
    fn edit(&self) -> Result<pdt_forge::IssueEdit, String> {
        let state = match (&self.close, self.reopen) {
            (Some(_), true) => return Err("close or reopen, not both".into()),
            (Some(c), false) => Some(IssueStateChange::Close(close_reason(c)?)),
            (None, true) => Some(IssueStateChange::Reopen),
            (None, false) => None,
        };
        if self.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
            return Err("an issue's title can't be empty".into());
        }
        // The forge would cut it (PDT-922).
        if let Some(n) = self.body.as_deref().map(|b| b.chars().count()).filter(|n| *n > pdt_forge::MAX_COMMENT) {
            return Err(format!(
                "the description is {n} characters; the most is {}: shorten it",
                pdt_forge::MAX_COMMENT
            ));
        }
        Ok(pdt_forge::IssueEdit {
            title: self.title.as_ref().map(|t| t.trim().to_string()),
            body: self.body.clone(),
            add_labels: names(&self.add_labels),
            remove_labels: names(&self.remove_labels),
            add_assignees: names(&self.add_assignees),
            remove_assignees: names(&self.remove_assignees),
            state,
        })
    }
}

/// The ticket the calling session works on: its attempt's, else its workflow step's.
async fn session_ticket(cx: &ActionCx<'_>) -> Option<String> {
    let s = cx.session?;
    if let Some(t) = &s.ticket {
        return Some(t.id.clone());
    }
    let step = s.persona.as_ref()?.step_id.as_ref()?;
    cx.st.store.get_agent_step(step).await.ok()??.ticket_id
}

/// Whether one of `links` is issue `number` of `repo` (by its key, `owner/name#12`, or its page).
fn links_to(links: &[pdt_store::StoredExternalLink], repo: &str, number: u64) -> bool {
    let key = format!("{repo}#{number}").to_lowercase();
    let pages = [format!("/{repo}/issues/{number}"), format!("/{repo}/-/issues/{number}")].map(|p| p.to_lowercase());
    links.iter().any(|l| {
        let url = l.url.trim_end_matches('/').to_lowercase();
        l.key.to_lowercase() == key || pages.iter().any(|p| url.ends_with(p.as_str()))
    })
}

/// How a call on issue `number` is put to the user, or why the session may not make it: the PM's every call asks; a
/// session on a ticket edits only the issues linked to it.
async fn access(cx: &ActionCx<'_>, number: u64, project: Option<&str>) -> Result<Approval, String> {
    let s = cx.session.ok_or("only an agent session can use this tool")?;
    if crate::pm::is_pm_session(cx.st, s).await {
        return Ok(Approval::EachTime);
    }
    let refused = || {
        format!(
            "issue #{number} isn't linked to this session's ticket: you edit only your ticket's issues (the PM edits \
             others, with the user's yes)"
        )
    };
    let ticket = session_ticket(cx).await.ok_or_else(refused)?;
    let links = cx.st.store.issue_links(&ticket).await.map_err(crate::workflow::err)?;
    let repo = here_in(cx, project).await?.repo();
    if links_to(&links, &repo, number) { Ok(Approval::Policy) } else { Err(refused()) }
}

pub struct IssueEdit;

impl Action for IssueEdit {
    type Input = IssueEditInput;
    type Output = IssueEditOutput;

    fn tool(&self) -> ToolFace {
        tool(
            ToolDecl::new("issue_edit", "Edit, label, assign, close or reopen an issue").open_world().public().pm(),
            "Edit an issue",
            "Changes an issue of the project's repository: its `title` and `body`, labels and assignees added or \
             removed, `close` (`completed` or `not_planned`; GitLab keeps no reason, so only `completed`) or `reopen`, \
             with an optional `comment` posted after the change to say why. A session on a ticket edits only the issues linked to it; the PM edits any issue, once the user \
             says yes.",
        )
    }

    fn check(&self, i: &IssueEditInput) -> Result<(), String> {
        let e = i.edit()?;
        let comment = i.comment.as_deref().is_some_and(|c| !c.trim().is_empty());
        if e == pdt_forge::IssueEdit::default() && !comment {
            return Err("nothing to change: give a title, body, labels, assignees, close, reopen or a comment".into());
        }
        Ok(())
    }

    fn approval_title(&self, i: &IssueEditInput) -> String {
        let n = i.number;
        let Ok(e) = i.edit() else { return format!("edit issue #{n}") };
        let mut parts = vec![];
        if e.title.is_some() || e.body.is_some() {
            parts.push(format!("edit issue #{n}"));
        }
        if !e.add_labels.is_empty() || !e.remove_labels.is_empty() {
            parts.push(format!("change issue #{n}'s labels"));
        }
        if !e.add_assignees.is_empty() || !e.remove_assignees.is_empty() {
            parts.push(format!("change who is assigned issue #{n}"));
        }
        match e.state {
            Some(IssueStateChange::Close(CloseReason::NotPlanned)) => {
                parts.push(format!("close issue #{n} as not planned"))
            }
            Some(IssueStateChange::Close(_)) => parts.push(format!("close issue #{n} as completed")),
            Some(IssueStateChange::Reopen) => parts.push(format!("reopen issue #{n}")),
            None => {}
        }
        if parts.is_empty() {
            return format!("comment on issue #{n}");
        }
        parts.join(", and ")
    }

    fn approval<'a>(&'a self, cx: &'a ActionCx<'a>, i: &'a IssueEditInput) -> BoxFut<'a, Result<Approval, String>> {
        Box::pin(access(cx, i.number, i.project.as_deref()))
    }

    fn run<'a>(&'a self, cx: &'a ActionCx<'a>, i: IssueEditInput) -> BoxFut<'a, Result<IssueEditOutput, String>> {
        Box::pin(async move {
            self.check(&i)?;
            access(cx, i.number, i.project.as_deref()).await?;
            let h = here_in(cx, i.project.as_deref()).await?;
            let n = i.number;
            let d = h.call(move |f, r| f.issue(r, n)).await?.ok_or(format!("there is no issue #{n}"))?;
            if d.change_request {
                return Err(format!("#{n} is a pull request: use the change_request_ tools"));
            }
            let edit = i.edit()?;
            // The change first, then the why (PDT-922): an edit that fails leaves no comment about it.
            let edited = edit != pdt_forge::IssueEdit::default();
            if edited {
                h.call(move |f, r| f.edit_issue(r, n, &edit)).await?;
            }
            let (mut comment_url, mut comment_error) = (None, None);
            if let Some(body) = i.comment.filter(|c| !c.trim().is_empty()) {
                match h.call(move |f, r| f.comment_issue(r, n, &body)).await {
                    Ok(url) => comment_url = Some(url),
                    Err(e) if edited => comment_error = Some(e),
                    Err(e) => return Err(e),
                }
            }
            let now = h.call(move |f, r| f.issue(r, n)).await?.ok_or(format!("issue #{n} is gone"))?;
            Ok(IssueEditOutput {
                number: n,
                url: now.issue.url,
                closed: now.closed,
                labels: now.issue.labels,
                comment_url,
                comment_error,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdt_core::issue_link::LinkOrigin;
    use pdt_store::StoredExternalLink;

    fn input() -> IssueEditInput {
        IssueEditInput {
            number: 12,
            project: None,
            title: None,
            body: None,
            add_labels: vec![],
            remove_labels: vec![],
            add_assignees: vec![],
            remove_assignees: vec![],
            close: None,
            reopen: false,
            comment: None,
        }
    }

    #[test]
    fn an_edit_needs_something_to_change_and_one_state() {
        assert!(IssueEdit.check(&input()).is_err());
        assert!(IssueEdit.check(&IssueEditInput { comment: Some("why".into()), ..input() }).is_ok());
        let both = IssueEditInput { close: Some("completed".into()), reopen: true, ..input() };
        assert!(IssueEdit.check(&both).unwrap_err().contains("not both"));
        let dup = IssueEditInput { close: Some("duplicate".into()), ..input() };
        assert!(IssueEdit.check(&dup).unwrap_err().contains("not_planned"));
        let long = IssueEditInput { body: Some("x".repeat(pdt_forge::MAX_COMMENT + 1)), ..input() };
        assert!(IssueEdit.check(&long).unwrap_err().contains("the most is"));
        let closing = IssueEditInput {
            close: Some("not_planned".into()),
            add_labels: vec!["wontfix".into(), "wontfix".into()],
            ..input()
        };
        assert_eq!(closing.edit().unwrap().add_labels, ["wontfix"]);
        assert_eq!(IssueEdit.approval_title(&closing), "change issue #12's labels, and close issue #12 as not planned");
    }

    #[test]
    fn a_linked_issue_is_found_by_key_or_page() {
        let link = |key: &str, url: &str| StoredExternalLink::new("t", "github", "c", key, url, LinkOrigin::Manual);
        let links = [link("o/r#12", "https://github.com/o/r/issues/12")];
        assert!(links_to(&links, "O/R", 12));
        assert!(!links_to(&links, "o/r", 1));
        assert!(!links_to(&links, "o/other", 12));
        let gitlab = [link("gitlab.com:team/app#3", "https://gitlab.com/team/app/-/issues/3")];
        assert!(links_to(&gitlab, "team/app", 3));
        assert!(!links_to(&gitlab, "team/app", 33));
    }
}
