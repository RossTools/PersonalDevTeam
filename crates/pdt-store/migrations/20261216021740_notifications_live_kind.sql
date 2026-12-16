-- The Notifier's 2 s pass reads the live rows of the kinds it can clear, never those that stay live until pruned.
CREATE INDEX notifications_live_kind ON notifications (kind) WHERE cleared_at IS NULL;
