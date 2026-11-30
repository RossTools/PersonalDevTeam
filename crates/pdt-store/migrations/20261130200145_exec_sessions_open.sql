-- On a remote instance: the owners' sessions it runs now are read by every remote-projects poll, and ended ones are
-- pruned by their end time, so neither reads the rows of every session it ever ran.
CREATE INDEX exec_sessions_open ON exec_sessions (link_id, created_at) WHERE ended_at IS NULL;
CREATE INDEX exec_sessions_ended ON exec_sessions (ended_at) WHERE ended_at IS NOT NULL;
-- Ended sessions keep no pdt-mcp token.
UPDATE exec_sessions SET token = '' WHERE ended_at IS NOT NULL;
