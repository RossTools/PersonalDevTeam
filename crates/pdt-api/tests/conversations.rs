//! Conversation sessions end to end, with `fake-agent` standing in for `claude -p`.

use crate::common;

use common::wait::{still_after, wait_until};
use common::{PNG, call, call_raw, conversation, disk_full, git, park_once_idle};
use futures_util::StreamExt;
use pdt_api::{AppState, router, with_host_guard};
use pdt_store::Store;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-agent");

struct Env {
    app: axum::Router,
    state: AppState,
    pid: String,
    claude_dir: PathBuf,
}

async fn setup(tmp: &Path) -> Env {
    let repo = tmp.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "--allow-empty", "-m", "init", "-q"]);
    let store = Store::open(&tmp.join("pdt.db")).await.unwrap();
    let mut state = common::app_state(store, tmp);
    state.platform.claude_program = FAKE.to_string();
    state.platform.login_path = None;
    let claude_dir = tmp.join("claude-config");
    state.platform.claude_config_dir = Some(claude_dir.clone());
    state.platform.codex_home = Some(tmp.join("codex-home"));
    let app = router(state.clone(), None);
    let (s, p) =
        call(&app, "POST", "/api/projects", Some(json!({"name": "P", "repoPath": repo.to_string_lossy()}))).await;
    assert_eq!(s, 201, "{p}");
    Env { app, state, pid: p["id"].as_str().unwrap().into(), claude_dir }
}

async fn new_conversation(env: &Env, extra: Value) -> Value {
    let mut body = json!({"projectId": env.pid, "kind": "agent_tui", "agent": "claude", "cols": 80, "rows": 24});
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    let (s, v) = call(&env.app, "POST", "/api/sessions", Some(body)).await;
    assert_eq!(s, 201, "{v}");
    v
}

async fn events(env: &Env, id: &str) -> Vec<Value> {
    conversation::events(&env.app, id).await
}

/// Waits until some event matches.
async fn wait_for(env: &Env, id: &str, what: &str, f: impl Fn(&Value) -> bool) -> Vec<Value> {
    conversation::wait_events(&env.app, id, what, |all| all.iter().any(|e| f(&e["event"]))).await
}

fn turns_ended(all: &[Value]) -> usize {
    conversation::ended(all).len()
}

async fn wait_turns(env: &Env, id: &str, n: usize) -> Vec<Value> {
    conversation::wait_turns(&env.app, id, n).await
}

fn agent_text(all: &[Value]) -> Vec<String> {
    conversation::said(all)
}

async fn send(env: &Env, id: &str, text: &str) -> Value {
    let (s, v) = call(&env.app, "POST", &format!("/api/sessions/{id}/messages"), Some(json!({"text": text}))).await;
    assert_eq!(s, 202, "{v}");
    v
}

async fn session(env: &Env, id: &str) -> Value {
    conversation::session(&env.app, id).await
}

async fn wait_activity(env: &Env, id: &str, want: &str) -> Value {
    conversation::wait_session(&env.app, id, "activity", want).await
}

fn open_request(all: &[Value]) -> Option<String> {
    all.iter()
        .find(|e| e["event"]["kind"] == "request" && e["event"]["state"] == "open")
        .map(|e| e["event"]["id"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn a_new_claude_tab_is_a_conversation_that_streams_replies() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let s = new_conversation(&env, json!({"initialPrompt": "hello there"})).await;
    assert_eq!((s["mode"].as_str(), s["permissionMode"].as_str()), (Some("conversation"), Some("ask")));
    let id = s["id"].as_str().unwrap();
    let all = wait_turns(&env, id, 1).await;
    let kinds: Vec<&str> = all.iter().map(|e| e["event"]["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["turn", "user_message", "agent_message", "usage", "turn"], "{all:#?}");
    assert_eq!(all[1]["event"]["text"], "hello there");
    assert_eq!(all[2]["event"]["phase"], "final");
    assert_eq!(agent_text(&all), ["echo: hello there"]);
    // `last`: the newest events, oldest first (the phone's tab overview shows the agent's last line).
    let (_, tail) = call(&env.app, "GET", &format!("/api/sessions/{id}/events?last=3"), None).await;
    let kinds: Vec<&str> = tail.as_array().unwrap().iter().map(|e| e["event"]["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["agent_message", "usage", "turn"], "{tail:#}");
    // Several sessions' newest events in one request (the overview's cards); an unknown id is left out.
    let (s, many) = call(&env.app, "GET", &format!("/api/sessions/last-events?ids={id},nope&last=3"), None).await;
    assert_eq!(s, 200, "{many}");
    assert_eq!(many[id], tail, "{many:#}");
    assert!(many.get("nope").is_none(), "{many:#}");
    wait_activity(&env, id, "idle").await;
    let s = session(&env, id).await;
    assert!(s["unseen"].as_bool().unwrap(), "a finished turn wants attention");

    send(&env, id, "who").await;
    let all = wait_turns(&env, id, 2).await;
    assert!(agent_text(&all)[1].contains("resumed=false"), "the process stays up between turns");
    assert!(agent_text(&all)[1].contains("instructions=true"), "PDT's instructions reach claude -p");
    let (_, caps) = call(&env.app, "GET", "/api/agents/claude/capabilities", None).await;
    assert_eq!(caps["models"][1]["value"], "opus", "{caps}");

    // Bad input.
    let (st, v) = call(&env.app, "POST", &format!("/api/sessions/{id}/messages"), Some(json!({"text": "  "}))).await;
    assert_eq!((st.as_u16(), v["code"].as_str()), (400, Some("invalid_message")));
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn approvals_are_answered_once_and_always_allow_stays_in_the_session() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let s = new_conversation(&env, json!({})).await;
    let id = s["id"].as_str().unwrap();
    send(&env, id, "run: touch a").await;
    let all = wait_for(&env, id, "an open request", |e| e["kind"] == "request" && e["state"] == "open").await;
    let req = open_request(&all).unwrap();
    let req_ev = all.iter().find(|e| e["event"]["kind"] == "request").unwrap();
    assert_eq!(req_ev["event"]["canAlways"], true);
    assert_eq!(req_ev["event"]["title"], "touch a");
    wait_activity(&env, id, "needs_you").await;

    let url = format!("/api/sessions/{id}/requests/{req}");
    let (st, v) = call(&env.app, "POST", &url, Some(json!({"answer": {"type": "question", "answers": {}}}))).await;
    assert_eq!((st.as_u16(), v["code"].as_str()), (400, Some("wrong_answer")));
    let (st, _) = call(&env.app, "POST", &url, Some(json!({"answer": {"type": "approve", "always": true}}))).await;
    assert_eq!(st.as_u16(), 204);
    let (st, v) = call(&env.app, "POST", &url, Some(json!({"answer": {"type": "deny"}}))).await;
    assert_eq!((st.as_u16(), v["code"].as_str()), (409, Some("request_closed")), "the first answer wins");
    let all = wait_turns(&env, id, 1).await;
    let said = agent_text(&all).join(" ");
    assert!(said.contains("Ran it."), "{said}");
    assert!(said.contains("\"destination\":\"session\"") && !said.contains("localSettings"), "{said}");
    let tool = all.iter().find(|e| e["event"]["kind"] == "tool_call").unwrap();
    assert_eq!(
        (tool["event"]["status"].as_str(), tool["event"]["output"].as_str()),
        (Some("done"), Some("ran touch a"))
    );
    let req_row = all.iter().find(|e| e["event"]["kind"] == "request").unwrap();
    assert_eq!(req_row["event"]["state"], "answered");
    assert_eq!(req_row["event"]["answer"]["type"], "approve");

    // Deny with a reason: the tool call is declined and the agent hears why.
    send(&env, id, "run: rm -rf /").await;
    let all = wait_for(&env, id, "a second request", |e| e["kind"] == "request" && e["state"] == "open").await;
    let req = open_request(&all).unwrap();
    let url = format!("/api/sessions/{id}/requests/{req}");
    let (st, _) = call(&env.app, "POST", &url, Some(json!({"answer": {"type": "deny", "message": "too risky"}}))).await;
    assert_eq!(st.as_u16(), 204);
    let all = wait_turns(&env, id, 2).await;
    assert!(agent_text(&all).last().unwrap().contains("too risky"));
    let declined = all.iter().filter(|e| e["event"]["kind"] == "tool_call").nth(1).unwrap();
    assert_eq!(declined["event"]["status"], "declined");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn questions_take_answers_and_interrupt_expires_open_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    send(&env, &id, "ask: Which one?").await;
    let all = wait_for(&env, &id, "a question", |e| e["kind"] == "request" && e["state"] == "open").await;
    let q = all.iter().find(|e| e["event"]["kind"] == "request").unwrap();
    assert_eq!(q["event"]["requestKind"], "question");
    let req = q["event"]["id"].as_str().unwrap();
    // The Inbox lists it with the questions, titled with the question, not the tool (PDT-576).
    let (_, v) = call(&env.app, "GET", "/api/inbox", None).await;
    let item = v["items"].as_array().unwrap().iter().find(|i| i["sessionId"] == id.as_str()).cloned().unwrap();
    assert_eq!((item["group"].as_str(), item["title"].as_str()), (Some("question"), Some("Which one?")), "{item}");
    let answer = json!({"answer": {"type": "question", "answers": {"Which one?": ["B"]}}});
    let (st, _) = call(&env.app, "POST", &format!("/api/sessions/{id}/requests/{req}"), Some(answer)).await;
    assert_eq!(st.as_u16(), 204);
    let all = wait_turns(&env, &id, 1).await;
    assert!(agent_text(&all).last().unwrap().contains("\"Which one?\":\"B\""), "{:?}", agent_text(&all));

    // An open request when the user interrupts: it expires and the turn ends interrupted.
    send(&env, &id, "run: sleep 100").await;
    wait_for(&env, &id, "a request", |e| e["kind"] == "request" && e["state"] == "open").await;
    let (st, _) = call(&env.app, "POST", &format!("/api/sessions/{id}/interrupt"), None).await;
    assert_eq!(st.as_u16(), 204);
    let all = wait_turns(&env, &id, 2).await;
    let last_turn = all.iter().rev().find(|e| e["event"]["kind"] == "turn").unwrap();
    assert_eq!(last_turn["event"]["status"], "interrupted", "{all:#?}");
    assert!(open_request(&all).is_none());
    assert!(all.iter().any(|e| e["event"]["kind"] == "request" && e["event"]["state"] == "expired"));
    wait_activity(&env, &id, "idle").await;
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn messages_queue_while_working_and_send_now_interrupts() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    send(&env, &id, "slow").await;
    wait_for(&env, &id, "the slow turn", |e| e["kind"] == "user_message").await;
    wait_activity(&env, &id, "working").await;
    // Queued: taken as the next turn once the slow one ends (interrupted below).
    let pending = send(&env, &id, "after").await;
    assert_eq!(pending["delivery"], "next");
    let (st, _) = call(&env.app, "POST", &format!("/api/sessions/{id}/interrupt"), None).await;
    assert_eq!(st.as_u16(), 204);
    let all = wait_turns(&env, &id, 2).await;
    let users: Vec<&str> = all
        .iter()
        .filter(|e| e["event"]["kind"] == "user_message")
        .map(|e| e["event"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(users, ["slow", "after"]);
    assert!(agent_text(&all).contains(&"echo: after".to_string()));

    // Send now: the running turn is cut short and the message runs at once.
    send(&env, &id, "slow").await;
    wait_turns(&env, &id, 2).await;
    conversation::wait_events(&env.app, &id, "the second slow turn", |all| {
        all.iter().filter(|e| e["event"]["kind"] == "user_message").count() == 3
    })
    .await;
    wait_activity(&env, &id, "working").await;
    let (st, v) = call(
        &env.app,
        "POST",
        &format!("/api/sessions/{id}/messages"),
        Some(json!({"text": "urgent", "delivery": "now"})),
    )
    .await;
    assert_eq!(st.as_u16(), 202, "{v}");
    let all = wait_turns(&env, &id, 4).await;
    assert!(agent_text(&all).contains(&"echo: urgent".to_string()), "{all:#?}");
    let ended: Vec<&str> = all
        .iter()
        .filter(|e| e["event"]["kind"] == "turn" && e["event"]["phase"] == "ended")
        .map(|e| e["event"]["status"].as_str().unwrap())
        .collect();
    assert_eq!(ended, ["interrupted", "completed", "interrupted", "completed"]);
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn a_crash_is_reported_and_the_next_message_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({"initialPrompt": "first"})).await["id"].as_str().unwrap().to_string();
    wait_turns(&env, &id, 1).await;
    // Claude saved the conversation after its first turn.
    let proj = env.claude_dir.join("projects").join("-repo");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join(format!("{id}.jsonl")), "{}\n").unwrap();
    send(&env, &id, "exit").await;
    let all = wait_for(&env, &id, "an error", |e| e["kind"] == "error").await;
    let err = all.iter().find(|e| e["event"]["kind"] == "error").unwrap();
    let text = err["event"]["text"].as_str().unwrap();
    assert!(text.contains("exit code 3") && text.contains("crashing as asked"), "{text}");
    let last_turn = all.iter().rev().find(|e| e["event"]["kind"] == "turn").unwrap();
    assert_eq!(
        (last_turn["event"]["phase"].as_str(), last_turn["event"]["status"].as_str()),
        (Some("ended"), Some("interrupted"))
    );
    wait_activity(&env, &id, "needs_you").await;
    send(&env, &id, "who").await;
    let all = wait_turns(&env, &id, 3).await;
    assert!(agent_text(&all).last().unwrap().contains("resumed=true"), "{:?}", agent_text(&all));
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn after_clear_the_new_conversation_is_resumed() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = setup(tmp.path()).await;
    env.state.conversations.idle_park = Duration::ZERO;
    env.app = router(env.state.clone(), None);
    let id = new_conversation(&env, json!({"initialPrompt": "first"})).await["id"].as_str().unwrap().to_string();
    wait_turns(&env, &id, 1).await;
    send(&env, &id, "/clear").await;
    let all = wait_for(&env, &id, "the divider", |e| e["kind"] == "conversation_reset").await;
    assert!(!all.iter().any(|e| e["event"]["kind"] == "unknown"), "{all:#?}");
    let reset = all.iter().find(|e| e["event"]["kind"] == "conversation_reset").unwrap();
    assert_eq!(reset["event"]["trigger"], "clear");
    let conversation = wait_until("the new conversation id stored", async || {
        session(&env, &id).await["externalSessionId"].as_str().map(str::to_string)
    })
    .await;
    assert_ne!(conversation, id);

    // Messages in the same process carry the new id.
    send(&env, &id, "who").await;
    let all = wait_for(&env, &id, "who", |e| {
        e["kind"] == "agent_message" && e["markdown"].as_str().is_some_and(|m| m.contains("msg_session="))
    })
    .await;
    let who = agent_text(&all).into_iter().rfind(|t| t.contains("msg_session=")).unwrap();
    assert!(who.contains(&format!("msg_session={conversation}")), "{who}");

    // Parked, it reopens on the new conversation (Claude saved it under the new id).
    park_once_idle(&env.state).await;
    let proj = env.claude_dir.join("projects").join("x");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join(format!("{id}.jsonl")), "{}\n").unwrap();
    std::fs::write(proj.join(format!("{conversation}.jsonl")), "{}\n").unwrap();
    let before = agent_text(&events(&env, &id).await).len();
    send(&env, &id, "who").await;
    let all = wait_for(&env, &id, "who after reopening", |e| {
        e["kind"] == "agent_message" && e["markdown"].as_str().is_some_and(|m| m.contains("resumed=true"))
    })
    .await;
    let said = agent_text(&all)[before..].join(" ");
    assert!(said.contains(&format!("session {conversation} resumed=true")), "{said}");
    assert!(said.contains(&format!("msg_session={conversation}")), "{said}");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn background_tasks_keep_the_process_and_report_back_in_a_turn_of_their_own() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = setup(tmp.path()).await;
    env.state.conversations.idle_park = Duration::ZERO;
    env.app = router(env.state.clone(), None);
    let id = new_conversation(&env, json!({"initialPrompt": "bg: 1500"})).await["id"].as_str().unwrap().to_string();
    wait_turns(&env, &id, 1).await;
    // Idle but for its background task: parking would end the task before it reports back.
    still_after("parking the conversation", Duration::from_millis(500), async || {
        pdt_api::park_idle_conversations(&env.state).await != 0
    })
    .await;
    let all = wait_turns(&env, &id, 2).await;
    assert_eq!(agent_text(&all).last().unwrap(), "The background task finished.");
    let note = all.iter().find(|e| e["event"]["kind"] == "notice").expect("the task's report is a notice");
    assert_eq!(note["event"]["text"], r#"Background command "sleep" completed (exit code 0)"#);
    let users = all.iter().filter(|e| e["event"]["kind"] == "user_message").count();
    assert_eq!(users, 1, "only the prompt is the user's: {all:#?}");
    park_once_idle(&env.state).await;
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn a_session_shows_its_background_tasks_and_their_end_is_news() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id =
        new_conversation(&env, json!({"initialPrompt": "bg-quiet: 1500"})).await["id"].as_str().unwrap().to_string();
    wait_turns(&env, &id, 1).await;
    // The turn ended with a task running: the session lists it (the sidebar's Background state, PDT-332).
    let s = wait_activity(&env, &id, "idle").await;
    assert_eq!(s["background"][0]["description"], "Sleep in the background", "{s}");
    let (st, _) = call(&env.app, "POST", &format!("/api/sessions/{id}/view"), None).await;
    assert_eq!(st.as_u16(), 204);
    assert_eq!(session(&env, &id).await["unseen"], false);
    // It drops off the list with no turn taking it up: the session's work has finished now, and that is news.
    let s = wait_until("the task to end", async || {
        let s = session(&env, &id).await;
        if s["background"].as_array().is_some_and(Vec::is_empty) { Ok(s) } else { Err(s) }
    })
    .await;
    assert_eq!((s["activity"].as_str(), s["unseen"].as_bool()), (Some("idle"), Some(true)), "{s}");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn idle_conversations_park_and_settings_apply_on_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = setup(tmp.path()).await;
    env.state.conversations.idle_park = Duration::ZERO;
    env.app = router(env.state.clone(), None);
    let s = new_conversation(&env, json!({"permissionMode": "plan", "model": "opus", "initialPrompt": "who"})).await;
    let id = s["id"].as_str().unwrap().to_string();
    let all = wait_turns(&env, &id, 1).await;
    assert!(agent_text(&all)[0].contains("model=opus mode=plan"), "{:?}", agent_text(&all));
    let (st, v) = call(
        &env.app,
        "PATCH",
        &format!("/api/sessions/{id}"),
        Some(json!({"permissionMode": "accept_edits", "model": null})),
    )
    .await;
    assert_eq!(st.as_u16(), 200, "{v}");
    assert_eq!((v["permissionMode"].as_str(), &v["model"]), (Some("accept_edits"), &Value::Null));
    park_once_idle(&env.state).await;
    let s = session(&env, &id).await;
    assert_eq!(s["status"], "running", "a parked conversation is still open");
    let proj = env.claude_dir.join("projects").join("x");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join(format!("{id}.jsonl")), "{}\n").unwrap();
    send(&env, &id, "who").await;
    let all = wait_turns(&env, &id, 2).await;
    let said = agent_text(&all).last().unwrap().clone();
    assert!(
        said.contains("resumed=true") && said.contains("mode=acceptEdits") && said.contains("model=default"),
        "{said}"
    );

    // Stop, then send: it reopens.
    let (st, _) = call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
    assert_eq!(st.as_u16(), 204);
    assert_eq!(session(&env, &id).await["status"], "finished");
    let (st, v) = call(&env.app, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(st.as_u16(), 204, "{v}");
    let (st, _) = call(&env.app, "GET", &format!("/api/sessions/{id}/events"), None).await;
    assert_eq!(st.as_u16(), 404);
}

#[tokio::test]
async fn a_conversation_with_no_model_starts_with_the_agents_default_model() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let (st, v) =
        call(&env.app, "PUT", "/api/host/settings", Some(json!({"agentModels": {"claude": "opus", "codex": "gpt-5"}})))
            .await;
    assert_eq!(st.as_u16(), 200, "{v}");
    let s = new_conversation(&env, json!({"initialPrompt": "who"})).await;
    let id = s["id"].as_str().unwrap().to_string();
    assert_eq!(s["model"], Value::Null, "the session keeps no model of its own");
    let all = wait_turns(&env, &id, 1).await;
    assert!(agent_text(&all)[0].contains("model=opus"), "{:?}", agent_text(&all));
    // The session's own model wins.
    let own = new_conversation(&env, json!({"initialPrompt": "who", "model": "haiku"})).await;
    let own_id = own["id"].as_str().unwrap().to_string();
    let all = wait_turns(&env, &own_id, 1).await;
    assert!(agent_text(&all)[0].contains("model=haiku"), "{:?}", agent_text(&all));
    // Back to "Default" is the agent's default model, live.
    let (st, v) = call(&env.app, "PATCH", &format!("/api/sessions/{own_id}"), Some(json!({"model": null}))).await;
    assert_eq!(st.as_u16(), 200, "{v}");
    send(&env, &own_id, "who").await;
    let all = wait_turns(&env, &own_id, 2).await;
    assert!(agent_text(&all).last().unwrap().contains("model=opus"), "{:?}", agent_text(&all));
    for id in [id, own_id] {
        call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
    }
}

#[tokio::test]
async fn a_shutdown_ends_the_turn_and_the_next_pdtd_reopens_on_send() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    send(&env, &id, "run: make").await;
    wait_for(&env, &id, "a request", |e| e["kind"] == "request" && e["state"] == "open").await;
    // An orderly pdtd shutdown: the row says interrupted, the process is closed (its open request expires and its
    // turn ends), and the next pdtd recovers what is left.
    env.state.store.mark_running_interrupted(1).await.unwrap();
    pdt_api::shutdown_conversations(&env.state).await;
    let all = events(&env, &id).await;
    assert!(open_request(&all).is_none());
    let mut fresh = common::app_state(env.state.store.clone(), tmp.path());
    fresh.platform = env.state.platform.clone();
    pdt_api::recover_conversations(&fresh).await;
    let app = router(fresh.clone(), None);
    let (_, v) = call(&app, "GET", &format!("/api/sessions/{id}/events"), None).await;
    let all = v.as_array().unwrap();
    assert!(all.iter().all(|e| e["event"]["kind"] != "request" || e["event"]["state"] != "open"));
    assert_eq!(turns_ended(all), 1);
    // Sending to the interrupted conversation reopens it.
    let (st, v) = call(&app, "POST", &format!("/api/sessions/{id}/messages"), Some(json!({"text": "back"}))).await;
    assert_eq!(st.as_u16(), 202, "{v}");
    wait_until("the conversation to reopen", async || {
        let (_, s) = call(&app, "GET", &format!("/api/sessions/{id}"), None).await;
        if s["status"] == "running" { Ok(()) } else { Err(s) }
    })
    .await;
    call(&app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn recovery_closes_a_turn_left_running_by_a_crash() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    pdt_api::shutdown_conversations(&env.state).await;
    // Rows a crashed pdtd would leave: a started turn and an open request.
    let st = &env.state.store;
    use pdt_core::conversation::*;
    let turn = AgentEvent::Turn { phase: TurnPhase::Started, status: None, duration_ms: None, reason: None };
    st.upsert_session_event(
        &id,
        pdt_store::NewEvent { ts: 1, item_id: Some("turn:u9"), turn_id: Some("u9"), event: &turn, raw: None },
    )
    .await
    .unwrap();
    let req = AgentEvent::Request {
        id: "r9".into(),
        request_kind: RequestKind::Approval,
        tool: "Bash".into(),
        title: "x".into(),
        description: None,
        input: json!({}),
        tool_call_id: None,
        can_always: false,
        diff: None,
        rows: None,
        state: RequestState::Open,
        answer: None,
    };
    st.upsert_session_event(
        &id,
        pdt_store::NewEvent { ts: 1, item_id: Some("r:r9"), turn_id: Some("u9"), event: &req, raw: None },
    )
    .await
    .unwrap();
    st.mark_running_interrupted(2).await.unwrap();
    pdt_api::recover_conversations(&env.state).await;
    let all = events(&env, &id).await;
    let req = all.iter().find(|e| e["event"]["kind"] == "request").unwrap();
    assert_eq!(req["event"]["state"], "expired");
    let end = all.iter().find(|e| e["event"]["kind"] == "turn" && e["event"]["phase"] == "ended").unwrap();
    assert_eq!(
        (end["event"]["status"].as_str(), end["event"]["reason"].as_str()),
        (Some("interrupted"), Some("PDT restarted"))
    );
    assert!(!all.iter().any(|e| e["event"]["kind"] == "notice"), "the web offers Continue instead");
    // Interrupted conversations are never auto-resumed as terminals.
    assert!(pdt_api::plan_resume_interrupted(&env.state).await.is_empty());
}

/// Writes Claude's transcript for a session the way Claude would (one folder per working directory).
fn write_transcript(env: &Env, id: &str, entries: &[Value]) {
    let dir = env.claude_dir.join("projects").join("-repo");
    std::fs::create_dir_all(&dir).unwrap();
    let mut text = String::new();
    for e in entries {
        text.push_str(&e.to_string());
        text.push('\n');
    }
    let file = dir.join(format!("{id}.jsonl"));
    let mut old = std::fs::read_to_string(&file).unwrap_or_default();
    old.push_str(&text);
    std::fs::write(file, old).unwrap();
}

fn prompt(uuid: &str, text: &str) -> Value {
    json!({"type": "user", "uuid": uuid, "message": {"role": "user", "content": text}})
}

fn said(uuid: &str, msg: &str, text: &str) -> Value {
    json!({"type": "assistant", "uuid": uuid, "message": {"id": msg, "content": [{"type": "text", "text": text}]}})
}

async fn switch(env: &Env, id: &str, body: Value) -> (u16, Value) {
    let (s, v) = call(&env.app, "POST", &format!("/api/sessions/{id}/mode"), Some(body)).await;
    (s.as_u16(), v)
}

#[tokio::test]
async fn claude_hands_over_to_its_terminal_and_back_with_the_tui_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let s = new_conversation(&env, json!({"initialPrompt": "hello"})).await;
    let id = s["id"].as_str().unwrap().to_string();
    let cwd = s["cwd"].as_str().unwrap().to_string();
    wait_turns(&env, &id, 1).await;
    // What Claude saved of that turn.
    write_transcript(&env, &id, &[prompt("p-1", "hello"), said("a-1", "msg-1", "echo: hello")]);

    send(&env, &id, "slow").await;
    wait_activity(&env, &id, "working").await;
    let (s, v) = switch(&env, &id, json!({"mode": "terminal", "cols": 100, "rows": 30})).await;
    assert_eq!((s, v["code"].as_str()), (409, Some("turn_running")), "{v}");
    let (s, v) = switch(&env, &id, json!({"mode": "terminal", "cols": 100, "rows": 30, "interrupt": true})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!((v["mode"].as_str(), v["status"].as_str()), (Some("terminal"), Some("running")));
    assert!(env.state.ptys.is_running(&id), "the TUI runs in the session's terminal");
    let (s, v) = call(&env.app, "GET", &format!("/api/sessions/{id}/events"), None).await;
    assert_eq!((s.as_u16(), v["code"].as_str()), (409, Some("not_conversation")), "the log waits for the switch back");

    // Typed in the TUI: a prompt, an edit and an answer.
    let file = format!("{cwd}/a.txt");
    write_transcript(
        &env,
        &id,
        &[
            prompt("t-1", "from the tui"),
            json!({"type": "assistant", "uuid": "t-2", "message": {"id": "msg-t", "content": [{"type": "tool_use",
                "id": "tool-1", "name": "Edit", "input": {"file_path": file, "old_string": "x", "new_string": "y"}}]}}),
            json!({"type": "user", "uuid": "t-3", "message": {"role": "user", "content": [{"type": "tool_result",
                "tool_use_id": "tool-1", "content": "ok"}]}, "toolUseResult": {"structuredPatch": [{"oldStart": 1,
                "oldLines": 1, "newStart": 1, "newLines": 1, "lines": ["-x", "+y"]}]}}),
            said("t-4", "msg-t2", "edited it"),
            json!({"type": "system", "uuid": "t-5", "subtype": "turn_duration", "durationMs": 1200}),
        ],
    );
    let (s, v) = switch(&env, &id, json!({"mode": "conversation"})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["mode"], "conversation");
    assert!(!env.state.ptys.is_running(&id), "the TUI left on /exit");
    let all = events(&env, &id).await;
    let users: Vec<(&str, &str)> = all
        .iter()
        .filter(|e| e["event"]["kind"] == "user_message")
        .map(|e| (e["event"]["text"].as_str().unwrap(), e["event"]["source"].as_str().unwrap()))
        .collect();
    assert_eq!(users, [("hello", "pdt"), ("slow", "pdt"), ("from the tui", "terminal")], "nothing imported twice");
    let edit = all.iter().find(|e| e["event"]["kind"] == "tool_call" && e["event"]["tool"] == "Edit").unwrap();
    assert_eq!(edit["event"]["diff"], "--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-x\n+y\n");
    assert!(all.iter().any(|e| e["event"]["kind"] == "turn_diff"));
    assert_eq!(agent_text(&all).last().map(String::as_str), Some("edited it"));
    assert!(all.iter().any(|e| e["event"]["text"] == "Continued in the terminal."));
    wait_activity(&env, &id, "idle").await;

    // The next message resumes Claude headless on the same conversation.
    send(&env, &id, "who").await;
    let all = wait_for(&env, &id, "who's answer", |e| {
        e["kind"] == "agent_message" && e["markdown"].as_str().is_some_and(|m| m.starts_with("session"))
    })
    .await;
    assert!(agent_text(&all).last().unwrap().contains("resumed=true"), "{:?}", agent_text(&all));
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn clear_in_the_terminal_moves_the_session_to_the_new_conversation() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let s = new_conversation(&env, json!({"mode": "terminal"})).await;
    let id = s["id"].as_str().unwrap().to_string();
    write_transcript(&env, &id, &[prompt("p-1", "before the clear"), said("a-1", "msg-1", "old answer")]);
    let new_id = "6dc3d2d6-0b1e-4c1a-9f3e-2a7b8c9d0e1f";
    let hook =
        |sid: &str| json!({"source": "claude", "event": "SessionStart", "sessionId": sid, "startSource": "clear"});
    for body in [hook(&id), hook("not-a-uuid")] {
        let (st, v) = call(&env.app, "POST", &format!("/api/sessions/{id}/activity"), Some(body)).await;
        assert_eq!(st.as_u16(), 204, "{v}");
    }
    assert_eq!(session(&env, &id).await["externalSessionId"], Value::Null, "same or bad id: nothing moves");
    // `/clear` typed in the TUI: its SessionStart hook names the new conversation (twice: only one divider).
    for _ in 0..2 {
        let (st, v) = call(&env.app, "POST", &format!("/api/sessions/{id}/activity"), Some(hook(new_id))).await;
        assert_eq!(st.as_u16(), 204, "{v}");
    }
    assert_eq!(session(&env, &id).await["externalSessionId"], new_id);
    write_transcript(&env, new_id, &[prompt("n-1", "after the clear"), said("n-2", "msg-2", "new answer")]);

    let (s, v) = switch(&env, &id, json!({"mode": "conversation"})).await;
    assert_eq!(s, 200, "{v}");
    let all = events(&env, &id).await;
    let kinds: Vec<&str> = all
        .iter()
        .map(|e| e["event"]["kind"].as_str().unwrap())
        .filter(|k| matches!(*k, "user_message" | "conversation_reset"))
        .collect();
    assert_eq!(kinds, ["user_message", "conversation_reset", "user_message"], "{all:#?}");
    assert_eq!(agent_text(&all), ["old answer", "new answer"]);

    send(&env, &id, "who").await;
    let all = wait_for(&env, &id, "who's answer", |e| {
        e["kind"] == "agent_message" && e["markdown"].as_str().is_some_and(|m| m.starts_with("session"))
    })
    .await;
    let who = agent_text(&all).pop().unwrap();
    assert!(who.contains(&format!("session {new_id} resumed=true")), "{who}");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn an_old_claude_terminal_becomes_a_conversation() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let s = new_conversation(&env, json!({"mode": "terminal"})).await;
    let id = s["id"].as_str().unwrap().to_string();
    assert!(env.state.ptys.is_running(&id));
    write_transcript(&env, &id, &[prompt("p-1", "typed in the tui"), said("a-1", "msg-1", "sure")]);
    let (s, v) = switch(&env, &id, json!({"mode": "conversation"})).await;
    assert_eq!(s, 200, "{v}");
    let all = events(&env, &id).await;
    assert_eq!(agent_text(&all), ["sure"]);
    assert!(all.iter().any(|e| e["event"]["source"] == "terminal"));

    let (s, shell) = call(
        &env.app,
        "POST",
        "/api/sessions",
        Some(json!({"projectId": env.pid, "kind": "shell", "cols": 80, "rows": 24})),
    )
    .await;
    assert_eq!(s, 201, "{shell}");
    let (s, v) = switch(&env, shell["id"].as_str().unwrap(), json!({"mode": "conversation"})).await;
    assert_eq!((s, v["code"].as_str()), (409, Some("switch_unsupported")));
    call(&env.app, "DELETE", &format!("/api/sessions/{}", shell["id"].as_str().unwrap()), None).await;
}

#[tokio::test]
async fn images_are_attached_and_shown_on_the_message() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    let up = format!("/api/sessions/{id}/attachments");
    let (s, _, body) = call_raw(&env.app, "POST", &up, b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()).await;
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((s.as_u16(), v["code"].as_str()), (400, Some("unsupported_image")));
    let (s, _, body) = call_raw(&env.app, "POST", &up, PNG.to_vec()).await;
    assert_eq!(s.as_u16(), 201);
    let att: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(att["mediaType"], "image/png");
    let aid = att["id"].as_str().unwrap().to_string();

    let msg = format!("/api/sessions/{id}/messages");
    let (s, v) =
        call(&env.app, "POST", &msg, Some(json!({"text": "", "images": ["01a1546a-0000-0000-0000-000000000000"]})))
            .await;
    assert_eq!((s.as_u16(), v["code"].as_str()), (400, Some("unknown_attachment")));
    let (s, v) = call(&env.app, "POST", &msg, Some(json!({"text": "", "images": [aid]}))).await;
    assert_eq!(s.as_u16(), 202, "an image needs no text: {v}");
    assert_eq!(v["images"], json!([aid]));
    let all = wait_turns(&env, &id, 1).await;
    assert_eq!(agent_text(&all), ["saw 1 images (image/png)"]);
    let user = all.iter().find(|e| e["event"]["kind"] == "user_message").unwrap();
    assert_eq!(user["event"]["images"], json!([aid]), "the row names the attachment, for its thumbnail");
    let (s, ct, bytes) = call_raw(&env.app, "GET", &format!("{up}/{aid}"), vec![]).await;
    assert_eq!((s.as_u16(), ct.as_deref(), bytes.as_slice()), (200, Some("image/png"), PNG));
    let (_, h, bytes) = crate::common::get_bytes(&env.app, &format!("{up}/{aid}?download=1")).await;
    let saved = format!("attachment; filename=\"image-{aid}.png\"; filename*=UTF-8''image-{aid}.png");
    assert_eq!((h["content-disposition"].to_str().unwrap(), bytes.as_slice()), (saved.as_str(), PNG));
    let (s, _, _) = call_raw(&env.app, "GET", &format!("{up}/..%2F..%2Fpdt.db"), vec![]).await;
    assert_eq!(s.as_u16(), 404);
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn slash_commands_show_even_when_claude_does_not_echo_them() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({"initialPrompt": "/local"})).await["id"].as_str().unwrap().to_string();
    let all = wait_turns(&env, &id, 1).await;
    let kinds: Vec<&str> = all.iter().map(|e| e["event"]["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["turn", "user_message", "agent_message", "usage", "turn"], "{all:#?}");
    assert_eq!(all[1]["event"]["text"], "/local");
    // Nothing stays queued: the session goes idle.
    wait_activity(&env, &id, "idle").await;
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn at_suggests_files_from_the_sessions_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/main.rs"), "fn main() {}").unwrap();
    std::fs::write(repo.join("README.md"), "hi").unwrap();
    std::fs::write(repo.join(".gitignore"), "secret.txt\n").unwrap();
    std::fs::write(repo.join("secret.txt"), "x").unwrap();
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    let (s, v) = call(&env.app, "GET", &format!("/api/sessions/{id}/files?q=main"), None).await;
    assert_eq!(s.as_u16(), 200, "{v}");
    assert_eq!(v, json!(["src/main.rs"]));
    let (_, v) = call(&env.app, "GET", &format!("/api/sessions/{id}/files?q="), None).await;
    assert!(!v.as_array().unwrap().iter().any(|p| p == "secret.txt"), "ignored files stay out: {v}");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn the_events_socket_replays_then_streams_live() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = with_host_guard(router(env.state.clone(), None), vec![format!("127.0.0.1:{port}")]);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let id = new_conversation(&env, json!({"initialPrompt": "one"})).await["id"].as_str().unwrap().to_string();
    wait_turns(&env, &id, 1).await;
    let url = format!("ws://127.0.0.1:{port}/api/sessions/{id}/events?after=0");
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let mut frames = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
        let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
        let ready = v["type"] == "ready";
        frames.push(v);
        if ready {
            break;
        }
    }
    let types: Vec<&str> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    assert_eq!(types.iter().filter(|t| **t == "event").count(), 5, "{frames:#?}");
    assert_eq!(&types[types.len() - 2..], ["state", "ready"]);
    assert_eq!(frames[frames.len() - 2]["state"]["live"], true);
    send(&env, &id, "two").await;
    let mut saw_delta = false;
    let mut saw_final = false;
    while !saw_final {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
        let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
        if v["type"] == "delta" {
            saw_delta = true;
        }
        if v["type"] == "event"
            && v["event"]["event"]["kind"] == "agent_message"
            && v["event"]["event"]["phase"] == "final"
        {
            assert_eq!(v["event"]["event"]["markdown"], "echo: two");
            saw_final = true;
        }
    }
    assert!(saw_delta, "text streams before the message is stored");
    // A terminal session has no events.
    let (_, shell) = call(
        &env.app,
        "POST",
        "/api/sessions",
        Some(json!({"projectId": env.pid, "kind": "shell", "cols": 80, "rows": 24})),
    )
    .await;
    let (st, v) = call(&env.app, "GET", &format!("/api/sessions/{}/events", shell["id"].as_str().unwrap()), None).await;
    assert_eq!((st.as_u16(), v["code"].as_str()), (409, Some("not_conversation")));
    call(&env.app, "POST", &format!("/api/sessions/{}/kill", shell["id"].as_str().unwrap()), None).await;
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

/// Serves the app on a free port (the events socket needs a real connection): the port.
async fn serve(state: &AppState) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = with_host_guard(router(state.clone(), None), vec![format!("127.0.0.1:{port}")]);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

/// What the events socket replays, up to `ready`.
async fn replayed(port: u16, id: &str) -> Vec<Value> {
    replayed_after(port, id, 0).await
}

/// What the events socket replays to a viewer that has seen up to seq `after`, up to `ready`.
async fn replayed_after(port: u16, id: &str, after: i64) -> Vec<Value> {
    let url = format!("ws://127.0.0.1:{port}/api/sessions/{id}/events?after={after}");
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let mut frames = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
        let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
        let ready = v["type"] == "ready";
        frames.push(v);
        if ready {
            return frames;
        }
    }
}

#[tokio::test]
async fn a_long_conversation_replays_only_its_latest_events_and_pages_back_from_there() {
    use pdt_core::conversation::{AgentEvent, MessagePhase, OUTPUT_PREVIEW, TAIL, ToolStatus};
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let port = serve(&env.state).await;
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
    let st = &env.state.store;
    let n = TAIL + 50;
    for i in 1..=n {
        let say =
            AgentEvent::AgentMessage { id: format!("m{i}"), markdown: format!("row {i}"), phase: MessagePhase::Final };
        let item = format!("m:{i}");
        let e = pdt_store::NewEvent { ts: i, item_id: Some(&item), turn_id: None, event: &say, raw: None };
        st.upsert_session_event(&id, e).await.unwrap();
    }
    let long = "x".repeat(OUTPUT_PREVIEW + 10);
    let tool = AgentEvent::ToolCall {
        id: "t1".into(),
        tool: "Bash".into(),
        title: "cat big".into(),
        input: json!({}),
        status: ToolStatus::Done,
        output: Some(long.clone()),
        exit_code: None,
        diff: None,
        parent_id: None,
    };
    let e = pdt_store::NewEvent { ts: n + 1, item_id: Some("t:t1"), turn_id: None, event: &tool, raw: None };
    st.upsert_session_event(&id, e).await.unwrap();
    // An early row changed late: newest by seq, but not among the latest by place.
    let edited =
        AgentEvent::AgentMessage { id: "m1".into(), markdown: "row 1, edited".into(), phase: MessagePhase::Final };
    let e = pdt_store::NewEvent { ts: n + 2, item_id: Some("m:1"), turn_id: None, event: &edited, raw: None };
    let top = st.upsert_session_event(&id, e).await.unwrap().seq;
    let all = events(&env, &id).await;
    let mut by_pos: Vec<i64> = all.iter().map(|e| e["pos"].as_i64().unwrap()).collect();
    by_pos.sort();
    let from = by_pos[by_pos.len() - TAIL as usize];

    // Opened fresh: a `tail` frame, then the latest TAIL events by place (in seq order), then the state and `ready`.
    let frames = replayed(port, &id).await;
    assert_eq!(frames[0], json!({"type": "tail", "from": from, "earlier": true}));
    let sent: Vec<&Value> = frames.iter().filter(|f| f["type"] == "event").map(|f| &f["event"]).collect();
    assert_eq!(sent.len(), TAIL as usize);
    assert!(sent.iter().all(|e| e["pos"].as_i64().unwrap() >= from), "only the latest by place");
    let seqs: Vec<i64> = sent.iter().map(|e| e["seq"].as_i64().unwrap()).collect();
    assert!(seqs.is_sorted(), "{seqs:?}");
    assert_eq!(frames.last().unwrap()["type"], "ready");
    // The long output is a preview that says how long the whole is.
    let big = sent.iter().find(|e| e["itemId"] == "t:t1").unwrap();
    assert_eq!(big["event"]["output"].as_str().unwrap().len(), OUTPUT_PREVIEW);
    assert_eq!(big["outputBytes"], long.len());

    // Earlier rows a page at a time, back from `from`, oldest first.
    let (s, page) = call(&env.app, "GET", &format!("/api/sessions/{id}/events?before={from}&limit=30"), None).await;
    assert_eq!(s.as_u16(), 200, "{page}");
    let pos: Vec<i64> = page.as_array().unwrap().iter().map(|e| e["pos"].as_i64().unwrap()).collect();
    assert_eq!(pos, by_pos[by_pos.len() - TAIL as usize - 30..by_pos.len() - TAIL as usize]);
    let (_, page) = call(&env.app, "GET", &format!("/api/sessions/{id}/events?before={}", by_pos[2]), None).await;
    assert_eq!(page.as_array().unwrap().len(), 2);
    assert_eq!(page[0]["event"]["markdown"], "row 1, edited");
    // The whole output, when asked for.
    let (_, whole) = call(&env.app, "GET", &format!("/api/sessions/{id}/events?item=t:t1"), None).await;
    assert_eq!(whole[0]["event"]["output"].as_str().unwrap().len(), long.len());
    assert!(whole[0].get("outputBytes").is_none());
    let (_, none) = call(&env.app, "GET", &format!("/api/sessions/{id}/events?item=nope"), None).await;
    assert_eq!(none, json!([]));

    // A viewer catching up on a few events gets just those; one that missed more than TAIL starts over from the tail.
    let frames = replayed_after(port, &id, top - 2).await;
    let types: Vec<&str> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["event", "event", "state", "ready"]);
    let frames = replayed_after(port, &id, 3).await;
    assert_eq!(frames[0]["type"], "tail");
    assert_eq!(frames.iter().filter(|f| f["type"] == "event").count(), TAIL as usize);
}

#[tokio::test]
async fn events_that_could_not_be_stored_wait_and_are_stored_in_order_and_the_message_leaves_the_queue() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let port = serve(&env.state).await;
    let id = new_conversation(&env, json!({"initialPrompt": "one"})).await["id"].as_str().unwrap().to_string();
    wait_turns(&env, &id, 1).await;
    let before = events(&env, &id).await.len();
    // The disk fills: no conversation event can be stored.
    disk_full(&tmp.path().join("pdt.db"), "session_events", Some("1")).await;
    send(&env, &id, "two").await;
    // The agent took the message and answered: it leaves the queue and the turn ends, though nothing was stored.
    wait_activity(&env, &id, "idle").await;
    assert_eq!(events(&env, &id).await.len(), before, "nothing stored yet");
    let frames = replayed(port, &id).await;
    let state = frames.iter().rev().find(|f| f["type"] == "state").unwrap();
    assert_eq!(state["state"]["pending"], json!([]), "not shown as queued");
    assert_eq!(state["state"]["turnRunning"], false);
    assert!(!frames.iter().any(|f| f["type"] == "delta"), "no streamed text is left over: {frames:#?}");

    // Writes work again: the waiting events are stored, in the order they came, once each.
    disk_full(&tmp.path().join("pdt.db"), "session_events", None).await;
    let all = wait_turns(&env, &id, 2).await;
    assert_eq!(all.len(), before + 4, "the usage row is updated in place: {all:#?}");
    assert_eq!(all[6]["event"]["text"], "two");
    assert_eq!(agent_text(&all), ["echo: one", "echo: two"]);
    // Stored in the order they happened (the usage row, updated, too).
    let mut by_seq = all.clone();
    by_seq.sort_by_key(|e| e["seq"].as_i64());
    let kinds: Vec<&str> = by_seq[before - 1..].iter().map(|e| e["event"]["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["turn", "user_message", "agent_message", "usage", "turn"], "{by_seq:#?}");
    // A viewer that reconnects sees each once, in order.
    let frames = replayed(port, &id).await;
    let replay: Vec<&str> = frames
        .iter()
        .filter(|f| f["type"] == "event")
        .filter_map(|f| f["event"]["event"]["text"].as_str().or(f["event"]["event"]["markdown"].as_str()))
        .collect();
    assert_eq!(replay, ["one", "echo: one", "two", "echo: two"]);
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

#[tokio::test]
async fn a_gap_left_by_lost_writes_is_filled_in_from_claudes_transcript() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let id = new_conversation(&env, json!({})).await["id"].as_str().unwrap().to_string();
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
    // What Claude saved: two turns. PDT stored the first and the end of the second; the prompt and the first reply of
    // the second were lost (its writes failed and pdtd stopped before they were retried).
    write_transcript(
        &env,
        &id,
        &[
            prompt("p-1", "hello"),
            said("a-1", "msg-1", "hi"),
            json!({"type": "system", "uuid": "d-1", "subtype": "turn_duration", "durationMs": 10}),
            prompt("p-2", "clean up"),
            said("a-2", "msg-2", "Recommended now: delete the build folders"),
            json!({"type": "assistant", "uuid": "a-3", "message": {"id": "msg-3", "content": [{"type": "tool_use",
                "id": "tool-1", "name": "Bash", "input": {"command": "ls"}}]}}),
            json!({"type": "user", "uuid": "a-4", "message": {"role": "user", "content": [{"type": "tool_result",
                "tool_use_id": "tool-1", "content": "ok"}]}}),
            said("a-5", "msg-4", "Done."),
        ],
    );
    let st = &env.state.store;
    use pdt_core::conversation::*;
    let start = AgentEvent::Turn { phase: TurnPhase::Started, status: None, duration_ms: None, reason: None };
    let end = AgentEvent::Turn {
        phase: TurnPhase::Ended,
        status: Some(TurnStatus::Completed),
        duration_ms: None,
        reason: None,
    };
    let user =
        |t: &str| AgentEvent::UserMessage { text: t.into(), images: vec![], source: MessageSource::Pdt, pdt: None };
    let say =
        |id: &str, t: &str| AgentEvent::AgentMessage { id: id.into(), markdown: t.into(), phase: MessagePhase::Final };
    let rows = [
        ("turn:p-1", "p-1", start.clone()),
        ("u:p-1", "p-1", user("hello")),
        ("m:msg-1", "p-1", say("msg-1", "hi")),
        ("turn-end:p-1", "p-1", end.clone()),
        ("turn:p-2", "p-2", start),
        ("m:msg-4", "p-2", say("msg-4", "Done.")),
        ("turn-end:p-2", "p-2", end),
    ];
    for (item, turn, event) in &rows {
        let e = pdt_store::NewEvent { ts: 5, item_id: Some(item), turn_id: Some(turn), event, raw: None };
        st.upsert_session_event(&id, e).await.unwrap();
    }
    // The next pdtd fills the gap in once the conversation loads, without holding up its first viewer, who gets what
    // it fills in as live events (PDT-619).
    let mut fresh = common::app_state(st.clone(), tmp.path());
    fresh.platform = env.state.platform.clone();
    let port = serve(&fresh).await;
    let url = format!("ws://127.0.0.1:{port}/api/sessions/{id}/events?after=0");
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    // As the web client keeps them: the latest version of each row, in `pos` order.
    let mut seen: std::collections::HashMap<String, Value> = Default::default();
    let shown = |seen: &std::collections::HashMap<String, Value>| {
        let mut rows: Vec<&Value> = seen.values().collect();
        rows.sort_by_key(|e| e["pos"].as_i64());
        rows.iter().map(|e| e["itemId"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    while seen.len() < 10 {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
        let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
        if v["type"] == "event" {
            let e = v["event"].clone();
            let key = e["itemId"].as_str().unwrap().to_string();
            if seen.get(&key).is_none_or(|old| old["seq"].as_i64() < e["seq"].as_i64()) {
                seen.insert(key, e);
            }
        }
    }
    replayed(port, &id).await;
    let all = events(&env, &id).await;
    let items: Vec<&str> = all.iter().map(|e| e["itemId"].as_str().unwrap()).collect();
    assert_eq!(
        items,
        [
            "turn:p-1",
            "u:p-1",
            "m:msg-1",
            "turn-end:p-1",
            "turn:p-2",
            "u:p-2",
            "m:msg-2",
            "t:tool-1",
            "m:msg-4",
            "turn-end:p-2"
        ],
        "{all:#?}"
    );
    let lost = &all[5]["event"];
    assert_eq!((lost["text"].as_str(), lost["source"].as_str()), (Some("clean up"), Some("pdt")));
    assert_eq!(all[7]["event"]["status"], "done");
    // A viewer replaying from scratch gets each row once, in order.
    let frames = replayed(port, &id).await;
    let replay: Vec<&str> =
        frames.iter().filter(|f| f["type"] == "event").map(|f| f["event"]["itemId"].as_str().unwrap()).collect();
    let mut sorted = frames.iter().filter(|f| f["type"] == "event").collect::<Vec<_>>();
    sorted.sort_by_key(|f| f["event"]["pos"].as_i64());
    let by_pos: Vec<&str> = sorted.iter().map(|f| f["event"]["itemId"].as_str().unwrap()).collect();
    assert_eq!(replay.len(), 10);
    assert_eq!(by_pos, items);
    assert_eq!(shown(&seen), items, "the first viewer has every row in its place");
}

#[tokio::test]
async fn a_conversation_is_named_after_its_first_message_unless_renamed() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    let s = new_conversation(&env, json!({"initialPrompt": "Split the login form\nin two"})).await;
    assert_eq!(s["title"], "Split the login form", "named after the prompt it starts with");
    call(&env.app, "POST", &format!("/api/sessions/{}/kill", s["id"].as_str().unwrap()), None).await;

    let s = new_conversation(&env, json!({})).await;
    let id = s["id"].as_str().unwrap();
    assert_eq!(s["title"], "P", "the project until the user writes");
    send(&env, id, "## Store sessions in which DB?\nmore").await;
    assert_eq!(session(&env, id).await["title"], "Store sessions in which DB?");
    send(&env, id, "and another thing").await;
    assert_eq!(session(&env, id).await["title"], "Store sessions in which DB?", "only the first message names it");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;

    let s = new_conversation(&env, json!({})).await;
    let id = s["id"].as_str().unwrap();
    let (st, _) = call(&env.app, "PATCH", &format!("/api/sessions/{id}"), Some(json!({"title": "Mine"}))).await;
    assert_eq!(st, 200);
    send(&env, id, "hello").await;
    assert_eq!(session(&env, id).await["title"], "Mine", "the user's rename wins");
    send(&env, id, "and later").await;
    assert_eq!(session(&env, id).await["title"], "Mine");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;

    // Named after its project by the user, it stays so after any later message (PDT-739).
    let s = new_conversation(&env, json!({})).await;
    let id = s["id"].as_str().unwrap();
    send(&env, id, "First").await;
    let (st, _) = call(&env.app, "PATCH", &format!("/api/sessions/{id}"), Some(json!({"title": "P"}))).await;
    assert_eq!(st, 200);
    send(&env, id, "Cut a release").await;
    assert_eq!(session(&env, id).await["title"], "P", "a title equal to the project's name, set by the user");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;

    // A first message with nothing to name it after uses up the naming.
    let s = new_conversation(&env, json!({})).await;
    let id = s["id"].as_str().unwrap();
    send(&env, id, "##").await;
    send(&env, id, "Second").await;
    assert_eq!(session(&env, id).await["title"], "P", "only the first message names it");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}

/// PDT-785: a secret in the first message never reaches the title it gives, from the first prompt or a later message.
#[tokio::test]
async fn a_title_from_the_first_message_is_redacted() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup(tmp.path()).await;
    env.state.store.redactor().set("TOKEN", "hunter2-value");
    let s = new_conversation(&env, json!({"initialPrompt": "Use hunter2-value to sign in"})).await;
    assert_eq!(s["title"], "Use [secret:TOKEN] to sign in", "from the first prompt");
    call(&env.app, "POST", &format!("/api/sessions/{}/kill", s["id"].as_str().unwrap()), None).await;

    let s = new_conversation(&env, json!({})).await;
    let id = s["id"].as_str().unwrap();
    // The value sits across where the title is cut: no part of it is kept.
    send(&env, id, &format!("{}hunter2-value", "x".repeat(50))).await;
    let title = session(&env, id).await["title"].as_str().unwrap().to_string();
    assert!(!title.contains("hunt"), "{title}");
    call(&env.app, "POST", &format!("/api/sessions/{id}/kill"), None).await;
}
