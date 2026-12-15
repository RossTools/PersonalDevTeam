//! The node catalog: every node kind is one module implementing [`NodeKind`], registered once in
//! [`catalog`]. The catalog serves `GET /api/workflows/catalog`, checks configs for validation, and runs nodes.

use crate::routes::AppState;
use pdt_core::brand::SHORT_NAME;
use pdt_core::workflow::api::{LogEvent, Run, Scope, Step, Workflow};
use pdt_core::workflow::doc::{ERROR_PORT, Node, WorkflowDoc};
use pdt_core::workflow::validate::{KindFacts, Kinds};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use ts_rs::TS;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Category {
    Trigger,
    Condition,
    Action,
    Gate,
    Wait,
    Flow,
    /// An agent step.
    Agent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortSpec {
    pub id: String,
    pub title: String,
}

/// What adding a catalog entry makes: a node of `kind` with `config` (an MCP tool's entry is an `mcp.tool` node).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct KindPreset {
    pub kind: String,
    #[ts(type = "Record<string, unknown>")]
    pub config: Value,
}

/// One kind as the catalog lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct KindSpec {
    /// `session.send`; a trigger's id is its event type.
    pub id: String,
    pub version: u32,
    pub category: Category,
    pub title: String,
    pub description: String,
    /// JSON Schema of the node's config.
    #[ts(type = "Record<string, unknown>")]
    pub config_schema: Value,
    /// JSON Schema of what the node outputs (a trigger: the event payload).
    #[ts(type = "Record<string, unknown>")]
    pub output_schema: Value,
    /// The ports every node of the kind has; with `dynamicPorts`, more come from its config (cases, choices).
    pub ports: Vec<PortSpec>,
    pub dynamic_ports: bool,
    /// An entry that is a preset of another kind (`mcp:<server>/<tool>`): adding it adds that kind's node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preset: Option<KindPreset>,
}

/// What a node's execution came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Leave by `port` with `output`.
    Next { port: String, output: Value },
    /// Wait for what `wait` names (`{event: …}`, `{answer: …}`, `{delivery: …}`, `{run: …}`, `{timer: true}`), or until
    /// `until`, then take `timeout_port`.
    Wait { wait: Value, until: Option<i64>, timeout_port: Option<String>, output: Value },
    /// End the run (`quiet`: nothing to report).
    End { quiet: bool, output: Value },
}

impl Outcome {
    pub fn next(port: &str, output: impl Serialize) -> Self {
        Outcome::Next { port: port.into(), output: serde_json::to_value(output).unwrap_or(Value::Null) }
    }

    /// A dry run's report: leave by `port`, saying what the step would have done (`{"would": what}`). The dry run
    /// fills in the fields later steps read from the kind's output schema (PDT-189).
    pub fn would(port: &str, what: impl Serialize) -> Self {
        Outcome::next(port, serde_json::json!({ "would": what }))
    }
}

/// What a running node can see and use.
pub struct StepCx<'a> {
    pub st: &'a AppState,
    pub workflow: &'a Workflow,
    pub run: &'a Run,
    pub step: &'a Step,
    /// The node being run (its title and settings), for kinds that need more than their config.
    pub node: &'a Node,
    /// The run's workflow document (the version it runs), for kinds that look at where their ports lead.
    pub doc: &'a WorkflowDoc,
    /// The run's context (`trigger`, `steps`, `state`, `run`), for kinds that resolve more later.
    pub ctx: &'a Value,
    /// For a sub-workflow's run, the trigger of the run that called it first (PDT-415): what its input may carry.
    pub origin: Option<&'a Value>,
    /// The step's input takes in outside text (`engine::carries_outside`): a reference to the trigger's outside fields,
    /// an outside part of an earlier step's output, or state that holds some. `state.set` marks its key with it and
    /// `workflow.call` its sub-workflow's run, so the text stays fenced where it goes on to an agent (PDT-812).
    pub outside_input: bool,
    /// A dry run: report what would happen, change nothing. A kind with side effects checks it in `run` and returns
    /// [`Outcome::would`] before doing them; one without runs as usual.
    pub dry_run: bool,
    /// The step ran before and was cut short (PDT stopped while it ran, or it timed out): it may have done some or all
    /// of its work. `step.output` holds the progress it recorded ([`StepCx::save_progress`]).
    pub rerun: bool,
}

impl StepCx<'_> {
    /// The node's title, else its id.
    pub fn node_title(&self) -> &str {
        if self.node.title.is_empty() { &self.node.id } else { &self.node.title }
    }

    /// Whether leaving the node by `port` acts outside PDT ([`Catalog::leads_outward`]). A gate's choice that leads to
    /// one is marked, so the Inbox asks again before it acts (PDT-625).
    pub fn port_outward(&self, port: &str) -> bool {
        self.st.registry().catalog().leads_outward(self.doc, &self.node.id, port)
    }

    /// Records what the step has done so far (as its output), so running it again after a restart or a retry picks up
    /// from there (`cx.step.output`) instead of doing it twice.
    pub async fn save_progress(&self, progress: &Value) -> Result<(), String> {
        self.st
            .store
            .set_step_progress(&self.step.id, self.step.attempts, progress)
            .await
            .map(|_| ())
            .map_err(crate::workflow::err)
    }

    /// A new Inbox item from this step: its run's project, the run and the step.
    pub fn inbox_item(
        &self,
        kind: pdt_core::inbox::InboxKind,
        group: pdt_core::inbox::InboxGroup,
        title: impl Into<String>,
        body: Value,
    ) -> pdt_core::inbox::InboxItem {
        crate::inbox::new_item(kind, group, title, body)
            .project(self.run.project_id.clone())
            .run(self.run.id.clone())
            .step(self.step.id.clone())
    }

    /// The workflow and run, for records of what a workflow did (vision principle 5).
    pub fn by(&self) -> crate::finish::By {
        crate::finish::By {
            workflow_id: self.workflow.id.clone(),
            workflow_name: self.workflow.name.clone(),
            run_id: self.run.id.clone(),
        }
    }
}

/// One node kind.
pub trait NodeKind: Send + Sync {
    fn spec(&self) -> KindSpec;

    /// The ports a node with this (unresolved) config has.
    fn ports(&self, _config: &Value) -> Vec<String> {
        self.spec().ports.into_iter().map(|p| p.id).collect()
    }

    /// Whether `config` (references allowed) fits the kind.
    fn check(&self, config: &Value) -> Result<(), String>;

    /// What a step refuses to run with even when its workflow was saved before the rule existed: checked on the
    /// unresolved config each time it runs (PDT-412: references in a command's script).
    fn check_at_run(&self, _config: &Value) -> Result<(), String> {
        Ok(())
    }

    /// A config written for an older version, brought up to this one.
    fn migrate(&self, from: u32, config: Value) -> Result<Value, String> {
        let v = self.spec().version;
        if from == v { Ok(config) } else { Err(format!("no migration from version {from} to {v}")) }
    }

    /// The event type a trigger kind fires on (None for other kinds).
    fn event_type(&self) -> Option<&str> {
        None
    }

    /// Whether this trigger node (its current `config`) fires for `event`, before the shared `projects` and `where`
    /// checks. Default: the event is in the workflow's scope. Schedules and webhooks fire for their own events only.
    fn accepts(&self, _config: &Value, wf: &Workflow, _node: &Node, event: &LogEvent) -> bool {
        in_scope(wf, event)
    }

    /// Runs a step. In a dry run (`cx.dry_run`) it changes nothing: see [`StepCx::dry_run`].
    fn run<'a>(&'a self, cx: &'a StepCx<'a>, input: Value) -> BoxFut<'a, Result<Outcome, String>>;

    /// How long one execution may take unless the node says.
    fn default_timeout_ms(&self) -> u64 {
        5 * 60 * 1000
    }

    /// The config fields whose text goes to an agent (an agent step's prompt, a message): the trigger's outside text
    /// in them is fenced (PDT-202).
    fn agent_text(&self) -> &'static [&'static str] {
        &[]
    }

    /// The parts of a step's output that came from outside PDT (a Jira issue's summary), as paths in it (`*` for each
    /// item of a list: `issues.*.summary`): a reference that reads one, or holds one, is fenced where it goes to an
    /// agent (`agent_text`), as the trigger's outside fields are (PDT-742).
    fn outside_output(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether what a step of this kind gives back can carry what it was given (a command's stdout that echoes its
    /// stdin): when its input takes in outside text, all of its output counts as outside (`engine::marked_outside`,
    /// PDT-815). False for a kind whose output is only PDT's own record of what it did (a ticket's id and key).
    fn passes_input_on(&self) -> bool {
        true
    }

    /// Whether the body runs under the engine lock (PDT-128), given the kind's category. Actions and agent steps run
    /// outside it, unless a quick one's wait is ended by the engine's own passes (the outbox's delivery), so it is
    /// waiting before they look. Flow, gate, wait and condition kinds run under it, unless one does slow work such as
    /// git (`attempt.has_changes`, PDT-440): the run's own lock still keeps its ticket's runs one at a time.
    fn in_engine_lock(&self, category: Category) -> bool {
        !matches!(category, Category::Action | Category::Agent)
    }

    /// Whether running a node with this (resolved) `input` again after it was cut short (PDT stopped while it ran, or
    /// it timed out) is safe: it does nothing twice, because what it does can be repeated or it checks what it did
    /// (`StepCx::rerun`, its saved progress). An unsafe one is not run again on its own (no restart re-run, no retry
    /// after a timeout): its step fails, and Retry on the run is the user's choice to run it once more (PDT-131).
    fn rerun_safe(&self, _input: &Value) -> bool {
        true
    }

    /// Whether a node with this (unresolved) config works on the run's project (a GitHub step without `repo`): a
    /// workflow with one needs a project to run in, which Run now asks for when its scope gives none (PDT-301).
    fn needs_project(&self, _config: &Value) -> bool {
        false
    }

    /// Whether a node with this (unresolved) config acts outside PDT as the user, where it can't be taken back: posts
    /// where others read it (a review, a comment, a message), closes or changes something on a forge or another
    /// service (a Jira issue), or starts something there (a workflow, an HTTP request that may change something). A
    /// gate's choice that leads to one asks twice in the Inbox (PDT-625). Merging is not one: merging is what an
    /// Accept gate is for. An action's kind says what its tool does ([`pdt_core::integration::ToolDecl::outward`]).
    fn outward(&self, _config: &Value) -> bool {
        false
    }
}

/// Marks a step's error as the workflow's setup (no project, no repository), not a passing failure: it is never
/// retried, so the run fails at once with the message (PDT-301).
const SETUP: &str = "\u{1}setup\u{1}";

pub fn setup_error(msg: impl std::fmt::Display) -> String {
    format!("{SETUP}{msg}")
}

/// Whether an error is a setup error ([`setup_error`]), and its message without the mark.
pub fn setup_split(e: &str) -> (bool, &str) {
    match e.strip_prefix(SETUP) {
        Some(rest) => (true, rest),
        None => (false, e),
    }
}

/// Whether a config leaves `repo` out (or blank), so the step takes the run's project's.
pub fn repo_missing(config: &Value) -> bool {
    config.get("repo").and_then(Value::as_str).is_none_or(|r| r.trim().is_empty())
}

/// Whether any node of `doc` works on the run's project ([`NodeKind::needs_project`]).
pub fn doc_needs_project(catalog: &Catalog, doc: &WorkflowDoc) -> bool {
    doc.nodes
        .iter()
        .any(|n| catalog.get(&n.kind).is_some_and(|k| catalog.current_config(n).is_ok_and(|c| k.needs_project(&c))))
}

/// Whether an event is in a workflow's scope: a project workflow's own project, any for a host one, none for a
/// personal one.
pub fn in_scope(wf: &Workflow, event: &LogEvent) -> bool {
    match wf.scope {
        Scope::Project => event.project_id.is_some() && event.project_id == wf.project_id,
        Scope::Host => true,
        Scope::Personal => event.project_id.is_none(),
    }
}

/// A config of type `C`, or why not.
pub fn parse<C: DeserializeOwned>(config: &Value) -> Result<C, String> {
    let v = if config.is_null() { Value::Object(Default::default()) } else { config.clone() };
    serde_json::from_value(v).map_err(crate::workflow::err)
}

/// Whether `config` reads as a `C`: a [`NodeKind::check`] for a kind whose config has no rules beyond its type.
pub fn parses<C: DeserializeOwned>(config: &Value) -> Result<(), String> {
    parse::<C>(config).map(|_| ())
}

/// A config's text field, trimmed, when it is given and not blank.
pub fn nonblank(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// The JSON Schema of `T`.
pub fn schema_of<T: JsonSchema>() -> Value {
    serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null)
}

pub fn ports(list: &[(&str, &str)]) -> Vec<PortSpec> {
    list.iter().map(|(id, title)| PortSpec { id: id.to_string(), title: title.to_string() }).collect()
}

/// A kind's spec from its config and output types.
#[allow(clippy::too_many_arguments)]
pub fn spec<C: JsonSchema, O: JsonSchema>(
    id: &str,
    version: u32,
    category: Category,
    title: &str,
    description: &str,
    port_list: &[(&str, &str)],
    dynamic_ports: bool,
) -> KindSpec {
    KindSpec {
        id: id.into(),
        version,
        category,
        title: title.into(),
        description: description.into(),
        config_schema: schema_of::<C>(),
        output_schema: schema_of::<O>(),
        ports: ports(port_list),
        dynamic_ports,
        preset: None,
    }
}

pub struct Catalog {
    kinds: Vec<(KindSpec, std::sync::Arc<dyn NodeKind>)>,
    /// The ids of the integrations this build has, enabled or not.
    built: Vec<&'static str>,
}

impl Catalog {
    pub(crate) fn new(kinds: Vec<Box<dyn NodeKind>>, built: Vec<&'static str>) -> Self {
        Self { kinds: kinds.into_iter().map(|k| (k.spec(), std::sync::Arc::from(k))).collect(), built }
    }

    /// Why there is no kind `kind`: its integration is turned off, or this build lacks it, or there is no such kind.
    pub fn missing(&self, kind: &str) -> (&'static str, String) {
        match pdt_core::integration::owner_of_kind(kind) {
            Some(i) if self.built.contains(&i.id) => (
                "integration_disabled",
                format!("{kind} is part of the {} integration, which is turned off (Settings → Plugins)", i.label),
            ),
            Some(i) => (
                "integration_missing",
                format!("{kind} is part of the {} integration, which this {SHORT_NAME} was built without", i.label),
            ),
            // GitHub's are only missing while it is turned off (PDT-251): a catalog with none of them.
            None if kind.starts_with("github.") && !self.kinds.iter().any(|(s, _)| s.id.starts_with("github.")) => (
                "integration_disabled",
                format!("{kind} is part of the GitHub plugin, which is turned off (Settings → Plugins)"),
            ),
            None => ("unknown_kind", format!("no node kind is called {kind}")),
        }
    }

    pub fn get(&self, id: &str) -> Option<&dyn NodeKind> {
        self.kinds.iter().find(|(s, _)| s.id == id).map(|(_, k)| k.as_ref())
    }

    /// The kind, to keep beyond the catalog (a running step's).
    pub fn shared(&self, id: &str) -> Option<std::sync::Arc<dyn NodeKind>> {
        self.kinds.iter().find(|(s, _)| s.id == id).map(|(_, k)| k.clone())
    }

    pub fn spec(&self, id: &str) -> Option<&KindSpec> {
        self.kinds.iter().find(|(s, _)| s.id == id).map(|(s, _)| s)
    }

    pub fn specs(&self) -> Vec<KindSpec> {
        self.kinds.iter().map(|(s, _)| s.clone()).collect()
    }

    /// The ports a node has with its config (the kind's titles where it names them; `error` left out). None for an
    /// unknown kind.
    pub fn node_ports(&self, node: &Node) -> Option<Vec<PortSpec>> {
        let facts = self.facts(node)?;
        let spec = self.spec(&node.kind)?;
        Some(
            facts
                .ports
                .into_iter()
                .map(|id| {
                    let title = spec.ports.iter().find(|p| p.id == id).map_or_else(|| id.clone(), |p| p.title.clone());
                    PortSpec { id, title }
                })
                .collect(),
        )
    }

    /// Whether leaving node `from` by `port` reaches a node that acts outside PDT ([`NodeKind::outward`]): one it leads
    /// to, or one after the conditions, waits and `state.set` steps in between, which decide or wait but do nothing
    /// outside (PDT-706). Any of their ports counts, since which one they take isn't known yet.
    pub fn leads_outward(&self, doc: &WorkflowDoc, from: &str, port: &str) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut todo: Vec<&str> = doc.next(from, port);
        while let Some(id) = todo.pop() {
            let Some(n) = doc.node(id).filter(|_| seen.insert(id)) else { continue };
            let Some((kind, spec)) = self.get(&n.kind).zip(self.spec(&n.kind)) else { continue };
            if self.current_config(n).is_ok_and(|c| kind.outward(&c)) {
                return true;
            }
            if matches!(spec.category, Category::Condition | Category::Wait) || n.kind == "state.set" {
                todo.extend(doc.edges.iter().filter(|e| e.from == id).map(|e| e.to.as_str()));
            }
        }
        false
    }

    /// A node's config at the kind's current version.
    pub fn current_config(&self, node: &Node) -> Result<Value, String> {
        let (kind, spec) = self.get(&node.kind).zip(self.spec(&node.kind)).ok_or_else(|| self.missing(&node.kind).1)?;
        if node.version > spec.version {
            return Err(format!(
                "{} was written for {} version {}; this PDT has {}",
                node.id, node.kind, node.version, spec.version
            ));
        }
        kind.migrate(node.version, node.config.clone())
    }
}

impl Kinds for Catalog {
    fn unknown(&self, kind: &str) -> (String, String) {
        let (code, message) = self.missing(kind);
        (code.into(), message)
    }

    fn facts(&self, node: &Node) -> Option<KindFacts> {
        let kind = self.get(&node.kind)?;
        let spec = self.spec(&node.kind)?;
        let config = if node.version < spec.version {
            kind.migrate(node.version, node.config.clone())
        } else {
            Ok(node.config.clone())
        };
        let config_error = match &config {
            Ok(c) => kind.check(c).err(),
            Err(e) => Some(e.clone()),
        };
        let mut ports = kind.ports(config.as_ref().unwrap_or(&node.config));
        ports.retain(|p| p != ERROR_PORT);
        Some(KindFacts {
            version: spec.version,
            title: spec.title.clone(),
            trigger: spec.category == Category::Trigger,
            ports,
            config_error,
        })
    }
}

/// The catalog as the API lists it: every kind, then an entry per cached MCP tool (`mcp:<server>/<tool>`).
pub fn listed(st: &AppState) -> Vec<KindSpec> {
    let reg = st.registry();
    let mut all = reg.catalog().specs();
    if let Some(base) = reg.catalog().spec(super::nodes::mcp_tool::KIND) {
        all.extend(super::nodes::mcp_tool::tool_entries(base, &st.mcp.all_cached()));
    }
    all
}

/// A kind or MCP tool entry by id, as [`listed`] has it.
pub fn listed_spec(st: &AppState, id: &str) -> Option<KindSpec> {
    st.registry().catalog().spec(id).cloned().or_else(|| listed(st).into_iter().find(|k| k.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog() -> &'static Catalog {
        crate::integrations::test_registry().catalog()
    }

    /// PDT-706: the kinds that act outside PDT as the user, so a gate's choice that leads to one asks twice. A new kind
    /// lands here or says why not.
    #[test]
    fn the_kinds_that_act_outside_pdt() {
        let outward: Vec<String> = catalog()
            .specs()
            .into_iter()
            .filter(|s| catalog().get(&s.id).unwrap().outward(&json!({})))
            .map(|s| s.id)
            .collect();
        assert_eq!(
            outward,
            [
                "ci.rerun_head",
                "github.comment",
                "github.close",
                "github.pr.review",
                "github.pr.close",
                "github.pr.label",
                "github.pr.update",
                "github.workflow.run",
                "github.homebrew_cask",
                "github.workflow.rerun",
                "github.create_issue",
            ],
            "http.request is outward by its method (below)"
        );
        let http = catalog().get("http.request").unwrap();
        assert!(!http.outward(&json!({"method": "get"})) && !http.outward(&json!({"method": "HEAD"})));
        assert!(http.outward(&json!({"method": "POST"})) && http.outward(&json!({"method": "{{trigger.method}}"})));
    }

    /// PDT-706: a choice reaches an outward step through conditions, switches, waits and `state.set`, by any of their
    /// ports; not through a step that acts itself (another gate asks on its own).
    #[test]
    fn a_choice_leads_outward_through_steps_that_only_decide_or_wait() {
        let doc: WorkflowDoc = serde_json::from_value(json!({"name": "w", "nodes": [
            {"id": "g", "kind": "gate", "version": 1, "config": {"question": "?", "choices": ["a", "b", "c", "d"]}},
            {"id": "s", "kind": "state.set", "version": 1, "config": {"key": "k"}},
            {"id": "w", "kind": "wait", "version": 1, "config": {"ms": 1000}},
            {"id": "if", "kind": "condition", "version": 1, "config": {"conditions": []}},
            {"id": "close", "kind": "github.pr.close", "version": 1, "config": {"repo": "o/r", "number": 1}},
            {"id": "g2", "kind": "gate", "version": 1, "config": {"question": "?", "choices": ["x"]}},
            {"id": "loop", "kind": "condition", "version": 1, "config": {"conditions": []}},
            {"id": "end", "kind": "end", "version": 1}],
            "edges": [{"from": "g", "port": "a", "to": "s"}, {"from": "s", "to": "w"}, {"from": "w", "to": "if"},
                      {"from": "if", "port": "true", "to": "end"}, {"from": "if", "port": "false", "to": "close"},
                      {"from": "g", "port": "b", "to": "g2"}, {"from": "g2", "port": "x", "to": "close"},
                      {"from": "g", "port": "c", "to": "loop"}, {"from": "loop", "port": "true", "to": "loop"},
                      {"from": "loop", "port": "false", "to": "end"},
                      {"from": "g", "port": "d", "to": "close"}]}))
        .unwrap();
        let got: Vec<bool> = ["a", "b", "c", "d"].iter().map(|p| catalog().leads_outward(&doc, "g", p)).collect();
        assert_eq!(got, [true, false, false, true]);
    }

    /// PDT-251: a missing `github.*` kind is GitHub turned off only when the catalog has none of GitHub's.
    #[test]
    fn a_missing_github_kind_is_github_turned_off_only_while_it_is() {
        assert_eq!(catalog().missing("github.isue.opened").0, "unknown_kind", "GitHub is on: a typo");
        let off = Catalog::new(vec![], vec![]);
        assert_eq!(off.missing("github.issue.opened").0, "integration_disabled");
    }

    #[test]
    fn every_kind_has_a_unique_id_and_schemas() {
        let mut seen = std::collections::HashSet::new();
        for s in catalog().specs() {
            assert!(seen.insert(s.id.clone()), "{} twice", s.id);
            assert!(s.version >= 1);
            assert!(s.config_schema.is_object(), "{}", s.id);
            assert!(!s.title.is_empty() && !s.description.is_empty(), "{}", s.id);
        }
        for t in crate::integrations::test_registry().events() {
            let kinds: Vec<_> = catalog()
                .specs()
                .into_iter()
                .filter(|s| catalog().get(&s.id).unwrap().event_type() == Some(t.id))
                .collect();
            assert_eq!(kinds.len(), 1, "{} has one trigger", t.id);
            assert_eq!(kinds[0].category, Category::Trigger);
        }
    }

    #[test]
    fn connection_fields_say_their_kind() {
        let prop = |kind: &str, field: &str| catalog().spec(kind).unwrap().config_schema["properties"][field].clone();
        assert_eq!(prop("webhook", "hook")["x-connection-kind"], "webhook");
        assert_eq!(prop("mcp.tool", "server")["x-connection-kind"], "mcp");
        assert_eq!(
            prop("http.request", "connection")["x-connection-kind"],
            "any",
            "{}",
            prop("http.request", "connection")
        );
    }

    #[test]
    fn text_fields_say_how_to_edit_them() {
        let prop = |kind: &str, field: &str| catalog().spec(kind).unwrap().config_schema["properties"][field].clone();
        assert_eq!(prop("agent", "prompt")["x-format"], "markdown");
        assert_eq!(prop("gate", "question")["x-format"], "markdown");
        assert_eq!(prop("notify", "body")["x-format"], "multiline");
        for (kind, field) in
            [("command", "input"), ("workflow.call", "input"), ("http.request", "body"), ("end", "output")]
        {
            let p = prop(kind, field);
            assert_eq!((&p["x-format"], &p["x-language"]), (&json!("code"), &json!("json")), "{kind}.{field}: {p}");
        }
        let script = prop("command", "script");
        assert_eq!((&script["x-format"], &script["x-language"]), (&json!("code"), &json!("sh")), "{script}");
        // A command has a program or a script.
        let one_of = &catalog().spec("command").unwrap().config_schema["oneOf"];
        assert_eq!(one_of, &json!([{"required": ["program"]}, {"required": ["script"]}]));
    }

    #[test]
    fn node_ports_follow_the_config() {
        let node: Node = serde_json::from_value(serde_json::json!({"id": "g", "kind": "gate", "version": 1,
            "config": {"question": "q", "choices": ["yes", "no"]}}))
        .unwrap();
        let ports = catalog().node_ports(&node).unwrap();
        let ids: Vec<_> = ports.iter().map(|p| (p.id.as_str(), p.title.as_str())).collect();
        assert_eq!(ids, [("yes", "yes"), ("no", "no"), ("unanswered", "Not asked"), ("timeout", "No answer in time")]);
        let unknown: Node =
            serde_json::from_value(serde_json::json!({"id": "x", "kind": "nope", "version": 1})).unwrap();
        assert!(catalog().node_ports(&unknown).is_none());
    }
}
