//! When an agent is stuck (PDT-367): what happens to an agent step that stalls, reaches its loop limit or times out.
//! Its inputs (template params) are what Settings → Agents shows; the workflow they fill in is the built-in.

use super::inputs::InputsBuiltin;
use super::*;
use crate::workflow::templates::params;
use pdt_core::workflow::template::TemplateParam;

/// Its built-in id (`builtin:` workflows).
pub const ID: &str = "stuck-agents";
pub(super) const BUILTIN: Builtin = Builtin { id: ID, enabled: true, category: Category::Tickets, doc: stuck_agents };

pub static SETTINGS: InputsBuiltin =
    InputsBuiltin { id: ID, params: stuck_params, template: stuck_template, finish: None, read: None, extra: None };

/// The Idle tickets input's default, in minutes (PDT-510).
pub const IDLE_MINUTES: u64 = 20;
pub const FIRST_NUDGE: &str =
    "You stopped without an outcome. Finish with submit_outcome, or ask_user if you're blocked.";
pub const LATER_NUDGE: &str = "You stopped again without an outcome. The step's goal:\n\n{{trigger.goal}}\n\n\
Your last message ended:\n\n{{trigger.lastMessage}}\n\nFinish with submit_outcome, or ask_user if you're blocked.";

/// Its inputs.
pub fn stuck_params() -> Vec<TemplateParam> {
    params(json!([
        {"id": "nudges", "title": "Nudges", "type": "number", "default": 2,
         "description": "How many times a stalled agent is nudged before it is restarted or you are asked."},
        {"id": "firstNudge", "title": "First nudge", "type": "text", "default": FIRST_NUDGE,
         "description": "What the agent is told the first time it stops without an outcome."},
        {"id": "laterNudge", "title": "Later nudges", "type": "text", "default": LATER_NUDGE,
         "description": "What it is told after that. {{trigger.goal}} is the step's task, {{trigger.lastMessage}} \
                         the end of what the agent last said."},
        {"id": "restart", "title": "Restart in a fresh session before asking you", "type": "boolean", "default": true,
         "description": "Once the nudges are used up, the step starts again in a new session with its task, the \
                         earlier session's last message and the branch's state."},
        {"id": "onLoopLimit", "title": "At a loop limit", "type": "choice", "choices": ["ask", "stop"],
         "default": "ask", "description": "ask: the Inbox asks you (Once more, Take over, Stop). stop: the step \
                                           ends by its stopped port."},
        {"id": "timeoutRestarts", "title": "Fresh sessions after a time limit", "type": "number", "default": 1,
         "description": "How many times a step that timed out is restarted in a fresh session before you are asked."},
        {"id": "idleMinutes", "title": "Idle tickets", "type": "number", "default": IDLE_MINUTES,
         "description": "Minutes a ticket in progress may wait on nothing (its workflow unfinished, but no agent at \
                         work or waiting, nothing in the Inbox, no CI running) before it goes to the Inbox as \
                         stalled. 0: never."},
    ]))
}

/// The document with `{{params.*}}` in it.
pub fn stuck_template() -> WorkflowDoc {
    let step = json!({"step": "{{trigger.stepId}}"});
    doc(json!({
        "name": "When an agent is stuck",
        "description": "What happens when an agent step stops without an outcome, reaches its loop limit or runs \
                        out of time. A stalled agent is nudged, then restarted in a fresh session, then you are \
                        asked in the Inbox; a loop limit asks you; a step that timed out is restarted once, then \
                        you are asked. A ticket in progress that waits on nothing (its workflow unfinished, but no \
                        agent at work or waiting, nothing in the Inbox, no CI running) for 20 minutes (Idle tickets) \
                        goes to the Inbox as stalled. Change the nudges, the messages and the rest in Settings → Agents. Turned \
                        off, a stalled agent is nudged once, then you are asked.",
        "nodes": [
            {"id": "stalled", "kind": "agent.stalled", "version": 1, "position": {"x": 0, "y": 0},
             "title": "An agent stalled"},
            {"id": "nudges_left", "kind": "condition", "version": 1, "position": {"x": 300, "y": 0},
             "title": "Nudges left?", "config": {"conditions": [
                {"left": "{{trigger.nudges}}", "op": "lt", "right": "{{params.nudges}}"}]}},
            {"id": "first", "kind": "condition", "version": 1, "position": {"x": 600, "y": -120},
             "title": "First nudge?", "config": {"conditions": [
                {"left": "{{trigger.nudges}}", "op": "eq", "right": 0}]}},
            {"id": "nudge", "kind": "agent.nudge", "version": 1, "position": {"x": 900, "y": -200},
             "title": "Nudge", "config": {"step": "{{trigger.stepId}}", "message": "{{params.firstNudge}}"}},
            {"id": "nudge_again", "kind": "agent.nudge", "version": 1, "position": {"x": 900, "y": -60},
             "title": "Nudge again", "config": {"step": "{{trigger.stepId}}", "message": "{{params.laterNudge}}"}},
            {"id": "can_restart", "kind": "condition", "version": 1, "position": {"x": 900, "y": 100},
             "title": "Restart?", "config": {"conditions": [
                {"left": "{{params.restart}}", "op": "truthy"},
                {"left": "{{trigger.restarts}}", "op": "lt", "right": 1}]}},
            {"id": "restart", "kind": "agent.restart", "version": 1, "position": {"x": 1200, "y": 100},
             "title": "Restart in a fresh session", "config": step},
            {"id": "ask", "kind": "agent.inbox", "version": 1, "position": {"x": 1200, "y": 300},
             "title": "Ask me in the Inbox", "config": step},
            {"id": "loop_limit", "kind": "agent.loop_limit", "version": 1, "position": {"x": 0, "y": 400},
             "title": "At its loop limit"},
            {"id": "stop_at_limit", "kind": "condition", "version": 1, "position": {"x": 300, "y": 400},
             "title": "Stop at the limit?", "config": {"conditions": [
                {"left": "{{params.onLoopLimit}}", "op": "eq", "right": "stop"}]}},
            {"id": "stop", "kind": "agent.stop", "version": 1, "position": {"x": 600, "y": 400},
             "title": "Stop the step", "config": step},
            {"id": "timed_out", "kind": "agent.timed_out", "version": 1, "position": {"x": 0, "y": 600},
             "title": "Timed out"},
            {"id": "restarts_left", "kind": "condition", "version": 1, "position": {"x": 300, "y": 600},
             "title": "Restarts left?", "config": {"conditions": [
                {"left": "{{trigger.restarts}}", "op": "lt", "right": "{{params.timeoutRestarts}}"}]}},
            {"id": "idle", "kind": "ticket.idle", "version": 1, "position": {"x": 0, "y": 800},
             "title": "A ticket waits on nothing"},
            {"id": "ask_idle", "kind": "ticket.stalled", "version": 1, "position": {"x": 300, "y": 800},
             "title": "Ask me in the Inbox", "config": {"attempt": "{{trigger.attemptId}}"}},
            {"id": "done", "kind": "end", "version": 1, "position": {"x": 1500, "y": 0}, "config": {"quiet": true}},
        ],
        "edges": [
            {"from": "stalled", "to": "nudges_left"},
            {"from": "nudges_left", "port": "true", "to": "first"},
            {"from": "nudges_left", "port": "false", "to": "can_restart"},
            {"from": "first", "port": "true", "to": "nudge"},
            {"from": "first", "port": "false", "to": "nudge_again"},
            {"from": "nudge", "port": "nudged", "to": "done"},
            {"from": "nudge", "port": "no_session", "to": "can_restart"},
            {"from": "nudge", "port": "skipped", "to": "done"},
            {"from": "nudge_again", "port": "nudged", "to": "done"},
            {"from": "nudge_again", "port": "no_session", "to": "can_restart"},
            {"from": "nudge_again", "port": "skipped", "to": "done"},
            {"from": "can_restart", "port": "true", "to": "restart"},
            {"from": "can_restart", "port": "false", "to": "ask"},
            {"from": "restart", "port": "restarted", "to": "done"},
            {"from": "restart", "port": "skipped", "to": "ask"},
            {"from": "ask", "port": "asked", "to": "done"},
            {"from": "ask", "port": "skipped", "to": "done"},
            {"from": "loop_limit", "to": "stop_at_limit"},
            {"from": "stop_at_limit", "port": "true", "to": "stop"},
            {"from": "stop_at_limit", "port": "false", "to": "ask"},
            {"from": "stop", "port": "stopped", "to": "done"},
            {"from": "stop", "port": "skipped", "to": "done"},
            {"from": "timed_out", "to": "restarts_left"},
            {"from": "restarts_left", "port": "true", "to": "restart"},
            {"from": "restarts_left", "port": "false", "to": "ask"},
            {"from": "idle", "to": "ask_idle"},
            {"from": "ask_idle", "port": "dismiss", "to": "done"},
            {"from": "ask_idle", "port": "moved_on", "to": "done"},
        ],
    }))
}

/// The built-in as PDT ships it.
pub(super) fn stuck_agents() -> WorkflowDoc {
    SETTINGS.shipped()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdt_core::workflow::validate::{Severity, validate};

    /// Every port leads somewhere, every node is reached, and the defaults are the ticket's.
    #[test]
    fn the_default_escalation_is_complete() {
        let d = stuck_agents();
        let issues = validate(&d, crate::integrations::test_registry().catalog());
        assert!(!issues.iter().any(|i| i.code == "unreachable"), "{issues:?}");
        let open = pdt_core::workflow::validate::open_ports(&d, crate::integrations::test_registry().catalog());
        assert!(open.is_empty(), "{open:?}");
        assert!(issues.iter().all(|i| i.severity != Severity::Error), "{issues:?}");
        assert_eq!(d.node("nudge").unwrap().config["message"], FIRST_NUDGE);
        assert_eq!(d.node("nudges_left").unwrap().config["conditions"][0]["right"], 2);
        assert_eq!(d.node("can_restart").unwrap().config["conditions"][0]["left"], true);
        assert!(d.node("nudge_again").unwrap().config["message"].as_str().unwrap().contains("{{trigger.goal}}"));
        assert!(!SETTINGS.customized(&d));
        assert_eq!(SETTINGS.values_of(&d), SETTINGS.defaults());
    }

    /// Changed inputs land in the document and read back; an edit beyond them is a customization.
    #[test]
    fn inputs_fill_in_and_read_back() {
        let given = json!({"nudges": 1, "firstNudge": "Hurry up.", "restart": false, "onLoopLimit": "stop",
                           "timeoutRestarts": 0});
        let d = SETTINGS.filled(given.as_object().unwrap()).unwrap();
        assert_eq!(d.node("nudge").unwrap().config["message"], "Hurry up.");
        assert_eq!(d.node("nudges_left").unwrap().config["conditions"][0]["right"], 1);
        assert_eq!(d.node("stop_at_limit").unwrap().config["conditions"][0]["left"], "stop");
        assert_eq!(d.node("restarts_left").unwrap().config["conditions"][0]["right"], 0);
        let v = SETTINGS.values_of(&d);
        assert_eq!(
            (v["nudges"].clone(), v["restart"].clone(), v["laterNudge"].clone()),
            (json!(1), json!(false), json!(LATER_NUDGE))
        );
        assert!(!SETTINGS.customized(&d));
        let mut edited = d.clone();
        edited.nodes.retain(|n| n.id != "nudge_again");
        assert!(SETTINGS.customized(&edited));
        let mut renamed = d.clone();
        renamed.name = "Stuck agents".into();
        assert!(!SETTINGS.customized(&renamed), "a new name is not a customization");
        assert!(SETTINGS.filled(json!({"onLoopLimit": "maybe"}).as_object().unwrap()).is_err());
    }
}
