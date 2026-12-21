-- PDT-960: a local CI run the user stopped fails, but is no failure for the agent to fix.
ALTER TABLE local_ci_runs ADD COLUMN stopped_by_user INTEGER NOT NULL DEFAULT 0;
