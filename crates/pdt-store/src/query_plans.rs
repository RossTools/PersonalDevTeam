//! The plans SQLite picks for the queries pdtd's loops run every few seconds (PDT-614): each must search an index,
//! never scan a table that grows with history (the event log, timelines, workflow runs and steps).

use crate::Store;

/// The `EXPLAIN QUERY PLAN` lines for `sql`, its `?`s bound to NULL.
pub(crate) async fn plan(store: &Store, sql: &str) -> Vec<String> {
    let mut q = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    for _ in 0..sql.matches('?').count() {
        q = q.bind(None::<i64>);
    }
    q.fetch_all(&store.pool).await.unwrap().into_iter().map(|r| r.3).collect()
}

/// The lines that read a whole table or index (a partial index over open rows is fine: it stays small).
pub(crate) fn scans(plan: &[String]) -> Vec<&str> {
    plan.iter().map(String::as_str).filter(|d| d.starts_with("SCAN ")).collect()
}

#[tokio::test]
async fn the_engines_periodic_queries_search_indexes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    // The WHERE clauses of `runnable_workflow_runs`, `wake_untimed_workflow_runs`, `steps_waiting_for_*`,
    // `prune_workflow_runs` and `active_agent_steps`.
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT r.id FROM workflow_runs r JOIN workflows w ON w.id = r.workflow_id \
             WHERE r.status = 'running' OR (r.status = 'waiting' AND r.wake_at IS NOT NULL AND r.wake_at <= ?) \
             ORDER BY r.started_at, r.id",
            &[],
        ),
        ("UPDATE workflow_runs SET wake_at = ? WHERE status = 'waiting' AND wake_at IS NULL", &[]),
        (
            "SELECT r.ticket_id FROM workflow_steps s JOIN workflow_runs r ON r.id = s.run_id \
             WHERE s.status = 'waiting' AND json_extract(s.wait, '$.slot') IS NOT NULL ORDER BY s.started_at, s.id",
            &[],
        ),
        (
            "DELETE FROM workflow_runs WHERE ended_at IS NOT NULL AND ended_at < MAX(?, ?) \
             AND +status IN ('succeeded', 'quiet', 'failed', 'cancelled') \
             AND (ended_at < ? OR (status = 'quiet' AND ended_at < ? AND trigger_event_id IS NOT NULL \
                  AND run_key = trigger_node || ':' || trigger_event_id))",
            &[],
        ),
        (
            "SELECT step_id FROM agent_steps WHERE state != 'done' ORDER BY created_at",
            &["SCAN agent_steps USING INDEX agent_steps_open"],
        ),
        ("DELETE FROM events WHERE key = ? AND source = 'tickets'", &[]),
        (
            "SELECT e.ticket_id, e.data FROM ticket_events e JOIN tickets t ON t.id = e.ticket_id \
             WHERE e.kind = 'overlap' AND t.stage NOT IN ('done', 'wont_do') ORDER BY e.created_at, e.id",
            &[],
        ),
    ];
    for (sql, allowed) in cases {
        let plan = plan(&store, sql).await;
        assert_eq!(scans(&plan), *allowed, "{sql}\n{plan:#?}");
    }
}

#[tokio::test]
async fn the_polled_queries_search_indexes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    // PDT-652: `get_ticket`'s sessions, `list_attempt_sessions`, `list_sessions_by_status`, `workspace_tickets`,
    // `attempt_for_worktree`, `events_with_runs_since`, `list_workflow_runs` unfiltered, `unread_updates`,
    // `prune_inbox_items`, `list_active_runs`, `read_notifications` for a session, and deleting an attempt (its
    // sessions' `attempt_id` is set to NULL).
    let session_joins = "FROM sessions s LEFT JOIN attempts a ON a.id = s.attempt_id \
                         LEFT JOIN tickets t ON t.id = COALESCE(a.ticket_id, s.ticket_id) \
                         LEFT JOIN projects p ON p.id = t.project_id LEFT JOIN personas pe ON pe.id = s.persona_id";
    let attempt_joins = "FROM attempts a JOIN tickets t ON t.id = a.ticket_id \
                         JOIN projects p ON p.id = t.project_id LEFT JOIN worktrees w ON w.id = a.worktree_id";
    let cases: Vec<(String, &[&str])> = vec![
        (
            "SELECT s.id, pe.name FROM sessions s LEFT JOIN personas pe ON pe.id = s.persona_id \
             WHERE s.attempt_id IN (SELECT id FROM attempts WHERE ticket_id = ?) \
             OR (s.ticket_id = ? AND s.attempt_id IS NULL) ORDER BY s.created_at DESC, s.id DESC"
                .into(),
            &[],
        ),
        (format!("SELECT s.id {session_joins} WHERE s.attempt_id = ? ORDER BY s.created_at, s.id"), &[]),
        (format!("SELECT s.id {session_joins} WHERE s.status = ? ORDER BY s.created_at, s.id"), &[]),
        ("UPDATE sessions SET attempt_id = NULL WHERE attempt_id = ?".into(), &[]),
        (
            "SELECT a.workspace_id, t.id FROM attempts a JOIN tickets t ON t.id = a.ticket_id \
             JOIN projects p ON p.id = t.project_id WHERE a.workspace_id IS NOT NULL ORDER BY a.created_at, a.id"
                .into(),
            &[],
        ),
        (
            format!(
                "SELECT a.id {attempt_joins} WHERE a.worktree_id = ? \
                 ORDER BY a.state = 'active' DESC, a.created_at DESC LIMIT 1"
            ),
            &[],
        ),
        (
            "SELECT COUNT(DISTINCT trigger_event_id) FROM workflow_runs WHERE started_at >= ? \
             AND trigger_event_id IS NOT NULL AND trigger_event_id != ? \
             AND json_extract(trigger, '$.type') = ? AND json_extract(trigger, '$.' || ?) = ?"
                .into(),
            &[],
        ),
        (
            "SELECT r.id FROM workflow_runs r JOIN workflows w ON w.id = r.workflow_id WHERE 1 = 1 \
             ORDER BY r.started_at DESC, r.id DESC LIMIT ?"
                .into(),
            &["SCAN r USING INDEX workflow_runs_by_started"],
        ),
        (
            "SELECT COUNT(*) FROM notifications WHERE needs_you = 0 AND read_at IS NULL AND cleared_at IS NULL \
             AND dismissed_at IS NULL AND (? IS NULL OR project_id = ? OR project_id IS NULL)"
                .into(),
            &[],
        ),
        ("DELETE FROM inbox_items WHERE status != 'open' AND resolved_at < ?".into(), &[]),
        (
            "SELECT id FROM runs WHERE state IN ('setting_up', 'starting', 'ready', 'running') ORDER BY created_at, id"
                .into(),
            &["SCAN runs USING INDEX runs_active"],
        ),
        ("UPDATE notifications SET read_at = ? WHERE read_at IS NULL AND session_id = ?".into(), &[]),
        // PDT-754: `list_open_exec_sessions` for a link (the remote-projects poll) and for every link, and
        // `prune_exec_sessions`.
        (
            "SELECT session_id FROM exec_sessions WHERE link_id = ? AND ended_at IS NULL \
             ORDER BY created_at DESC, session_id"
                .into(),
            &[],
        ),
        (
            "SELECT session_id FROM exec_sessions WHERE ended_at IS NULL ORDER BY created_at DESC, session_id".into(),
            &["SCAN exec_sessions USING INDEX exec_sessions_open"],
        ),
        ("DELETE FROM exec_sessions WHERE ended_at IS NOT NULL AND ended_at < ?".into(), &[]),
    ];
    for (sql, allowed) in &cases {
        let plan = plan(&store, sql).await;
        assert_eq!(scans(&plan), *allowed, "{sql}\n{plan:#?}");
    }
    // PDT-753: deleting a worktree (its sessions cascade, its runs' `worktree_id` is set to NULL) and releasing a
    // deleted session's inbox items.
    for sql in [
        "DELETE FROM sessions WHERE worktree_id = ?",
        "UPDATE runs SET worktree_id = NULL WHERE worktree_id = ?",
        "UPDATE inbox_items SET session_id = NULL WHERE session_id IS NOT NULL AND session_id NOT IN (SELECT id FROM sessions)",
    ] {
        let plan = plan(&store, sql).await;
        assert!(scans(&plan).is_empty(), "{sql}\n{plan:#?}");
    }
    // Searching `notifications_feed` on `needs_you = 0` would read most of the table.
    let unread = plan(&store, &cases[8].0).await;
    assert_eq!(unread, ["SEARCH notifications USING INDEX notifications_unread (needs_you=?)"], "{unread:#?}");
}

/// The lists the UI polls every 2 s that would otherwise grow with history (PDT-753): `list_recent_sessions`,
/// `list_recent_runs`, `list_todos` with `recent_done` (with and without a project) and the documents list's links.
/// Each searches an index (only the open tabs are read whole), and the one sort is over the rows listed, never over
/// the project's history.
#[tokio::test]
async fn the_polled_lists_read_only_their_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let todos = |project: &str| {
        format!(
            "SELECT t.id FROM todos t WHERE 1 = 1{project} AND t.id IN (SELECT id FROM todos WHERE done = 0 \
             UNION ALL SELECT * FROM (SELECT id FROM todos WHERE done = 1{} ORDER BY done_at DESC, id DESC LIMIT ?)) \
             ORDER BY t.done, CASE WHEN t.done THEN -t.done_at ELSE t.position END, t.created_at",
            project.replace("+t.", "")
        )
    };
    let cases: Vec<(String, &[&str], &str)> = vec![
        (
            format!(
                "SELECT s.id FROM sessions s WHERE s.id IN ({}) ORDER BY s.created_at, s.id",
                crate::sessions::RECENT_SESSION_IDS
            ),
            &["SCAN w USING COVERING INDEX sqlite_autoindex_workspace_tabs_2"],
            "SEARCH sessions USING INDEX sessions_recent (project_id=?)",
        ),
        (
            format!("SELECT id FROM runs WHERE id IN ({}) ORDER BY created_at, id", crate::runs::recent_run_ids()),
            &["SCAN runs USING INDEX runs_active", "SCAN w USING COVERING INDEX sqlite_autoindex_workspace_tabs_3"],
            "SEARCH runs USING INDEX runs_recent (project_id=?)",
        ),
        (todos(""), &[], "SEARCH todos USING COVERING INDEX todos_done (done=?)"),
        (todos(" AND +t.project_id = ?"), &[], "SEARCH todos USING INDEX todos_done (done=?)"),
        (
            "SELECT dp.document_id, p.id, p.key, p.name FROM document_projects dp \
             JOIN projects p ON p.id = dp.project_id WHERE dp.document_id IN (?, ?) ORDER BY p.name"
                .into(),
            &[],
            "SEARCH dp USING COVERING INDEX sqlite_autoindex_document_projects_1 (document_id=?)",
        ),
        (
            "SELECT dt.document_id, t.id, p.key || '-' || t.number AS key, t.title, t.project_id \
             FROM document_tickets dt JOIN tickets t ON t.id = dt.ticket_id JOIN projects p ON p.id = t.project_id \
             WHERE dt.document_id IN (?, ?) ORDER BY p.key, t.number"
                .into(),
            &[],
            "SEARCH dt USING COVERING INDEX sqlite_autoindex_document_tickets_1 (document_id=?)",
        ),
    ];
    for (sql, allowed, searches) in &cases {
        let plan = plan(&store, sql).await;
        let scans: Vec<&str> = scans(&plan).into_iter().filter(|d| !d.starts_with("SCAN (subquery")).collect();
        assert_eq!(scans, *allowed, "{sql}\n{plan:#?}");
        assert!(plan.iter().any(|d| d == searches), "{sql}\n{plan:#?}");
        let sorts: Vec<usize> = (0..plan.len()).filter(|&i| plan[i] == "USE TEMP B-TREE FOR ORDER BY").collect();
        assert_eq!(sorts, [plan.len() - 1], "only the listed rows are sorted: {sql}\n{plan:#?}");
    }
}

/// More polled queries (PDT-832), each with the index it must search: the engine's per-step recovery check
/// (`latest_session_message`), the Inbox poll's snoozes (`inbox_snoozes`), approvals (`session_events_of_kind`) and
/// waiting sessions (`list_notifications` live needs-you), the overlaps loop (`overlap_rows` for every project) and
/// the storage loop's `prune_watches` and the Notifier's hourly `prune_notifications` (PDT-946).
#[tokio::test]
async fn the_inbox_and_loop_queries_search_their_indexes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let overlap_rows = format!("{} ORDER BY t.project_id, t.number", crate::tickets::overlap::OVERLAP_ROWS);
    let cases: &[(&str, &str)] = &[
        (
            "SELECT text FROM session_messages WHERE session_id = ? AND dedupe = ? \
             ORDER BY created_at DESC, id DESC LIMIT 1",
            "SEARCH session_messages USING INDEX session_messages_by_session (session_id=? AND dedupe=?)",
        ),
        (
            "DELETE FROM inbox_snoozes WHERE EXISTS \
             (SELECT 1 FROM inbox_items i WHERE i.id = inbox_snoozes.item_id AND i.status != 'open')",
            "SEARCH i USING INDEX sqlite_autoindex_inbox_items_1 (id=?)",
        ),
        (
            "SELECT seq FROM session_events WHERE session_id = ? AND kind = ? ORDER BY pos",
            "SEARCH session_events USING INDEX session_events_by_kind (session_id=? AND kind=?)",
        ),
        (
            "SELECT id FROM notifications WHERE dismissed_at IS NULL AND needs_you = 1 \
             AND (project_id = ? OR project_id IS NULL) AND cleared_at IS NULL \
             ORDER BY created_at DESC, seq DESC LIMIT ?",
            "SEARCH notifications USING INDEX notifications_needs_you_live (needs_you=?)",
        ),
        (&overlap_rows, "SCAN t USING INDEX tickets_open"),
        (
            "DELETE FROM watches WHERE ended_at IS NOT NULL AND ended_at < ?",
            "SEARCH watches USING INDEX watches_ended (ended_at>? AND ended_at<?)",
        ),
        (
            crate::notifications::PRUNE_NOTIFICATIONS,
            "SEARCH notifications USING INDEX notifications_feed (needs_you=? AND created_at<?)",
        ),
    ];
    for (sql, uses) in cases {
        let plan = plan(&store, sql).await;
        assert!(plan.iter().any(|d| d == uses), "{sql}\n{plan:#?}");
        let scans: Vec<&str> = scans(&plan).into_iter().filter(|d| d != uses).collect();
        assert!(scans.iter().all(|d| d.starts_with("SCAN inbox_snoozes")), "{sql}\n{plan:#?}");
        assert!(!plan.iter().any(|d| d == "USE TEMP B-TREE FOR ORDER BY"), "{sql}\n{plan:#?}");
    }
}

/// The Notifier's 2 s pass (PDT-898): the live rows of the kinds it clears (`live_notifications`), never the rows of
/// kinds that stay live until pruned, and its exited sessions' statuses in one query (`session_statuses`).
#[tokio::test]
async fn the_notifiers_pass_reads_only_rows_it_can_clear() {
    use pdt_core::notification::NotificationKind as K;
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let synced: Vec<K> = K::ALL.into_iter().filter(|k| k.cleared_by_sync()).collect();
    let cases: &[(String, &str)] = &[
        (
            crate::notifications::live_sql("id", &synced),
            "SEARCH notifications USING INDEX notifications_live_kind (kind=?)",
        ),
        (
            "SELECT id, status FROM sessions WHERE id IN (?, ?)".into(),
            "SEARCH sessions USING INDEX sqlite_autoindex_sessions_1 (id=?)",
        ),
    ];
    for (sql, searches) in cases {
        let plan = plan(&store, sql).await;
        assert!(scans(&plan).is_empty(), "{sql}\n{plan:#?}");
        assert!(plan.iter().any(|d| d == searches), "{sql}\n{plan:#?}");
        assert!(!plan.iter().any(|d| d.starts_with("USE TEMP B-TREE")), "{sql}\n{plan:#?}");
    }
}

/// Every foreign key's child column leads an index (PDT-946): without one, deleting a parent row scans the child
/// table for the rows to cascade or set to NULL.
#[tokio::test]
async fn every_foreign_key_has_a_child_index() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let unindexed: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.name, fk.\"from\" FROM sqlite_schema t, pragma_foreign_key_list(t.name) fk \
         WHERE t.type = 'table' AND NOT EXISTS (SELECT 1 FROM pragma_index_list(t.name) il \
             JOIN pragma_index_info(il.name) ii ON ii.seqno = 0 WHERE ii.name = fk.\"from\") \
         ORDER BY t.name, fk.\"from\"",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap();
    assert_eq!(unindexed, [] as [(String, String); 0]);
    // The partial ones serve the lookups a parent's delete makes.
    for sql in [
        "DELETE FROM review_comments WHERE parent_id = ?",
        "DELETE FROM document_comments WHERE parent_id = ?",
        "UPDATE todos SET ticket_id = NULL WHERE ticket_id = ?",
    ] {
        let plan = plan(&store, sql).await;
        assert!(scans(&plan).is_empty(), "{sql}\n{plan:#?}");
    }
}

/// The backup budget read in every backed-up document edit's write transaction (PDT-999) walks only the changes that
/// keep a backup, in order, never the whole change history.
#[tokio::test]
async fn the_backup_budget_reads_only_kept_backups() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let plan = plan(&store, crate::documents::KEPT_BACKUPS_SQL).await;
    assert_eq!(scans(&plan), ["SCAN document_changes USING INDEX document_changes_backups"], "{plan:#?}");
    assert!(!plan.iter().any(|d| d.starts_with("USE TEMP B-TREE")), "{plan:#?}");
}
