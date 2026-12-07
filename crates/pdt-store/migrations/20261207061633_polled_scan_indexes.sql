-- More queries pdtd polls every few seconds read only their rows: an agent step's newest message to its session, a
-- session's events of one kind (its approval requests), the live needs-you notifications, the open tickets (overlap
-- detection) and the ended watches (pruning).
CREATE INDEX session_messages_by_session ON session_messages (session_id, dedupe, created_at, id)
    WHERE session_id IS NOT NULL;
CREATE INDEX session_events_by_kind ON session_events (session_id, kind, pos);
CREATE INDEX notifications_needs_you_live ON notifications (needs_you, created_at, seq) WHERE needs_you = 1 AND cleared_at IS NULL;
CREATE INDEX tickets_open ON tickets (project_id, number) WHERE stage NOT IN ('done', 'wont_do');
CREATE INDEX watches_ended ON watches (ended_at) WHERE ended_at IS NOT NULL;
