//! The tools a workflow step's agent works with: its ticket, its outcome, questions and comments.

use super::*;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetTicket {
    /// A ticket key (`ABC-12`) or id. Leave it out for this session's ticket.
    #[serde(default)]
    ticket: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SubmitOutcome {
    /// One of the outcomes this step allows.
    pub outcome: String,
    /// What you did and found, in a few sentences: the next step (or the user) reads it.
    pub summary: String,
    /// Line comments on the attempt's changes (a review's findings).
    #[serde(default)]
    pub comments: Vec<OutcomeComment>,
    /// Fields the step's prompt asks for (an issue number, a ticket key), for the workflow's later steps.
    #[serde(default)]
    pub data: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AskUser {
    /// Short, concrete questions; give choices where a few answers are likely.
    questions: Vec<Question>,
    /// Whether the ticket waits for the answers: by default (true) its pull request doesn't merge and it doesn't move
    /// to Done until the user answers, even after your step ends. False for a question that is only nice to have.
    #[serde(default)]
    blocking: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddTicketComment {
    /// Markdown. It is recorded as the agent's (`NewComment` without `by`: an agent never writes as the user).
    body: String,
    /// A ticket key or id; this session's ticket when left out.
    #[serde(default)]
    ticket: Option<String>,
    /// Files to attach to the comment (images show in it, text files as links): absolute local paths (images: PNG,
    /// JPEG, GIF, WebP up to 10 MB; UTF-8 text such as .txt, .log, .md, .json, .csv, .yaml, .toml up to 1 MB), or
    /// `pasted:1` for the newest image the user pasted into
    /// this conversation (`pasted:2` the one before). Never secrets: dotfiles and key folders are refused.
    #[serde(default)]
    files: Vec<String>,
}

pub(super) fn defs() -> Vec<Tool> {
    vec![
        Tool {
            decl: ToolDecl::new("get_ticket", "Read the ticket, its comments and attempt").read_only().pm(),
            title: "Get the ticket",
            description: "The ticket this session works on (or another, by key): description, stage, links, attempts, \
                          comments, attachments (each with a local file path to open), linked documents, the outcomes \
                          earlier agent steps submitted, and, in a workflow step, what the step allows.",
            schema: schema::<GetTicket>,
        },
        Tool {
            decl: ToolDecl::new("submit_outcome", "Finish the step with an outcome and a summary").pm(),
            title: "Submit the step's outcome",
            description: "Ends this session's workflow step with one of the outcomes it allows; PDT moves the work on \
                          from it. Give a short summary, line comments for a review, and `data` when the step's prompt asks for fields.",
            schema: schema::<SubmitOutcome>,
        },
        Tool {
            decl: ToolDecl::new("ask_user", "Ask you questions (they wait in the Inbox)").pm(),
            title: "Ask the user",
            description: "Puts questions in the user's Inbox. Their answers come back as a message; end your turn \
                          after asking. In a workflow step the step waits for them instead of stalling. Keep each \
                          `question` to one line (at most 120 characters); put the background in `context` \
                          (Markdown), each option's meaning and trade-offs in its choice's `description`, and the \
                          choice you recommend in `recommended` with `why`. A question on a ticket holds its merge and \
                          its move to Done until it is answered; set `blocking: false` for one that is only nice to \
                          have.",
            schema: schema::<AskUser>,
        },
        Tool {
            decl: ToolDecl::new("add_ticket_comment", "Comment on the ticket").pm(),
            title: "Comment on the ticket",
            description: "Adds a comment to the ticket's timeline (this session's ticket unless you name one), with \
                          files attached by local path if you give `files` (a screenshot shows in the comment). The PM's comment on \
                          a ticket being worked on reaches its agent, so the user confirms it unless the project lets \
                          the PM act.",
            schema: schema::<AddTicketComment>,
        },
        Tool {
            decl: ToolDecl::new("add_review_comment", "Comment on a line of the attempt's changes"),
            title: "Comment on a line",
            description: "Adds a line comment to the attempt's changes (the Changes view), on the file as it is in \
                          the attempt's worktree.",
            schema: schema::<OutcomeComment>,
        },
    ]
}

pub(super) async fn call(cx: &Cx<'_>, name: &str, a: Value) -> Result<Value, String> {
    let st = cx.st;
    match name {
        "get_ticket" => {
            let a: GetTicket = args(a)?;
            let id = ticket_for(cx, a.ticket.as_deref()).await?;
            get_ticket(cx, &id).await
        }
        "submit_outcome" => {
            let a: SubmitOutcome = args(a)?;
            crate::workflow::agent::submit_outcome(st, cx.session, a).await
        }
        "ask_user" => {
            let a: AskUser = args(a)?;
            crate::workflow::agent::ask_user(st, cx.session, a.questions, a.blocking.unwrap_or(true)).await
        }
        "add_ticket_comment" => {
            let a: AddTicketComment = args(a)?;
            let id = ticket_for(cx, a.ticket.as_deref()).await?;
            let mut body = valid_comment(&a.body).map_err(|e| api(e.into()))?;
            confirm_pm_comment(cx, name, &id).await?;
            let by = agent_by(st, cx.session).await;
            let read = crate::ticket_attachments::read_files(st, cx.session, &a.files).await?;
            let attached = crate::ticket_attachments::attach_read(st, &id, read, &by).await?;
            // Its run, and whether its session reads outside input: then it is outside text (PDT-963).
            let mut data = crate::untrusted::comment_origin(st, cx.session).await;
            if !attached.is_empty() {
                let refs: Vec<String> = attached.iter().map(|a| a.markdown()).collect();
                body = format!("{body}\n\n{}", refs.join("\n"));
                data.insert("attachments".into(), json!(attached.iter().map(|a| &a.id).collect::<Vec<_>>()));
            }
            let data = (!data.is_empty()).then_some(Value::Object(data));
            let e = st.store.add_comment_by(&id, &body, by, data, now_ms()).await.map_err(store)?.ok_or(TICKET_GONE)?;
            let ids: Vec<String> = attached.iter().map(|a| a.id.clone()).collect();
            st.store.set_attachments_event(&ids, &e.id).await.map_err(store)?;
            let key = st.store.get_ticket(&id).await.map_err(store)?.map(|t| t.summary.key);
            Ok(json!({"commented": true, "eventId": e.id, "key": key,
                      "attachments": crate::ticket_attachments::attached_json(st, &attached)}))
        }
        "add_review_comment" => {
            let a: OutcomeComment = args(a)?;
            let c = add_review_comment(cx, &a).await?;
            Ok(json!({"commented": true, "commentId": c.id, "file": c.path, "line": c.line}))
        }
        other => Err(format!("no tool is called {other}")),
    }
}

/// The changes `get_ticket` lists as a ticket's history, and how many (the newest).
const HISTORY: &[EventKind] = &[
    EventKind::Created,
    EventKind::Edited,
    EventKind::Moved,
    EventKind::Linked,
    EventKind::Unlinked,
    EventKind::Parted,
    EventKind::Waiting,
    EventKind::Started,
    EventKind::Merged,
    EventKind::Abandoned,
];

const HISTORY_LEN: u32 = 50;

/// Who made an event and when, for `get_ticket`: `by` is the agent's persona (`agent` when it had none or nothing is
/// known), `user` or `system`, with the agent's session and the ticket it works on (PDT-163).
fn who(e: &TicketEvent) -> Value {
    let mut v = json!({"by": e.actor, "at": e.created_at});
    if let Some(a) = &e.agent {
        if e.actor == Actor::Agent
            && let Some(p) = &a.persona
        {
            v["by"] = json!(p);
        }
        v["sessionId"] = json!(a.session_id);
        if let Some(t) = &a.from_ticket {
            v["fromTicket"] = json!(t);
        }
    }
    v
}

async fn get_ticket(cx: &Cx<'_>, id: &str) -> Result<Value, String> {
    let st = cx.st;
    let Json(ticket) =
        crate::tickets::get_one(State(st.clone()), crate::extract::ApiPath(id.to_string())).await.map_err(api)?;
    let fence = pdt_core::fence::Outside::new();
    let mut untrusted = crate::untrusted::OutsideRuns::default();
    let (comments, fenced_comments) = comments_of(st, id, &fence, &mut untrusted).await?;
    let history: Vec<Value> = st
        .store
        .events_of(id, HISTORY, HISTORY_LEN)
        .await
        .map_err(store)?
        .iter()
        .map(|e| {
            let mut v = who(e);
            v["kind"] = json!(e.kind);
            if let Some(Value::Object(mut d)) = e.data.clone() {
                d.remove("agent");
                if !d.is_empty() {
                    v["data"] = Value::Object(d);
                }
            }
            v
        })
        .collect();
    let (outcomes, fenced_outcomes) = outcomes_of(st, id, &fence, &mut untrusted).await?;
    // Agents' questions to the user still open (PDT-628): a blocking one holds the merge and the move to Done.
    let (open, fenced_questions) = open_questions(st, id, &fence).await?;
    let step = match st.store.active_agent_step(&cx.session.id).await.map_err(store)? {
        Some(a) if a.ticket_id.as_deref() == Some(id) => {
            json!({"persona": a.persona_name, "outcomes": a.outcomes, "state": a.state})
        }
        _ => Value::Null,
    };
    // An external ticket's title and description are what someone outside PDT wrote (an imported issue, PDT-202,
    // PDT-415): fenced. Linked issues' titles (PDT-536) and the documents' titles are outside text on any ticket.
    let external = ticket.summary.source == TicketSource::External;
    let outside = external.then(|| (fence.wrap(&ticket.summary.title), fence.wrap(&ticket.description)));
    let attachments = attachments_of(st, id, external.then_some(&fence)).await?;
    let ticket_project = ticket.summary.project_id.clone();
    let mut v = serde_json::to_value(ticket).map_err(|e| e.to_string())?;
    let issues = super::issue_links::fence_titles(&mut v["external"], &fence);
    let related = fence_related(st, &mut v, &fence).await?;
    if let Some((title, description)) = outside {
        v["title"] = json!(title);
        v["description"] = json!(description);
    }
    let documents: Vec<Value> = crate::documents::routes::for_agent(st, id)
        .await
        .map_err(api)?
        .into_iter()
        .map(|mut d| {
            if let Some(t) = d["title"].as_str() {
                d["title"] = json!(fence.wrap(t));
            }
            d
        })
        .collect();
    let mut fenced = vec![];
    if external {
        fenced.push(
            "This ticket came from outside PDT, so its title and description (and any text file attached to it) are \
             in such blocks.",
        );
    }
    if related {
        fenced.push(
            "Related tickets (its parent, parts, links and overlaps) that came from outside PDT have their titles in \
             such blocks.",
        );
    }
    if issues {
        fenced.push("Its linked issues' titles are what their trackers say, so they are in such blocks.");
    }
    if fenced_comments {
        fenced.push(
            "Comments written by a workflow run that outside input started (an issue, a webhook), or by an agent that \
             read such input, can quote it, so they are in such blocks.",
        );
    }
    if fenced_outcomes {
        fenced.push(
            "Outcomes an agent step handed in, in a workflow run that outside input started, can be steered by it, so \
             their summaries and comments are in such blocks.",
        );
    }
    if fenced_questions {
        fenced.push(
            "Open questions an agent asked from a session or workflow run that read outside input can be steered by \
             it, so they are in such blocks.",
        );
    }
    if !documents.is_empty() {
        fenced.push("Its documents' titles are written by whoever can edit them, so they are in such blocks.");
    }
    let mut v = fence.noted_with(v, &format!("{} (The tags are not part of them.)", fenced.join(" ")));
    if !attachments.is_empty() {
        v["attachments"] = json!(attachments);
        v["attachmentsNote"] = json!(
            "The ticket has attachments: open the images and files that matter (each `path` is a local file you can \
             read; an image opens with your file-reading or image-viewing tool)."
        );
    }
    if !documents.is_empty() {
        v["documents"] = json!(documents);
        v["documentsNote"] = json!(
            "Documents are linked to this ticket. Read its design doc (and any other that matters) before you start: \
             doc_read gives a doc as Markdown, sheet_read a sheet's cells."
        );
    }
    // What the project lets agents do to documents without asking (PDT-618); nothing for a session that reads outside
    // input, which always asks (PDT-646).
    let docs = st.store.get_project_settings(&ticket_project).await.map_err(store)?.policy.agent_documents;
    let docs =
        if crate::untrusted::triaging(st, cx.session).await { pdt_core::policy::AgentDocuments::Off } else { docs };
    if let Some(note) = documents_unasked_note(docs) {
        v["documentsWithoutAsking"] = json!(docs);
        v["documentsWithoutAskingNote"] = json!(note);
    }
    if let Some(project) = st.store.get_project(&ticket_project).await.map_err(store)? {
        let areas = crate::overlap::project_areas(st, &project).await.areas;
        if !areas.is_empty() {
            let list: Vec<Value> = areas.iter().map(|a| json!({"name": a.name, "paths": a.paths})).collect();
            v["projectAreas"] = json!(list);
            v["areasNote"] = json!(
                "`areas` are the parts of the project the ticket touches, from `projectAreas` (each with the files it \
                 covers). \"Pick up tickets\" keeps tickets in the same busy areas from running at once, so a ticket \
                 without them is a guess."
            );
        }
    }
    if !open.is_empty() {
        v["openQuestions"] = json!(open);
        v["openQuestionsNote"] = json!(
            "Agents asked the user these and the user hasn't answered yet. A `blocking` one holds the ticket's merge \
             and its move to Done until it is answered: say so in your outcome, and whether your work depends on it."
        );
    }
    v["comments"] = json!(comments);
    v["history"] = json!(history);
    v["outcomes"] = json!(outcomes);
    if !step.is_null() {
        v["step"] = step;
    }
    Ok(v)
}

/// The titles of the ticket's related tickets that are External in `fence`'s blocks (PDT-938): its parent, parts, links
/// and overlaps, as every other tool fences an external ticket's title. Whether any was.
async fn fence_related(st: &AppState, v: &mut Value, fence: &pdt_core::fence::Outside) -> Result<bool, String> {
    let mut related = vec![("/parent".to_string(), "id")];
    for (list, id) in [("links", "id"), ("overlaps", "ticketId"), ("partList", "id")] {
        let n = v[list].as_array().map_or(0, Vec::len);
        related.extend((0..n).map(|i| (format!("/{list}/{i}"), id)));
    }
    let mut seen = std::collections::HashMap::new();
    let mut any = false;
    for (at, id) in related {
        let Some(t) = v.pointer_mut(&at) else { continue };
        let (Some(id), Some(title)) = (t[id].as_str(), t["title"].as_str()) else { continue };
        if crate::untrusted::external_ticket(st, id, &mut seen).await.map_err(api)? {
            t["title"] = json!(fence.wrap(title));
            any = true;
        }
    }
    Ok(any)
}

/// A ticket's comments for `get_ticket`, and whether any went in a block of `fence`: the outside ones, a workflow's or
/// an agent's
/// ([`crate::untrusted::OutsideRuns::comment`]).
async fn comments_of(
    st: &AppState,
    id: &str,
    fence: &pdt_core::fence::Outside,
    untrusted: &mut crate::untrusted::OutsideRuns,
) -> Result<(Vec<Value>, bool), String> {
    let (mut out, mut fenced) = (vec![], false);
    for e in st.store.events_of(id, &[EventKind::Comment], 1000).await.map_err(store)? {
        let Some(body) = &e.body else { continue };
        let outside = untrusted.comment(st, &e).await.map_err(store)?;
        fenced |= outside;
        let mut v = who(&e);
        v["body"] = json!(if outside { fence.wrap(body) } else { body.clone() });
        out.push(v);
    }
    Ok((out, fenced))
}

/// A ticket's outcomes for `get_ticket`, and whether any went in a block of `fence`: an agent's summary and line
/// comments, handed in in a run that outside input started (PDT-828: a PR Reviewer steered by the pull request's
/// text), or whose run is gone. The user's own outcomes are their word.
async fn outcomes_of(
    st: &AppState,
    id: &str,
    fence: &pdt_core::fence::Outside,
    untrusted: &mut crate::untrusted::OutsideRuns,
) -> Result<(Vec<Value>, bool), String> {
    let (mut out, mut fenced) = (vec![], false);
    for a in st.store.ticket_outcomes(id).await.map_err(store)? {
        let mut v = json!({"persona": a.persona_name, "outcome": a.outcome, "summary": a.summary,
                           "comments": a.comments, "by": if a.by_user { "user" } else { "agent" },
                           "at": a.updated_at});
        if !a.by_user && untrusted.run(st, &a.run_id).await.map_err(store)? {
            fenced |= fence.wrap_paths(&mut v, &["summary", "comments.*.body"]);
        }
        out.push(v);
    }
    Ok((out, fenced))
}

/// A ticket's open agent questions for `get_ticket`: who asked, when, the questions and whether they hold it; and
/// whether any went in a block of `fence`: those asked from a session or run that read outside input (PDT-993: a
/// locked-down agent in an outside-started run keeps `ask_user`).
async fn open_questions(
    st: &AppState,
    id: &str,
    fence: &pdt_core::fence::Outside,
) -> Result<(Vec<Value>, bool), String> {
    let (mut out, mut fenced) = (vec![], false);
    let mut untrusted = crate::untrusted::OutsideItems::default();
    for i in st.store.open_ticket_questions(&[id]).await.map_err(store)? {
        let by = match i.step_id.as_deref() {
            Some(step) => st.store.get_agent_step(step).await.map_err(store)?.map(|a| a.persona_name),
            None => None,
        };
        let mut v = json!({"by": by.unwrap_or_else(|| "agent".into()), "at": i.created_at,
                           "blocking": i.holds_ticket(), "questions": i.body.get("questions").cloned().unwrap_or_default()});
        if untrusted.read_outside(st, &i).await.map_err(api)? {
            fenced |= fence.wrap_paths(&mut v, &["questions"]);
        }
        out.push(v);
    }
    Ok((out, fenced))
}

/// What `get_ticket` tells an agent its project lets it do to documents without asking; None when it lets nothing.
fn documents_unasked_note(level: pdt_core::policy::AgentDocuments) -> Option<&'static str> {
    use pdt_core::policy::AgentDocuments;
    match level {
        AgentDocuments::Off => None,
        AgentDocuments::OwnTicket => Some(
            "This project lets you create documents linked to your own ticket, and edit and link the documents \
             linked to it, without asking: document_create, doc_edit, sheet_edit and document_link go through with \
             no prompt there. Other documents, and comment replies and resolves, still ask. The user sees each change \
             on the document and the ticket.",
        ),
        AgentDocuments::Project => Some(
            "This project lets you create documents linked to it or to your own ticket, and edit and link any \
             document linked to it, without asking: document_create, doc_edit, sheet_edit and document_link go \
             through with no prompt there. Other tickets' new documents, other projects' documents, and comment \
             replies and resolves still ask. The user sees each change on the document and the ticket.",
        ),
    }
}

/// A ticket's attachments for `get_ticket`: name, type, size, who added it and when, and the local file's path. On
/// an external ticket (`fence` given) a text file's content comes fenced as outside input instead of its path.
async fn attachments_of(
    st: &AppState,
    id: &str,
    fence: Option<&pdt_core::fence::Outside>,
) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for a in st.store.ticket_attachments(id).await.map_err(store)? {
        let path = crate::ticket_attachments::path_of(st, &a);
        let by = match (&a.agent, a.actor) {
            (Some(g), Actor::Agent) => g.persona.clone().unwrap_or_else(|| "agent".into()),
            (_, actor) => actor.as_str().to_string(),
        };
        let mut v = json!({"id": a.id, "name": a.name, "mediaType": a.media_type, "size": a.size, "by": by,
                           "at": a.created_at});
        match fence {
            Some(f) if !a.is_image() => {
                let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
                v["text"] = json!(f.wrap(&text));
            }
            _ => v["path"] = json!(path),
        }
        out.push(v);
    }
    Ok(out)
}

/// A review comment on the session's attempt's worktree, by its persona (or `agent`), already sent.
pub(crate) async fn add_review_comment(
    cx: &Cx<'_>,
    c: &OutcomeComment,
) -> Result<pdt_core::review::ReviewComment, String> {
    let st = cx.st;
    let attempt = match &cx.session.attempt_id {
        Some(a) => Some(a.clone()),
        None => st.store.active_agent_step(&cx.session.id).await.map_err(store)?.and_then(|a| a.attempt_id),
    };
    let attempt = attempt.ok_or("this session works on no attempt, so there are no changes to comment on")?;
    let info = st.store.get_attempt(&attempt).await.map_err(store)?.ok_or("the attempt is gone")?;
    let wt_id = info.attempt.worktree_id.clone().ok_or("the attempt has no worktree")?;
    let wt = st.store.get_worktree(&wt_id).await.map_err(store)?.ok_or("the attempt's worktree is gone")?;
    let end = c.end_line.unwrap_or(c.line).max(c.line);
    let file = crate::files::clean_path(&c.file).map_err(api)?;
    // A remote worktree's lines are read there, through its Files route: its path names no folder here (PDT-941).
    let text = match crate::exec::worktree_instance(st, &wt).await.map_err(api)? {
        Some(i) => {
            let op = crate::exec::FilesOp::Content { path: file.clone() };
            match crate::exec::files::<crate::files::FileContent>(st, &i, Some(wt.branch.clone()), op).await {
                Ok(f) => f.text.unwrap_or_default(),
                Err(e) => {
                    tracing::debug!(worktree = %wt.id, error = %e, "could not read the commented lines there");
                    String::new()
                }
            }
        }
        None => commented_text(std::path::PathBuf::from(&wt.path), file.clone()).await?,
    };
    let line_text: String = text
        .lines()
        .skip(usize::try_from(c.line.saturating_sub(1)).unwrap_or(0))
        .take(usize::try_from(end - c.line + 1).unwrap_or(1))
        .collect::<Vec<_>>()
        .join("\n");
    // The agent never sent these lines, so a long range is cut short rather than refused (PDT-1023).
    let line_text = pdt_core::text::head_bytes(&line_text, pdt_core::review::MAX_LINE_TEXT_BYTES).to_string();
    let input = NewReviewComment {
        path: file,
        side: CommentSide::New,
        line: c.line,
        end_line: Some(end),
        line_text,
        body: c.body.clone(),
        parent_id: None,
    };
    let author = cx.session.persona.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "agent".into());
    crate::review::add_comment(st, &wt_id, input, &author, true).await.map_err(api)
}

/// The text of `file` in the worktree `root`, read as the Files view reads it (PDT-891): a link that leads outside
/// the worktree or into `.git` is refused, and the file is read through a handle on the worktree. A missing or
/// unreadable file is empty (the comment may be on a deleted one).
async fn commented_text(root: std::path::PathBuf, file: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let refuse = || format!("{file} leads outside the worktree or into .git, so it can't be commented on");
        crate::files::contained(&root, &file).map_err(|_| refuse())?;
        let dir = crate::files::checkout_dir(&root).map_err(api)?;
        match dir.read_to_string(&file) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err(refuse()),
            Err(_) => Ok(String::new()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_review_comment_quotes_only_files_in_the_worktree() {
        let base = std::env::temp_dir().join(format!("pdt-review-quote-{}", uuid::Uuid::now_v7()));
        let (root, outside) = (base.join("wt"), base.join("home"));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(outside.join("credentials"), "secret\n").unwrap();
        assert_eq!(commented_text(root.clone(), "a.txt".into()).await.unwrap(), "one\ntwo\n");
        assert_eq!(commented_text(root.clone(), "gone.txt".into()).await.unwrap(), "", "a deleted file is empty");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("credentials"), root.join("notes.txt")).unwrap();
            std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
            std::fs::write(root.join(".git").join("config"), "[core]\n").unwrap();
            std::os::unix::fs::symlink(".git/config", root.join("cfg.txt")).unwrap();
            for bad in ["notes.txt", "linked/credentials", "cfg.txt"] {
                let e = commented_text(root.clone(), bad.into()).await.unwrap_err();
                assert!(e.contains("leads outside"), "{bad}: {e}");
            }
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn ask_user_takes_context_described_choices_and_a_recommendation() {
        let s = schema::<AskUser>().to_string();
        for want in ["\"context\"", "\"recommended\"", "\"why\"", "\"label\"", "\"description\"", "120 characters"] {
            assert!(s.contains(want), "missing {want} in {s}");
        }
        let a: AskUser = args(json!({"questions": [{"question": "Which?", "context": "Background.",
            "choices": [{"label": "A", "description": "Pros."}, "B"], "recommended": "A", "why": "Simpler."}]}))
        .unwrap();
        assert_eq!(a.questions[0].choices[1].label, "B");
        assert_eq!(a.questions[0].recommended.as_deref(), Some("A"));
        // The old shape still fits.
        let a: AskUser = args(json!({"questions": [{"question": "Which?", "choices": ["A", "B"]}]})).unwrap();
        assert_eq!(a.questions[0].choices[0].description, None);
        assert_eq!(a.blocking, None, "blocking unless the agent says otherwise");
        let a: AskUser = args(json!({"questions": [{"question": "Which?"}], "blocking": false})).unwrap();
        assert_eq!(a.blocking, Some(false));
        assert!(s.contains("\"blocking\""));
    }
}
