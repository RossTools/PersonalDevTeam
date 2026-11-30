-- PDT-783: when the user last restored a document as it was before a change. A Restore is itself recorded as a
-- change, by the user: its `agent` is JSON null.
ALTER TABLE document_changes ADD COLUMN restored_at INTEGER;
