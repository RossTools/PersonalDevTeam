-- The changes that still keep a backup, oldest first: the backup budget reads them in every backed-up edit.
CREATE INDEX document_changes_backups ON document_changes (at) WHERE backup IS NOT NULL;
