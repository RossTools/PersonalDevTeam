//! PDT-125: the user's todo list over the API: add, edit, check off, reorder, link to a project or ticket, delete.
//! PDT-140: due dates, and the one reminder each makes. PDT-227: a Markdown body.

use crate::common;

use axum::http::StatusCode;
use common::call;
use serde_json::{Value, json};

struct Env {
    app: axum::Router,
    state: pdt_api::AppState,
    project: String,
    ticket: String,
    _tmp: tempfile::TempDir,
}

/// A project `P` (key `PX`) with one ticket, `PX-1`.
async fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    crate::common::init_repo(&repo);
    let store = pdt_store::Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let state = common::app_state(store, tmp.path());
    let app = pdt_api::router(state.clone(), None);
    let (s, p) = call(
        &app,
        "POST",
        "/api/projects",
        Some(json!({"name": "P", "key": "PX", "repoPath": repo.to_string_lossy()})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let project = p["id"].as_str().unwrap().to_string();
    let (s, t) =
        call(&app, "POST", &format!("/api/projects/{project}/tickets"), Some(json!({"title": "Fix the login"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    Env { app, state, project, ticket: t["id"].as_str().unwrap().to_string(), _tmp: tmp }
}

async fn add(env: &Env, body: Value) -> Value {
    let (s, v) = call(&env.app, "POST", "/api/todos", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v
}

async fn patch(env: &Env, id: &str, body: Value) -> Value {
    let (s, v) = call(&env.app, "PATCH", &format!("/api/todos/{id}"), Some(body)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

async fn titles(env: &Env, query: &str) -> Vec<String> {
    let (s, v) = call(&env.app, "GET", &format!("/api/todos{query}"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v.as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn todos_are_added_edited_checked_off_reordered_and_deleted() {
    let env = setup().await;
    let first = add(&env, json!({"title": "  Write the plan "})).await;
    assert_eq!(
        (&first["title"], &first["done"], &first["projectId"]),
        (&json!("Write the plan"), &json!(false), &Value::Null)
    );
    let second = add(&env, json!({"title": "Call Sam"})).await;
    assert_eq!(titles(&env, "").await, ["Call Sam", "Write the plan"], "new todos go on top");

    // Edit and reorder.
    let id = first["id"].as_str().unwrap();
    let moved =
        patch(&env, id, json!({"title": "Write the spec", "position": second["position"].as_f64().unwrap() - 1.0}))
            .await;
    assert_eq!(moved["title"], "Write the spec");
    assert_eq!(titles(&env, "").await, ["Write the spec", "Call Sam"]);
    assert_eq!(moved["body"], "", "no body yet");

    // A body: Markdown, on many lines; cleared with "".
    let noted = patch(&env, id, json!({"body": "## Outline\n\n- intro\n- **scope**\n"})).await;
    assert_eq!(
        (&noted["body"], &noted["title"]),
        (&json!("## Outline\n\n- intro\n- **scope**\n"), &json!("Write the spec"))
    );
    assert_eq!(patch(&env, id, json!({"done": false})).await["body"], noted["body"], "other edits keep it");
    assert_eq!(patch(&env, id, json!({"body": ""})).await["body"], "");
    let (s, _) =
        call(&env.app, "PATCH", &format!("/api/todos/{id}"), Some(json!({"body": "x".repeat(65 * 1024)}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "too long");
    let with = add(&env, json!({"title": "With notes", "body": "Ask about *dates*."})).await;
    assert_eq!(with["body"], "Ask about *dates*.");
    let (s, _) = call(&env.app, "DELETE", &format!("/api/todos/{}", with["id"].as_str().unwrap()), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // Check off, and back.
    let done = patch(&env, id, json!({"done": true})).await;
    assert!(done["doneAt"].is_number(), "{done}");
    assert_eq!(titles(&env, "?done=true").await, ["Write the spec"]);
    assert_eq!(titles(&env, "?done=false").await, ["Call Sam"]);
    assert_eq!(titles(&env, "").await, ["Call Sam", "Write the spec"], "done ones come after the open ones");
    let open = patch(&env, id, json!({"done": false})).await;
    assert_eq!(open["doneAt"], Value::Null);

    // Bad input.
    let (s, v) = call(&env.app, "POST", "/api/todos", Some(json!({"title": "  "}))).await;
    assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_input")));
    let (s, _) = call(&env.app, "POST", "/api/todos", Some(json!({"title": "x", "project": "NOPE"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(&env.app, "PATCH", "/api/todos/missing", Some(json!({"done": true}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // Delete.
    let (s, _) = call(&env.app, "DELETE", &format!("/api/todos/{id}"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(&env.app, "DELETE", &format!("/api/todos/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(titles(&env, "").await, ["Call Sam"]);
}

#[tokio::test]
async fn clearing_deletes_many_todos_together() {
    let env = setup().await;
    let a = add(&env, json!({"title": "Write the spec"})).await;
    let b = add(&env, json!({"title": "Call Sam"})).await;
    add(&env, json!({"title": "Keep me"})).await;
    let ids = [a["id"].as_str().unwrap(), b["id"].as_str().unwrap()];

    // Already gone ones are skipped, not an error: another tab may have cleared them.
    let body = json!({"ids": [ids[0], ids[1], "missing"]});
    let (s, v) = call(&env.app, "POST", "/api/todos/delete", Some(body)).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(titles(&env, "").await, ["Keep me"]);

    let (s, _) = call(&env.app, "POST", "/api/todos/delete", Some(json!({"ids": []}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, v) = call(&env.app, "POST", "/api/todos/delete", Some(json!({"ids": "x"}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let many: Vec<String> = (0..1001).map(|i| i.to_string()).collect();
    let (s, _) = call(&env.app, "POST", "/api/todos/delete", Some(json!({"ids": many}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(titles(&env, "").await, ["Keep me"]);
}

#[tokio::test]
async fn todos_link_to_a_project_or_a_ticket_and_filter_by_project() {
    let env = setup().await;
    let loose = add(&env, json!({"title": "Buy milk"})).await;
    let by_key = add(&env, json!({"title": "Review PRs", "project": "PX"})).await;
    assert_eq!((&by_key["projectId"], &by_key["projectKey"]), (&json!(env.project), &json!("PX")));

    // A ticket brings its project along; its key and title come with the todo.
    let linked = patch(&env, loose["id"].as_str().unwrap(), json!({"ticket": "PX-1"})).await;
    assert_eq!(
        (&linked["ticketId"], &linked["ticketKey"], &linked["ticketTitle"], &linked["projectKey"]),
        (&json!(env.ticket), &json!("PX-1"), &json!("Fix the login"), &json!("PX"))
    );
    let mut by_project = titles(&env, &format!("?project={}", env.project)).await;
    by_project.sort();
    assert_eq!(by_project, ["Buy milk", "Review PRs"]);
    assert_eq!(titles(&env, "?project=PX&done=true").await, Vec::<String>::new());

    // Moving it to no project drops the ticket, which lives in one.
    let moved = patch(&env, loose["id"].as_str().unwrap(), json!({"project": ""})).await;
    assert_eq!((&moved["ticketId"], &moved["projectId"]), (&Value::Null, &Value::Null));
    patch(&env, loose["id"].as_str().unwrap(), json!({"ticket": "PX-1"})).await;
    let kept = patch(&env, loose["id"].as_str().unwrap(), json!({"project": "PX"})).await;
    assert_eq!(kept["ticketKey"], "PX-1", "the same project keeps it");

    // `""` removes a link.
    let unlinked = patch(&env, loose["id"].as_str().unwrap(), json!({"ticket": "", "project": ""})).await;
    assert_eq!((&unlinked["ticketId"], &unlinked["projectId"]), (&Value::Null, &Value::Null));
    assert_eq!(titles(&env, "?project=PX").await, ["Review PRs"]);

    let made = add(&env, json!({"title": "Ship it", "ticket": env.ticket})).await;
    assert_eq!(made["projectId"], json!(env.project));
    let (s, _) = call(
        &env.app,
        "PATCH",
        &format!("/api/todos/{}", made["id"].as_str().unwrap()),
        Some(json!({"ticket": "PX-99"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn done_todos_are_the_latest_of_the_project_asked_for() {
    let env = setup().await;
    // A project's finished todo, then 200 newer elsewhere (straight into the store: 200 over the API is slow).
    let ours = add(&env, json!({"title": "Ours", "project": "PX"})).await;
    patch(&env, ours["id"].as_str().unwrap(), json!({"done": true})).await;
    let done_at = env.state.store.get_todo(ours["id"].as_str().unwrap()).await.unwrap().unwrap().done_at.unwrap();
    for i in 0..200 {
        let at = done_at + 1 + i;
        env.state
            .store
            .insert_todo(&pdt_core::todo::Todo {
                id: format!("other-{i:03}"),
                project_id: None,
                ticket_id: None,
                title: format!("Other {i:03}"),
                body: String::new(),
                done: true,
                position: 0.0,
                created_at: at,
                updated_at: at,
                done_at: Some(at),
                project_key: None,
                ticket_key: None,
                ticket_title: None,
                due_on: None,
                due_time: None,
                recurrence: None,
            })
            .await
            .unwrap();
    }
    add(&env, json!({"title": "Open"})).await;

    // Left out, `recentDone` is 200: every open todo and the 200 latest done, which crowd ours out.
    let all = titles(&env, "").await;
    assert_eq!(all.len(), 201, "{all:?}");
    assert!(!all.contains(&"Ours".to_string()));
    // Asked for with the project, it is the project's own latest.
    assert_eq!(titles(&env, "?project=PX&recentDone=200").await, ["Ours"]);
    assert_eq!(titles(&env, "?recentDone=2").await, ["Open", "Other 199", "Other 198"]);
    assert_eq!(titles(&env, "?recentDone=-1").await, ["Open"], "clamped to none");
    assert_eq!(titles(&env, "?recentDone=100000").await.len(), 202, "clamped to 1000: all of them");
}

#[tokio::test]
async fn due_dates_are_set_changed_and_cleared() {
    let env = setup().await;
    let t = add(&env, json!({"title": "Pay rent", "dueOn": "2026-11-01"})).await;
    assert_eq!((&t["dueOn"], &t["dueTime"]), (&json!("2026-11-01"), &Value::Null));
    let id = t["id"].as_str().unwrap();

    let timed = patch(&env, id, json!({"dueOn": "2026-11-02", "dueTime": "09:30"})).await;
    assert_eq!((&timed["dueOn"], &timed["dueTime"]), (&json!("2026-11-02"), &json!("09:30")));
    let untimed = patch(&env, id, json!({"dueTime": ""})).await;
    assert_eq!((&untimed["dueOn"], &untimed["dueTime"]), (&json!("2026-11-02"), &Value::Null));
    patch(&env, id, json!({"dueTime": "18:00"})).await;
    let cleared = patch(&env, id, json!({"dueOn": ""})).await;
    assert_eq!((&cleared["dueOn"], &cleared["dueTime"]), (&Value::Null, &Value::Null), "the time goes with the date");
    let untouched = patch(&env, id, json!({"title": "Pay the rent"})).await;
    assert_eq!(untouched["dueOn"], Value::Null);

    for bad in [
        json!({"dueOn": "2026-02-30"}),
        json!({"dueOn": "soon"}),
        json!({"dueTime": "9am"}),
        json!({"dueTime": "10:00"}),
    ] {
        let (s, v) = call(&env.app, "PATCH", &format!("/api/todos/{id}"), Some(bad.clone())).await;
        assert_eq!((s, v["code"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_input")), "{bad}");
    }
    let (s, _) = call(&env.app, "POST", "/api/todos", Some(json!({"title": "x", "dueOn": "11/01/2026"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(&env.app, "POST", "/api/todos", Some(json!({"title": "x", "dueTime": "10:00"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "a time needs a date");
}

/// The live `todo.due` rows: (title, body, target todo id).
async fn reminders(app: &axum::Router) -> Vec<(String, String, String)> {
    let (s, v) = call(app, "GET", "/api/notifications?section=updates", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["kind"] == "todo.due" && n["clearedAt"].is_null())
        .map(|n| {
            assert_eq!(n["target"]["kind"], "todo", "{n}");
            let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
            (s(&n["title"]), s(&n["body"]), s(&n["target"]["id"]))
        })
        .collect()
}

#[tokio::test]
async fn a_todo_coming_due_reminds_once_and_clears_when_done_or_re_dated() {
    let env = setup().await;
    let due = add(&env, json!({"title": "Renew passport", "dueOn": "2020-01-01", "ticket": "PX-1"})).await;
    let id = due["id"].as_str().unwrap();
    add(&env, json!({"title": "Later", "dueOn": "2999-01-01"})).await;
    add(&env, json!({"title": "Undated"})).await;
    let done = add(&env, json!({"title": "Already done", "dueOn": "2020-01-01"})).await;
    patch(&env, done["id"].as_str().unwrap(), json!({"done": true})).await;

    for _ in 0..3 {
        pdt_api::sync_notifications(&env.state).await;
    }
    assert_eq!(
        reminders(&env.app).await,
        [("Renew passport".into(), "PX-1 · Overdue since 2020-01-01".into(), id.to_string())],
        "exactly one, none for a done todo or one not due yet"
    );

    // Done clears it, and reopening doesn't remind again for the same date.
    patch(&env, id, json!({"done": true})).await;
    pdt_api::sync_notifications(&env.state).await;
    assert!(reminders(&env.app).await.is_empty());
    patch(&env, id, json!({"done": false})).await;
    pdt_api::sync_notifications(&env.state).await;
    assert!(reminders(&env.app).await.is_empty(), "one per due date");

    // A new date is a new reminder once it comes; a future one clears it.
    patch(&env, id, json!({"dueOn": "2020-01-02", "dueTime": "08:00"})).await;
    pdt_api::sync_notifications(&env.state).await;
    let r = reminders(&env.app).await;
    assert_eq!(r.len(), 1, "{r:?}");
    patch(&env, id, json!({"dueOn": "2999-01-01"})).await;
    pdt_api::sync_notifications(&env.state).await;
    assert!(reminders(&env.app).await.is_empty(), "re-dated into the future");

    // Deleting it clears its reminder.
    let gone = add(&env, json!({"title": "Gone", "dueOn": "2020-01-01"})).await;
    pdt_api::sync_notifications(&env.state).await;
    assert_eq!(reminders(&env.app).await.len(), 1);
    call(&env.app, "DELETE", &format!("/api/todos/{}", gone["id"].as_str().unwrap()), None).await;
    pdt_api::sync_notifications(&env.state).await;
    assert!(reminders(&env.app).await.is_empty());
}

#[tokio::test]
async fn a_reminder_missed_while_pdtd_was_down_comes_once_on_start() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("pdt.db");
    // Added while no notifier ran (pdtd down at the due moment).
    {
        let store = pdt_store::Store::open(&db).await.unwrap();
        let app = pdt_api::router(common::app_state(store.clone(), tmp.path()), None);
        let (s, v) =
            call(&app, "POST", "/api/todos", Some(json!({"title": "Call the bank", "dueOn": "2020-01-01"}))).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        store.close().await;
    }
    for start in 0..2 {
        let store = pdt_store::Store::open(&db).await.unwrap();
        let state = common::app_state(store.clone(), tmp.path());
        let app = pdt_api::router(state.clone(), None);
        pdt_api::sync_notifications(&state).await;
        let (_, v) = call(&app, "GET", "/api/notifications?section=updates", None).await;
        let made = v["items"].as_array().unwrap().iter().filter(|n| n["kind"] == "todo.due").count();
        assert_eq!(made, 1, "start {start}: one catch-up, not one per start");
        store.close().await;
    }
}

/// PDT-141: a repeating todo's rule.
fn weekly(days: &[u8]) -> Value {
    json!({"rule": {"every": "week", "interval": 1, "days": days}, "from": "due"})
}

async fn open_todos(env: &Env) -> Vec<Value> {
    let (s, v) = call(&env.app, "GET", "/api/todos?done=false", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v.as_array().unwrap().clone()
}

#[tokio::test]
async fn checking_off_a_repeating_todo_makes_exactly_one_next_one() {
    let env = setup().await;
    let t = add(
        &env,
        json!({"title": "Water plants", "body": "The *fern* needs less.", "dueOn": "2999-01-04", "dueTime": "08:00",
               "ticket": "PX-1", "recurrence": weekly(&[4, 1])}),
    )
    .await;
    assert_eq!(t["recurrence"], weekly(&[1, 4]), "days sorted");
    let id = t["id"].as_str().unwrap();

    // Two checks at once (2999-01-04 is a Friday): one next todo, due the Monday after.
    let (body, uri) = (json!({"done": true}), format!("/api/todos/{id}"));
    let (a, b) =
        tokio::join!(call(&env.app, "PATCH", &uri, Some(body.clone())), call(&env.app, "PATCH", &uri, Some(body)),);
    assert_eq!((a.0, b.0), (StatusCode::OK, StatusCode::OK), "{a:?} {b:?}");
    let open = open_todos(&env).await;
    assert_eq!(open.len(), 1, "{open:?}");
    let next = &open[0];
    assert_ne!(next["id"], t["id"]);
    assert_eq!(next["body"], "The *fern* needs less.", "the body carries over");
    assert_eq!(
        (&next["title"], &next["dueOn"], &next["dueTime"], &next["ticketKey"], &next["projectId"], &next["recurrence"]),
        (
            &json!("Water plants"),
            &json!("2999-01-07"),
            &json!("08:00"),
            &json!("PX-1"),
            &json!(env.project),
            &weekly(&[1, 4])
        )
    );
    // Its reminder is its own, made when it comes due.
    let dated = env.state.store.dated_open_todos().await.unwrap();
    assert_eq!(
        dated.iter().map(|(t, k)| (t.id.as_str(), k.as_deref())).collect::<Vec<_>>(),
        [(next["id"].as_str().unwrap(), None)]
    );

    // Un-checking doesn't make another, and nor does checking it off again.
    patch(&env, id, json!({"done": false})).await;
    assert_eq!(open_todos(&env).await.len(), 2);
    patch(&env, id, json!({"done": true})).await;
    assert_eq!(open_todos(&env).await.len(), 1);

    // A todo that doesn't repeat just gets done.
    let once = add(&env, json!({"title": "Once", "dueOn": "2999-01-04"})).await;
    patch(&env, once["id"].as_str().unwrap(), json!({"done": true})).await;
    assert_eq!(open_todos(&env).await.len(), 1);
}

#[tokio::test]
async fn repeating_is_set_stopped_and_validated() {
    let env = setup().await;
    let t = add(&env, json!({"title": "Standup", "dueOn": "2999-01-04"})).await;
    let id = t["id"].as_str().unwrap();
    assert_eq!(t["recurrence"], Value::Null);
    let daily = json!({"rule": {"every": "day", "interval": 1}, "from": "done"});
    let set = patch(&env, id, json!({"recurrence": daily})).await;
    assert_eq!(set["recurrence"], daily);
    let kept = patch(&env, id, json!({"title": "Daily standup"})).await;
    assert_eq!(kept["recurrence"], daily, "absent leaves it");
    let stopped = patch(&env, id, json!({"recurrence": null})).await;
    assert_eq!(stopped["recurrence"], Value::Null);
    patch(&env, id, json!({"recurrence": daily})).await;
    let undated = patch(&env, id, json!({"dueOn": ""})).await;
    assert_eq!(undated["recurrence"], Value::Null, "no date, no repeating");

    for bad in [
        json!({"recurrence": daily}),
        json!({"dueOn": "2999-01-04", "recurrence": weekly(&[])}),
        json!({"dueOn": "2999-01-04", "recurrence": {"rule": {"every": "month", "day": 32}, "from": "due"}}),
        json!({"dueOn": "2999-01-04", "recurrence": {"rule": {"every": "fortnight"}}}),
    ] {
        let (s, v) = call(&env.app, "PATCH", &format!("/api/todos/{id}"), Some(bad.clone())).await;
        assert!(s == StatusCode::BAD_REQUEST || s == StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {s} {v}");
    }
    let (s, _) = call(&env.app, "POST", "/api/todos", Some(json!({"title": "x", "recurrence": daily}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "a repeating todo needs a date");
}

#[tokio::test]
async fn deleting_a_repeating_todo_skips_it_or_stops_the_series() {
    let env = setup().await;
    let monthly = json!({"rule": {"every": "month", "day": 31}, "from": "due"});
    let t = add(&env, json!({"title": "Pay rent", "dueOn": "2999-01-31", "recurrence": monthly})).await;

    // Only this one: the next takes its place.
    let (s, _) = call(&env.app, "DELETE", &format!("/api/todos/{}?series=only", t["id"].as_str().unwrap()), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let open = open_todos(&env).await;
    assert_eq!(open.len(), 1);
    assert_eq!((&open[0]["title"], &open[0]["dueOn"]), (&json!("Pay rent"), &json!("2999-02-28")));

    // Stop the series: it goes, and nothing follows.
    let (s, _) =
        call(&env.app, "DELETE", &format!("/api/todos/{}?series=series", open[0]["id"].as_str().unwrap()), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(open_todos(&env).await.is_empty());

    // A done one is just deleted; a bad choice is refused.
    let d = add(&env, json!({"title": "Done", "dueOn": "2999-01-31", "recurrence": monthly})).await;
    let id = d["id"].as_str().unwrap();
    patch(&env, id, json!({"done": true})).await;
    let (s, _) = call(&env.app, "DELETE", &format!("/api/todos/{id}?series=maybe"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(&env.app, "DELETE", &format!("/api/todos/{id}"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(open_todos(&env).await.len(), 1, "only the next one the check made");
}
