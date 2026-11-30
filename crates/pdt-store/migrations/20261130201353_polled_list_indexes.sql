-- The polled session and run lists read only the newest ended ones (PDT-753): these walk them newest first instead of
-- sorting every row of the project.
CREATE INDEX sessions_recent ON sessions (project_id, COALESCE(ended_at, created_at), id);
CREATE INDEX runs_recent ON runs (project_id, updated_at, id);
-- The todo list reads open todos and only the newest done ones.
CREATE INDEX todos_done ON todos (done, done_at, id);
-- Deleting a worktree clears or deletes its sessions and runs; deleting a session releases its inbox items.
CREATE INDEX sessions_by_worktree ON sessions (worktree_id) WHERE worktree_id IS NOT NULL;
CREATE INDEX runs_by_worktree ON runs (worktree_id) WHERE worktree_id IS NOT NULL;
CREATE INDEX inbox_items_by_session ON inbox_items (session_id) WHERE session_id IS NOT NULL;
