//! `gate`: a human gate. It takes the port of the user's choice: one made ahead of time (`ahead`, e.g. Merge…'s
//! "finish once it merges", PDT-75) passes at once; otherwise it waits for an answer from the Inbox or the
//! API, or takes `unanswered` at once.

use crate::routes::now_ms;
use crate::workflow::catalog::{BoxFut, Category, KindSpec, NodeKind, Outcome, StepCx, parse, spec};
use pdt_core::inbox::{InboxChoice, InboxGroup, InboxKind};
use pdt_core::workflow::cond::{Condition, all};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

pub const UNANSWERED: &str = "unanswered";
pub const TIMEOUT: &str = "timeout";
pub const EVENT: &str = "event";

/// A choice made ahead of time: taken when every condition holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct Ahead {
    pub when: Vec<Condition>,
    pub choice: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Ask {
    /// Wait for an answer (`POST /api/workflow-runs/{run}/steps/{step}/answer`).
    #[default]
    Wait,
    /// Don't ask: take `unanswered` (something else asks, e.g. the merged banner).
    Skip,
}

/// Where the Inbox lists a waiting gate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GateInbox {
    /// Under Gates.
    #[default]
    Gate,
    /// Under Ready to accept, with Open changes beside the choices.
    Accept,
}

/// The choice an earlier step recommends (PDT-640: the PR Reviewer's `close`): the Inbox leads with it, Enter takes it,
/// and any other choice asks again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct Recommend {
    /// The choice, or a value `as` maps to one (`{{steps.review.outcome}}`). Empty or not a choice: none.
    #[serde(default)]
    #[ts(optional)]
    pub choice: Option<String>,
    /// Values of `choice` that name a choice by another word (`{"merge": "approve_merge"}`), or a list of them, the
    /// first one offered taken (`{"changes": ["request_changes", "hand_to_coder"]}`: one `when` leaves out).
    #[serde(default, rename = "as")]
    #[ts(rename = "as")]
    pub alias: std::collections::BTreeMap<String, AliasTo>,
    /// Who recommends it, as the Inbox says it ("Reviewer recommends: Close"). Default: "PDT".
    #[serde(default)]
    #[ts(optional)]
    pub by: Option<String>,
}

/// What a recommendation's value stands for: a choice, or choices in order of preference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(untagged)]
#[ts(export)]
pub enum AliasTo {
    One(String),
    Many(Vec<String>),
}

impl AliasTo {
    fn names(&self) -> &[String] {
        match self {
            AliasTo::One(c) => std::slice::from_ref(c),
            AliasTo::Many(c) => c,
        }
    }
}

impl Recommend {
    /// Whether it recommends anything (its choice filled in to something).
    fn given(&self) -> bool {
        self.choice.as_deref().is_some_and(|c| !c.trim().is_empty())
    }

    /// The choice of `choices` it names, if any: the first offered of those its value stands for.
    fn of<'a>(&self, choices: &'a [String]) -> Option<&'a String> {
        let v = self.choice.as_deref()?.trim();
        let one = [v.to_string()];
        let names = self.alias.get(v).map(AliasTo::names).unwrap_or(&one);
        names.iter().find_map(|n| choices.iter().find(|c| *c == n))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct GateConfig {
    #[schemars(extend("x-format" = "markdown"))]
    pub question: String,
    /// One port each.
    pub choices: Vec<String>,
    #[serde(default)]
    pub ahead: Vec<Ahead>,
    #[serde(default)]
    pub ask: Ask,
    /// How long to wait for an answer before taking `timeout`.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub timeout_ms: Option<u64>,
    /// Where the Inbox lists it while it waits.
    #[serde(default)]
    pub inbox: GateInbox,
    /// The ticket's pipeline stage while it waits (the Board's column).
    #[serde(default)]
    #[ts(optional)]
    pub pipeline_stage: Option<pdt_core::ticket::PipelineStage>,
    /// A choice that is the user's approval of the run's attempt: taking it records an approval at the branch head
    /// (as Approve does), which a project that requires one needs before an automated merge.
    #[serde(default)]
    #[ts(optional)]
    pub approve: Option<String>,
    /// The ticket it is about, when the run has none of its own (PDT-269: a pull request's ticket made by an earlier
    /// step): the Inbox shows it, and the user's note with their choice goes on it.
    #[serde(default)]
    #[ts(optional)]
    pub ticket: Option<String>,
    /// An event that makes the question moot (e.g. the attempt merging): it takes `event` and closes the Inbox item.
    /// Its conditions use `{{event.…}}` like a wait's.
    #[serde(default)]
    #[ts(optional)]
    pub event: Option<crate::workflow::nodes::wait::EventWait>,
    /// The Inbox item's title (`#12: Bump serde`); default: the step's title, or the question's first line.
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    /// The choice an earlier step recommends.
    #[serde(default)]
    #[ts(optional)]
    pub recommend: Option<Recommend>,
    /// Choices offered only when every condition holds (`{"ignore_version": [{"left": "{{trigger.author}}", "op":
    /// "eq", "right": "dependabot[bot]"}]}`); a choice not named is always offered. Its port stays either way.
    #[serde(default, rename = "when")]
    #[ts(rename = "when")]
    pub offer_when: std::collections::BTreeMap<String, Vec<Condition>>,
    /// A choice's button text (`{"full_ci_merge": "Run full CI, then merge"}`); default: its id as words.
    #[serde(default)]
    pub titles: std::collections::BTreeMap<String, String>,
    /// Choices the Inbox always asks again about before it takes them, even the recommended one (so never a single
    /// Enter), each with why, as the Inbox says it (`{"hand_to_coder": "Its Coder runs the pull request's code"}`).
    #[serde(default)]
    pub confirm: std::collections::BTreeMap<String, String>,
    /// A pull request whose CI the Inbox shows as it is when the user looks, not as it was when asked.
    #[serde(default)]
    #[ts(optional)]
    pub ci: Option<GateCi>,
}

/// The pull request a gate shows CI for: its repository, number and head branch (`{{trigger.repo}}`,
/// `{{trigger.number}}`, `{{trigger.headBranch}}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct GateCi {
    pub repo: String,
    #[ts(type = "number | string")]
    pub number: Value,
    pub branch: String,
}

impl GateCi {
    /// What the Inbox item keeps to read it (with the run's project, whose forge reads it), once filled in.
    fn body(&self, project: Option<&str>) -> Option<Value> {
        let number = match &self.number {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.trim().trim_start_matches('#').parse().ok(),
            _ => None,
        }?;
        let (repo, branch) = (self.repo.trim(), self.branch.trim());
        pdt_core::github_issue::valid_repo(repo)?;
        (!branch.is_empty() && !branch.contains("{{"))
            .then(|| json!({"repo": repo, "number": number, "branch": branch, "projectId": project}))
    }
}

impl GateConfig {
    /// The choices offered now: those whose `when` holds.
    fn offered(&self, ctx: &Value) -> Vec<String> {
        let offered: Vec<String> = self
            .choices
            .iter()
            .filter(|c| self.offer_when.get(c.as_str()).is_none_or(|w| all(w, ctx)))
            .cloned()
            .collect();
        // Never a question with no answer.
        if offered.is_empty() { self.choices.clone() } else { offered }
    }

    fn title(&self, choice: &str) -> String {
        match self.titles.get(choice).map(|t| t.trim()).filter(|t| !t.is_empty()) {
            Some(t) => t.to_string(),
            None => choice_title(choice),
        }
    }
}

pub struct Gate;

/// What the work came to before an Accept (PDT-1012): each step's latest outcome on the attempt (all the run's steps
/// when it has none), in the order they were last answered, as the Inbox lists a step's passes.
fn latest_passes(steps: &[pdt_core::workflow::agent::AgentStep], attempt: Option<&str>) -> Vec<Value> {
    let mut latest: Vec<&pdt_core::workflow::agent::AgentStep> = Vec::new();
    let answered =
        steps.iter().filter(|a| a.outcome.is_some() && attempt.is_none_or(|x| a.attempt_id.as_deref() == Some(x)));
    for a in answered {
        latest.retain(|b| b.node_id != a.node_id || b.updated_at > a.updated_at);
        if !latest.iter().any(|b| b.node_id == a.node_id) {
            latest.push(a);
        }
    }
    latest.sort_by_key(|a| a.updated_at);
    latest
        .iter()
        .map(|a| json!({"persona": a.persona_name, "outcome": a.outcome, "summary": a.summary, "at": a.updated_at}))
        .collect()
}

/// A choice as the Inbox's button says it: `merge_again` → "Merge again".
fn choice_title(choice: &str) -> String {
    let words = choice.replace('_', " ");
    let mut c = words.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

impl NodeKind for Gate {
    fn spec(&self) -> KindSpec {
        spec::<GateConfig, Value>(
            "gate",
            1,
            Category::Gate,
            "Ask the user",
            "A human gate: one port per choice. A choice made ahead of time passes at once; with `event`, that event \
             coming first takes `event`.",
            &[(UNANSWERED, "Not asked"), (TIMEOUT, "No answer in time")],
            true,
        )
    }

    fn ports(&self, config: &Value) -> Vec<String> {
        let c = parse::<GateConfig>(config).ok();
        let event = c.as_ref().is_some_and(|c| c.event.is_some());
        let mut out: Vec<String> = c.map(|c| c.choices).unwrap_or_default();
        out.extend([UNANSWERED.to_string(), TIMEOUT.to_string()]);
        if event {
            out.push(EVENT.to_string());
        }
        out
    }

    fn check(&self, config: &Value) -> Result<(), String> {
        let c: GateConfig = parse(config)?;
        if c.choices.is_empty() {
            return Err("a gate needs at least one choice".into());
        }
        if c.choices.iter().any(|x| [UNANSWERED, TIMEOUT, EVENT, "error"].contains(&x.as_str()) || x.trim().is_empty())
        {
            return Err("choices can't be empty, unanswered, timeout, event or error".into());
        }
        if let Some(e) = &c.event {
            e.check()?;
        }
        if let Some(a) = c.ahead.iter().find(|a| !c.choices.contains(&a.choice)) {
            return Err(format!("ahead names {}, which is not a choice", a.choice));
        }
        if let Some(a) = c.approve.as_ref().filter(|a| !c.choices.contains(a)) {
            return Err(format!("approve names {a}, which is not a choice"));
        }
        if let Some(x) =
            c.offer_when.keys().chain(c.titles.keys()).chain(c.confirm.keys()).find(|x| !c.choices.contains(x))
        {
            return Err(format!("when, titles or confirm names {x}, which is not a choice"));
        }
        let aliases = c.recommend.iter().flat_map(|r| r.alias.values().flat_map(AliasTo::names));
        if let Some(a) = aliases.into_iter().find(|a| !c.choices.contains(a)) {
            return Err(format!("recommend.as names {a}, which is not a choice"));
        }
        Ok(())
    }

    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>> {
        Box::pin(async move {
            let c: GateConfig = parse(&input)?;
            if let Some(a) = c.ahead.iter().find(|a| all(&a.when, cx.ctx)) {
                return Ok(Outcome::next(&a.choice, json!({"choice": a.choice, "answeredAhead": true})));
            }
            if c.ask == Ask::Skip {
                return Ok(Outcome::next(UNANSWERED, json!({"quiet": true})));
            }
            let choices = c.offered(cx.ctx);
            if cx.dry_run {
                return Ok(Outcome::would(UNANSWERED, format!("ask: {} ({})", c.question, choices.join(", "))));
            }
            crate::workflow::nodes::set_stage(cx, c.pipeline_stage).await;
            let ticket = cx.run.ticket_id.clone().or_else(|| {
                c.ticket.as_deref().map(str::trim).filter(|t| !t.is_empty() && !t.contains("{{")).map(String::from)
            });
            let group = match c.inbox {
                GateInbox::Gate => InboxGroup::Gate,
                GateInbox::Accept => InboxGroup::Accept,
            };
            // Plain text on one line (`#12: …` is no heading).
            let given = c.title.as_deref().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "));
            let title = match given.filter(|t| !t.is_empty()) {
                Some(t) => pdt_core::text::clip_words(&t, pdt_core::inbox::TITLE_CHARS),
                None => pdt_core::inbox::gate_title(&cx.node.title, &c.question),
            };
            let recommended = c.recommend.as_ref().and_then(|r| r.of(&choices));
            let mut body = json!({"question": c.question, "workflow": cx.workflow.name, "node": cx.node_title()});
            if let (Some(choice), Some(r)) = (recommended, &c.recommend) {
                let by = r.by.as_deref().map(str::trim).filter(|b| !b.is_empty()).unwrap_or("PDT");
                body["recommendation"] = json!({"choice": choice, "title": c.title(choice), "by": by});
            }
            if let Some(ci) = c.ci.as_ref().and_then(|ci| ci.body(cx.run.project_id.as_deref())) {
                body["ci"] = ci;
            }
            // Ready to accept says what the work came to: the Reviewer's and QA's word, not only the question.
            if group == InboxGroup::Accept {
                let steps = cx.st.store.agent_steps_of_run(&cx.run.id).await.map_err(crate::workflow::err)?;
                let passes = latest_passes(&steps, cx.run.attempt_id.as_deref());
                if !passes.is_empty() {
                    body["passes"] = json!(passes);
                }
            }
            // Enter takes the recommended choice, else the first; none when what was recommended isn't offered here,
            // so Enter never takes a choice (a merge) the recommendation was against.
            let dropped = recommended.is_none() && c.recommend.as_ref().is_some_and(Recommend::given);
            let primary = if dropped { None } else { recommended.or(choices.first()) };
            let item = cx
                .inbox_item(InboxKind::Gate, group, title, body)
                .ticket(ticket.clone())
                .attempt(cx.run.attempt_id.clone())
                .choices(
                    choices
                        .iter()
                        .map(|x| {
                            InboxChoice::new(x, c.title(x), Some(x) == primary)
                                .outward(cx.port_outward(x))
                                .recommended(Some(x) == recommended)
                                .confirm(c.confirm.get(x).cloned())
                        })
                        .collect(),
                );
            cx.st.store.open_inbox_item(&item).await.map_err(crate::workflow::err)?;
            let mut wait = json!({"answer": {"question": c.question, "choices": choices, "approve": c.approve,
                                             "ticket": ticket}});
            if let Some(e) = c.event {
                wait["event"] = e.wait();
            }
            Ok(Outcome::Wait {
                wait,
                until: c.timeout_ms.map(|ms| now_ms().saturating_add(i64::try_from(ms).unwrap_or(i64::MAX))),
                timeout_port: Some(TIMEOUT.into()),
                output: Value::Null,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(
        node: &str,
        persona: &str,
        outcome: Option<&str>,
        attempt: &str,
        at: i64,
    ) -> pdt_core::workflow::agent::AgentStep {
        serde_json::from_value(json!({
            "stepId": format!("{node}{at}"), "runId": "r", "nodeId": node, "sessionId": null, "personaId": null,
            "personaName": persona, "personaVersion": 1, "projectId": null, "ticketId": null, "attemptId": attempt,
            "outcomes": [], "state": "done", "turns": 0, "nudges": 0, "maxTurns": 1, "autoNudges": 0,
            "outcome": outcome, "summary": outcome.map(|o| format!("{persona} says {o}")), "comments": [],
            "data": null, "byUser": false, "restarts": 0, "createdAt": at, "updatedAt": at}))
        .unwrap()
    }

    /// An Accept shows each step's latest outcome on the attempt, in the order they were answered.
    #[test]
    fn the_latest_outcome_of_each_step_on_the_attempt() {
        let steps = [
            step("code", "Coder", Some("submitted"), "a", 1),
            step("review", "Reviewer", Some("changes"), "a", 2),
            step("code", "Coder", Some("submitted"), "a", 3),
            step("review", "Reviewer", Some("approved"), "a", 4),
            step("qa", "QA", None, "a", 5),
            step("qa", "QA", Some("pass"), "old", 6),
        ];
        let got = latest_passes(&steps, Some("a"));
        let seen: Vec<(&str, &str, i64)> = got
            .iter()
            .map(|p| (p["persona"].as_str().unwrap(), p["outcome"].as_str().unwrap(), p["at"].as_i64().unwrap()))
            .collect();
        assert_eq!(seen, [("Coder", "submitted", 3), ("Reviewer", "approved", 4)]);
        assert_eq!(got[1]["summary"], "Reviewer says approved");
        assert_eq!(latest_passes(&steps, None).len(), 3, "no attempt: the run's steps");
    }

    #[test]
    fn choices_read_as_words() {
        assert_eq!(choice_title("merge_again"), "Merge again");
        assert_eq!(choice_title("stop"), "Stop");
        assert_eq!(choice_title(""), "");
    }

    #[test]
    fn a_recommendation_names_a_choice_directly_or_by_another_word() {
        let choices: Vec<String> = ["approve_merge", "request_changes", "close"].map(String::from).into();
        let r = |v: Option<&str>| Recommend {
            choice: v.map(String::from),
            alias: [("merge", "approve_merge"), ("changes", "request_changes")]
                .map(|(a, b)| (a.to_string(), AliasTo::One(b.to_string())))
                .into(),
            by: None,
        };
        assert_eq!(r(Some("close")).of(&choices).map(String::as_str), Some("close"));
        assert_eq!(r(Some(" merge ")).of(&choices).map(String::as_str), Some("approve_merge"));
        assert_eq!(r(Some("")).of(&choices), None);
        assert_eq!(r(Some("ship_it")).of(&choices), None);
        assert_eq!(r(None).of(&choices), None);
        // A list: the first one offered.
        let many = Recommend {
            choice: Some("changes".into()),
            alias: [("changes".to_string(), AliasTo::Many(vec!["nope".into(), "close".into()]))].into(),
            by: None,
        };
        assert_eq!(many.of(&choices).map(String::as_str), Some("close"));
        assert_eq!(many.of(&choices[..2]), None, "none of them offered");
        assert!(many.given() && !r(Some(" ")).given() && !r(None).given());
        let bad = json!({"question": "q", "choices": ["go"], "recommend": {"choice": "x", "as": {"x": "nope"}}});
        assert!(Gate.check(&bad).unwrap_err().contains("nope"));
    }

    #[test]
    fn an_event_adds_its_port_and_must_be_known() {
        let c = json!({"question": "q", "choices": ["go"], "event": {"type": "attempt.merged"}});
        assert_eq!(Gate.ports(&c), ["go", UNANSWERED, TIMEOUT, EVENT]);
        assert_eq!(Gate.ports(&json!({"question": "q", "choices": ["go"]})), ["go", UNANSWERED, TIMEOUT]);
        assert!(Gate.check(&c).is_ok());
        let bad = json!({"question": "q", "choices": ["go"], "event": {"type": "nope"}});
        assert!(Gate.check(&bad).unwrap_err().contains("nope"));
        assert!(Gate.check(&json!({"question": "q", "choices": ["event"]})).is_err());
    }

    /// A choice with `when` is offered only while it holds; titles name buttons; `ci` keeps a filled-in pull request.
    #[test]
    fn choices_are_offered_when_their_conditions_hold() {
        let c: GateConfig = serde_json::from_value(json!({
            "question": "q", "choices": ["approve_merge", "request_changes", "recreate"],
            "when": {
                "request_changes": [{"left": "{{trigger.author}}", "op": "ne", "right": "dependabot[bot]"}],
                "recreate": [{"left": "{{trigger.author}}", "op": "eq", "right": "dependabot[bot]"}]},
            "titles": {"recreate": "Recreate it"},
            "ci": {"repo": "o/r", "number": "{{trigger.number}}", "branch": "b"}}))
        .unwrap();
        let bot = json!({"trigger": {"author": "dependabot[bot]"}});
        let person = json!({"trigger": {"author": "al"}});
        assert_eq!(c.offered(&bot), ["approve_merge", "recreate"]);
        assert_eq!(c.offered(&person), ["approve_merge", "request_changes"]);
        assert_eq!((c.title("recreate"), c.title("approve_merge")), ("Recreate it".into(), "Approve merge".into()));
        assert!(Gate.check(&serde_json::to_value(&c).unwrap()).is_ok());
        assert_eq!(c.ci.as_ref().unwrap().body(Some("p")), None, "not filled in");
        let ci = GateCi { repo: "o/r".into(), number: json!("12"), branch: "b".into() };
        assert_eq!(ci.body(Some("p")), Some(json!({"repo": "o/r", "number": 12, "branch": "b", "projectId": "p"})));
        let bad = json!({"question": "q", "choices": ["go"], "when": {"stop": []}});
        assert!(Gate.check(&bad).unwrap_err().contains("stop"));
        let bad = json!({"question": "q", "choices": ["go"], "confirm": {"stop": "why"}});
        assert!(Gate.check(&bad).unwrap_err().contains("stop"));
        // Nothing offered: every choice is, rather than a question with no answer.
        let none: GateConfig = serde_json::from_value(json!({
            "question": "q", "choices": ["go"], "when": {"go": [{"left": "", "op": "truthy"}]}}))
        .unwrap();
        assert_eq!(none.offered(&bot), ["go"]);
    }
}
