-- A child index for each foreign key that had none, so deleting a parent searches its children instead of scanning.
-- Partial where the column is nullable and mostly NULL.
CREATE INDEX review_comments_by_parent ON review_comments (parent_id) WHERE parent_id IS NOT NULL;
CREATE INDEX document_comments_by_parent ON document_comments (parent_id) WHERE parent_id IS NOT NULL;
CREATE INDEX pm_notes_by_project ON pm_notes (project_id);
CREATE INDEX todos_by_ticket ON todos (ticket_id) WHERE ticket_id IS NOT NULL;
CREATE INDEX agent_steps_by_persona ON agent_steps (persona_id);
