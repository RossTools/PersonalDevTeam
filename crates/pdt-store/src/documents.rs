//! Documents (PDT-314): PDT's records of the documents providers keep, their links to projects and tickets, and each
//! project's documents settings.

use crate::error::unreadable;
use crate::{Store, StoreError};
use pdt_core::document::{
    BesideTab, Chart, CommentAnchor, CommentReply, Document, DocumentBackup, DocumentChange, DocumentComment,
    DocumentFilter, DocumentKind, DocumentProject, DocumentTicket, DocumentsBeside, ProjectDocumentSettings,
};
use pdt_core::ticket::Actor;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

/// How many of a document's newest unasked changes keep what it was before them (PDT-709). The first change of each
/// session keeps its copy too (PDT-783), so a busy run can't push out what the document was before it.
pub const KEPT_BACKUPS: i64 = 10;

/// The most bytes of kept copies PDT holds across all documents (PDT-783): past it, the oldest copies go first.
pub const BACKUP_BUDGET: i64 = 256 * 1024 * 1024;

/// How many documents' links one query reads (well under SQLite's limit on bound values).
const LINKS_CHUNK: usize = 500;

const SELECT: &str = "SELECT d.id, d.title, d.kind, d.provider, d.provider_ref, d.url, d.actor, d.agent, d.created_at, \
                      d.updated_at FROM documents d";

const CHANGE_SELECT: &str = "SELECT id, document_id, at, tool, summary, version, diff, agent, \
                             backup IS NOT NULL AS restorable, restored_at FROM document_changes";

fn to_change(r: &SqliteRow) -> Result<DocumentChange, StoreError> {
    let agent: String = r.try_get("agent")?;
    Ok(DocumentChange {
        id: r.try_get("id")?,
        document_id: r.try_get("document_id")?,
        at: r.try_get("at")?,
        tool: r.try_get("tool")?,
        summary: r.try_get("summary")?,
        version: r.try_get("version")?,
        diff: r.try_get("diff")?,
        agent: serde_json::from_str(&agent)
            .map_err(|e| unreadable(&format!("a document change's agent {agent:?}"), e))?,
        restorable: r.try_get("restorable")?,
        restored_at: r.try_get("restored_at")?,
    })
}

fn to_document(r: &SqliteRow) -> Result<Document, StoreError> {
    let kind: String = r.try_get("kind")?;
    let actor: String = r.try_get("actor")?;
    Ok(Document {
        id: r.try_get("id")?,
        title: r.try_get("title")?,
        kind: DocumentKind::parse(&kind).unwrap_or(DocumentKind::Doc),
        provider: r.try_get("provider")?,
        provider_ref: r.try_get("provider_ref")?,
        url: r.try_get("url")?,
        actor: Actor::parse(&actor).unwrap_or(Actor::Agent),
        agent: r.try_get::<Option<String>, _>("agent")?.and_then(|j| serde_json::from_str(&j).ok()),
        created_at: r.try_get("created_at")?,
        updated_at: r.try_get("updated_at")?,
        projects: Vec::new(),
        tickets: Vec::new(),
    })
}

/// What adding a document did.
#[derive(Debug, PartialEq)]
pub enum AddDocument {
    Added,
    /// PDT has a record of that provider's file already: this one.
    Exists(String),
}

/// A link to add or remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentLink {
    Project(String),
    Ticket(String),
}

impl Store {
    /// Records a document (its links are added with [`Store::link_document`]); a provider's file is recorded once.
    pub async fn add_document(&self, d: &Document) -> Result<AddDocument, StoreError> {
        let mut tx = self.write_tx().await?;
        let had: Option<(String,)> = sqlx::query_as("SELECT id FROM documents WHERE provider = ? AND provider_ref = ?")
            .bind(&d.provider)
            .bind(&d.provider_ref)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some((id,)) = had {
            return Ok(AddDocument::Exists(id));
        }
        sqlx::query(
            "INSERT INTO documents (id, title, kind, provider, provider_ref, url, actor, agent, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&d.id)
        .bind(&d.title)
        .bind(d.kind.as_str())
        .bind(&d.provider)
        .bind(&d.provider_ref)
        .bind(&d.url)
        .bind(d.actor.as_str())
        .bind(d.agent.as_ref().map(|g| serde_json::to_string(g).expect("an agent serializes")))
        .bind(d.created_at)
        .bind(d.updated_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(AddDocument::Added)
    }

    /// One document with its links.
    pub async fn get_document(&self, id: &str) -> Result<Option<Document>, StoreError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!("{SELECT} WHERE d.id = ?")))
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else { return Ok(None) };
        let mut d = to_document(&row)?;
        self.fill_links(std::slice::from_mut(&mut d)).await?;
        Ok(Some(d))
    }

    /// The documents a filter lets through, with their links, the most recently changed first.
    pub async fn list_documents(&self, f: &DocumentFilter) -> Result<Vec<Document>, StoreError> {
        let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new(SELECT);
        qb.push(" WHERE 1 = 1");
        if let Some(p) = &f.project {
            qb.push(" AND d.id IN (SELECT document_id FROM document_projects WHERE project_id = ")
                .push_bind(p)
                .push(")");
        }
        if let Some(t) = &f.ticket {
            qb.push(" AND d.id IN (SELECT document_id FROM document_tickets WHERE ticket_id = ").push_bind(t).push(")");
        }
        if let Some(k) = f.kind {
            qb.push(" AND d.kind = ").push_bind(k.as_str());
        }
        if let Some(p) = &f.provider {
            qb.push(" AND d.provider = ").push_bind(p);
        }
        for word in f.q.as_deref().unwrap_or_default().split_whitespace() {
            let escaped = word.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            qb.push(" AND d.title LIKE ").push_bind(format!("%{escaped}%")).push(" ESCAPE '\\'");
        }
        qb.push(" ORDER BY d.updated_at DESC, d.id DESC");
        if let Some(n) = f.limit {
            qb.push(" LIMIT ").push_bind(i64::from(n));
        }
        let rows = qb.build().fetch_all(&self.pool).await?;
        let mut out = rows.iter().map(to_document).collect::<Result<Vec<_>, _>>()?;
        self.fill_links(&mut out).await?;
        Ok(out)
    }

    /// Fills the documents' projects and tickets: two queries per chunk of documents, however many there are (PDT-753).
    async fn fill_links(&self, docs: &mut [Document]) -> Result<(), StoreError> {
        for chunk in docs.chunks_mut(LINKS_CHUNK) {
            let at: std::collections::HashMap<String, usize> =
                chunk.iter().enumerate().map(|(i, d)| (d.id.clone(), i)).collect();
            let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "SELECT dp.document_id, p.id, p.key, p.name FROM document_projects dp \
                 JOIN projects p ON p.id = dp.project_id WHERE dp.document_id IN (",
            );
            let mut ids = qb.separated(", ");
            for d in chunk.iter() {
                ids.push_bind(&d.id);
            }
            qb.push(") ORDER BY p.name");
            for r in qb.build().fetch_all(&self.pool).await? {
                let p = DocumentProject { id: r.try_get("id")?, key: r.try_get("key")?, name: r.try_get("name")? };
                chunk[at[&r.try_get::<String, _>("document_id")?]].projects.push(p);
            }
            let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "SELECT dt.document_id, t.id, p.key || '-' || t.number AS key, t.title, t.project_id \
                 FROM document_tickets dt JOIN tickets t ON t.id = dt.ticket_id JOIN projects p ON p.id = t.project_id \
                 WHERE dt.document_id IN (",
            );
            let mut ids = qb.separated(", ");
            for d in chunk.iter() {
                ids.push_bind(&d.id);
            }
            qb.push(") ORDER BY p.key, t.number");
            for r in qb.build().fetch_all(&self.pool).await? {
                let t = DocumentTicket {
                    id: r.try_get("id")?,
                    key: r.try_get("key")?,
                    title: r.try_get("title")?,
                    project_id: r.try_get("project_id")?,
                };
                chunk[at[&r.try_get::<String, _>("document_id")?]].tickets.push(t);
            }
        }
        Ok(())
    }

    /// Links a document to a project or ticket; false when the document, project or ticket is gone. Linking twice is
    /// fine.
    pub async fn link_document(&self, id: &str, link: &DocumentLink, now: i64) -> Result<bool, StoreError> {
        let (table, column, target_table) = match link {
            DocumentLink::Project(_) => ("document_projects", "project_id", "projects"),
            DocumentLink::Ticket(_) => ("document_tickets", "ticket_id", "tickets"),
        };
        let (DocumentLink::Project(target) | DocumentLink::Ticket(target)) = link;
        let mut tx = self.write_tx().await?;
        let found: Option<(i64,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT 1 FROM documents d, {target_table} x WHERE d.id = ? AND x.id = ?"
        )))
        .bind(id)
        .bind(target)
        .fetch_optional(&mut *tx)
        .await?;
        if found.is_none() {
            return Ok(false);
        }
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {table} (document_id, {column}) VALUES (?, ?) ON CONFLICT DO NOTHING"
        )))
        .bind(id)
        .bind(target)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE documents SET updated_at = ? WHERE id = ?").bind(now).bind(id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Removes a link; false when there was none.
    pub async fn unlink_document(&self, id: &str, link: &DocumentLink) -> Result<bool, StoreError> {
        let (sql, target) = match link {
            DocumentLink::Project(p) => ("DELETE FROM document_projects WHERE document_id = ? AND project_id = ?", p),
            DocumentLink::Ticket(t) => ("DELETE FROM document_tickets WHERE document_id = ? AND ticket_id = ?", t),
        };
        let r = sqlx::query(sql).bind(id).bind(target).execute(&self.pool).await?;
        Ok(r.rows_affected() > 0)
    }

    /// Renames a document's record; false when it is gone.
    pub async fn rename_document(&self, id: &str, title: &str, now: i64) -> Result<bool, StoreError> {
        let r = sqlx::query("UPDATE documents SET title = ?, updated_at = ? WHERE id = ?")
            .bind(title)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Marks a document changed (its content changed at the provider).
    pub async fn touch_document(&self, id: &str, now: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE documents SET updated_at = ? WHERE id = ?").bind(now).bind(id).execute(&self.pool).await?;
        Ok(())
    }

    /// Forgets a document and its links (the provider's file is the caller's); false when it is gone.
    pub async fn delete_document(&self, id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM documents WHERE id = ?").bind(id).execute(&self.pool).await?;
        Ok(r.rows_affected() > 0)
    }

    /// A project's documents settings (none set: the host's).
    pub async fn project_document_settings(&self, project_id: &str) -> Result<ProjectDocumentSettings, StoreError> {
        let row: Option<(Option<String>, Option<String>)> =
            sqlx::query_as("SELECT provider, folder FROM project_document_settings WHERE project_id = ?")
                .bind(project_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(provider, folder)| ProjectDocumentSettings { provider, folder }).unwrap_or_default())
    }

    pub async fn put_project_document_settings(
        &self,
        project_id: &str,
        s: &ProjectDocumentSettings,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO project_document_settings (project_id, provider, folder) VALUES (?, ?, ?) \
             ON CONFLICT(project_id) DO UPDATE SET provider = excluded.provider, folder = excluded.folder",
        )
        .bind(project_id)
        .bind(&s.provider)
        .bind(&s.folder)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// A comment or reply to keep ([`Store::add_document_comment`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDocumentComment {
    pub id: String,
    pub document_id: String,
    /// The comment it replies to.
    pub parent_id: Option<String>,
    pub anchor: Option<CommentAnchor>,
    pub author: String,
    pub actor: Actor,
    pub body: String,
    pub created_at: i64,
}

impl Store {
    /// PDT's record of a provider's file, by the provider's reference.
    pub async fn document_by_ref(&self, provider: &str, reference: &str) -> Result<Option<Document>, StoreError> {
        let id: Option<(String,)> = sqlx::query_as("SELECT id FROM documents WHERE provider = ? AND provider_ref = ?")
            .bind(provider)
            .bind(reference)
            .fetch_optional(&self.pool)
            .await?;
        match id {
            Some((id,)) => self.get_document(&id).await,
            None => Ok(None),
        }
    }

    /// The documents of a provider's files, by reference (those PDT has), with their links: a few queries per chunk of
    /// references, however many (the import search's list, PDT-946).
    pub async fn documents_by_refs(
        &self,
        provider: &str,
        references: &[String],
    ) -> Result<std::collections::HashMap<String, Document>, StoreError> {
        let mut docs = Vec::new();
        for chunk in references.chunks(LINKS_CHUNK) {
            let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new(SELECT);
            qb.push(" WHERE d.provider = ").push_bind(provider).push(" AND d.provider_ref IN (");
            let mut refs = qb.separated(", ");
            for r in chunk {
                refs.push_bind(r);
            }
            qb.push(")");
            for row in qb.build().fetch_all(&self.pool).await? {
                docs.push(to_document(&row)?);
            }
        }
        self.fill_links(&mut docs).await?;
        Ok(docs.into_iter().map(|d| (d.provider_ref.clone(), d)).collect())
    }

    /// Keeps a comment, or a reply to one (false when the document, or the comment replied to, is gone).
    pub async fn add_document_comment(&self, c: &NewDocumentComment) -> Result<bool, StoreError> {
        if let Some(parent) = &c.parent_id {
            let top: Option<(Option<String>,)> =
                sqlx::query_as("SELECT parent_id FROM document_comments WHERE id = ? AND document_id = ?")
                    .bind(parent)
                    .bind(&c.document_id)
                    .fetch_optional(&self.pool)
                    .await?;
            // Replies hang off the top comment only.
            if !matches!(top, Some((None,))) {
                return Ok(false);
            }
        }
        let r = sqlx::query(
            "INSERT INTO document_comments (id, document_id, parent_id, anchor, author, actor, body, created_at)              SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM documents WHERE id = ?)",
        )
        .bind(&c.id)
        .bind(&c.document_id)
        .bind(&c.parent_id)
        .bind(c.anchor.as_ref().map(|a| serde_json::to_string(a).expect("an anchor serializes")))
        .bind(&c.author)
        .bind(c.actor.as_str())
        .bind(&c.body)
        .bind(c.created_at)
        .bind(&c.document_id)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() > 0)
    }

    /// A document's comments, oldest first, each with its replies.
    pub async fn document_comments(&self, document_id: &str) -> Result<Vec<DocumentComment>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, parent_id, anchor, author, actor, body, resolved, created_at FROM document_comments              WHERE document_id = ? ORDER BY created_at, id",
        )
        .bind(document_id)
        .fetch_all(&self.pool)
        .await?;
        let mut out: Vec<DocumentComment> = Vec::new();
        let mut replies: Vec<(String, CommentReply)> = Vec::new();
        for r in &rows {
            let id: String = r.try_get("id")?;
            let author: String = r.try_get("author")?;
            let body: String = r.try_get("body")?;
            let created_at: i64 = r.try_get("created_at")?;
            let actor = Actor::parse(&r.try_get::<String, _>("actor")?);
            match r.try_get::<Option<String>, _>("parent_id")? {
                Some(parent) => {
                    replies.push((parent, CommentReply { id, author, body, created_at: Some(created_at), actor }))
                }
                None => {
                    let anchor: Option<CommentAnchor> =
                        r.try_get::<Option<String>, _>("anchor")?.and_then(|j| serde_json::from_str(&j).ok());
                    out.push(DocumentComment {
                        id,
                        author,
                        body,
                        quote: anchor.as_ref().map(CommentAnchor::label),
                        anchor,
                        resolved: r.try_get::<i64, _>("resolved")? != 0,
                        created_at: Some(created_at),
                        replies: vec![],
                        actor,
                    });
                }
            }
        }
        for (parent, reply) in replies {
            if let Some(c) = out.iter_mut().find(|c| c.id == parent) {
                c.replies.push(reply);
            }
        }
        Ok(out)
    }

    /// Resolves a comment, or opens it again; false when it is gone.
    pub async fn resolve_document_comment(
        &self,
        document_id: &str,
        id: &str,
        resolved: bool,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "UPDATE document_comments SET resolved = ? WHERE id = ? AND document_id = ? AND parent_id IS NULL",
        )
        .bind(resolved as i64)
        .bind(id)
        .bind(document_id)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() > 0)
    }

    /// A spreadsheet's charts, in order, each with the sheet it is on.
    pub async fn document_charts(&self, document_id: &str) -> Result<Vec<(String, Chart)>, StoreError> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT sheet, chart_id, spec FROM document_charts WHERE document_id = ? ORDER BY position, chart_id",
        )
        .bind(document_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(sheet, id, j)| serde_json::from_str(&j).ok().map(|spec| (sheet, Chart { id, spec })))
            .collect())
    }

    /// Adds a chart on `sheet` (last), or replaces the one with its id in place (on whatever sheet it is).
    pub async fn put_document_chart(&self, document_id: &str, sheet: &str, chart: &Chart) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO document_charts (document_id, chart_id, sheet, spec, position) \
             VALUES (?, ?, ?, ?, (SELECT COALESCE(MAX(position), 0) + 1 FROM document_charts WHERE document_id = ?)) \
             ON CONFLICT(document_id, chart_id) DO UPDATE SET spec = excluded.spec",
        )
        .bind(document_id)
        .bind(&chart.id)
        .bind(sheet)
        .bind(serde_json::to_string(&chart.spec).expect("a chart serializes"))
        .bind(document_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Moves a document's charts from one sheet name to another (a sheet renamed).
    pub async fn rename_chart_sheet(&self, document_id: &str, from: &str, to: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE document_charts SET sheet = ? WHERE document_id = ? AND sheet = ?")
            .bind(to)
            .bind(document_id)
            .bind(from)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Puts back a sheet's charts as a backup had them (PDT-709), in place of the ones it has.
    pub async fn set_document_charts(&self, document_id: &str, charts: &[(String, Chart)]) -> Result<(), StoreError> {
        let mut tx = self.write_tx().await?;
        sqlx::query("DELETE FROM document_charts WHERE document_id = ?").bind(document_id).execute(&mut *tx).await?;
        for (position, (sheet, chart)) in charts.iter().enumerate() {
            sqlx::query(
                "INSERT INTO document_charts (document_id, chart_id, sheet, spec, position) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(document_id)
            .bind(&chart.id)
            .bind(sheet)
            .bind(serde_json::to_string(&chart.spec).expect("a chart serializes"))
            .bind(position as i64 + 1)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Removes a chart; false when there was none.
    pub async fn delete_document_chart(&self, document_id: &str, chart_id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM document_charts WHERE document_id = ? AND chart_id = ?")
            .bind(document_id)
            .bind(chart_id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }
}

impl Store {
    /// The documents open beside a conversation, in tab order (PDT-317).
    pub async fn documents_beside(&self, session_id: &str) -> Result<DocumentsBeside, StoreError> {
        let rows = sqlx::query(
            "SELECT document_id, actor, opened_at, focused_at FROM documents_beside WHERE session_id = ? \
             ORDER BY position, opened_at",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await?;
        let mut tabs = Vec::with_capacity(rows.len());
        for r in rows {
            let id: String = r.try_get("document_id")?;
            let Some(document) = self.get_document(&id).await? else { continue };
            let actor: String = r.try_get("actor")?;
            tabs.push(BesideTab {
                document,
                by: Actor::parse(&actor).unwrap_or(Actor::Agent),
                opened_at: r.try_get("opened_at")?,
                focused_at: r.try_get("focused_at")?,
            });
        }
        Ok(DocumentsBeside::new(tabs))
    }

    /// Opens a document beside a conversation (a new last tab) or, when it is open there already, shows its tab.
    /// False when the session or the document is gone.
    pub async fn open_beside(
        &self,
        session_id: &str,
        document_id: &str,
        by: Actor,
        now: i64,
    ) -> Result<bool, StoreError> {
        let mut tx = self.write_tx().await?;
        let there: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM documents_beside WHERE session_id = ? AND document_id = ?")
                .bind(session_id)
                .bind(document_id)
                .fetch_optional(&mut *tx)
                .await?;
        let done = if there.is_some() {
            sqlx::query("UPDATE documents_beside SET focused_at = ? WHERE session_id = ? AND document_id = ?")
                .bind(now)
                .bind(session_id)
                .bind(document_id)
                .execute(&mut *tx)
                .await?;
            true
        } else {
            let r = sqlx::query(
                "INSERT INTO documents_beside (session_id, document_id, position, actor, opened_at, focused_at) \
                 SELECT s.id, d.id, COALESCE((SELECT MAX(position) + 1 FROM documents_beside WHERE session_id = s.id), 0), \
                        ?, ?, ? \
                 FROM sessions s, documents d WHERE s.id = ? AND d.id = ?",
            )
            .bind(by.as_str())
            .bind(now)
            .bind(now)
            .bind(session_id)
            .bind(document_id)
            .execute(&mut *tx)
            .await?;
            r.rows_affected() == 1
        };
        tx.commit().await?;
        Ok(done)
    }

    /// Closes a document's tab beside a conversation.
    pub async fn close_beside(&self, session_id: &str, document_id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM documents_beside WHERE session_id = ? AND document_id = ?")
            .bind(session_id)
            .bind(document_id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Records a change an agent made to a document without asking (PDT-618), or the user's restore (PDT-783), with
    /// what the document was before it when PDT kept that (PDT-709); false when the document is gone. A document's
    /// newest [`KEPT_BACKUPS`] changes keep theirs, and so does each session's first; past [`BACKUP_BUDGET`] across
    /// all documents the oldest go, never the one just recorded.
    pub async fn add_document_change(
        &self,
        c: &DocumentChange,
        backup: Option<&DocumentBackup>,
    ) -> Result<bool, StoreError> {
        self.add_change(c, backup, Some(BACKUP_BUDGET)).await
    }

    /// Records a change as [`Store::add_document_change`] does, but lets go of no older copies: a restore records the
    /// copy of the document as it is now before it writes, and lets older ones go only once the write succeeded
    /// ([`Store::prune_document_backups`], PDT-918), so a failed restore loses nothing.
    pub async fn add_document_change_unpruned(
        &self,
        c: &DocumentChange,
        backup: Option<&DocumentBackup>,
    ) -> Result<bool, StoreError> {
        self.add_change(c, backup, None).await
    }

    /// Lets go of the copies past what [`Store::add_document_change`] keeps, never change `keep`'s.
    pub async fn prune_document_backups(&self, document_id: &str, keep: &str) -> Result<(), StoreError> {
        let mut tx = self.write_tx().await?;
        prune_backups(&mut tx, document_id, keep, BACKUP_BUDGET).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn add_change(
        &self,
        c: &DocumentChange,
        backup: Option<&DocumentBackup>,
        budget: Option<i64>,
    ) -> Result<bool, StoreError> {
        let summary = self.redactor.string(&c.summary);
        let diff = c.diff.as_deref().map(|d| self.redactor.string(d));
        let charts = backup.map(|b| serde_json::to_string(&b.charts).expect("charts serialize"));
        let mut tx = self.write_tx().await?;
        let r = sqlx::query(
            "INSERT INTO document_changes \
             (id, document_id, at, tool, summary, version, diff, agent, ticket_id, backup, backup_charts) \
             SELECT ?, id, ?, ?, ?, ?, ?, ?, ?, ?, ? FROM documents WHERE id = ?",
        )
        .bind(&c.id)
        .bind(c.at)
        .bind(&c.tool)
        .bind(&summary)
        .bind(&c.version)
        .bind(&diff)
        .bind(serde_json::to_string(&c.agent).expect("an agent serializes"))
        .bind(c.agent.as_ref().and_then(|a| a.from_ticket_id.as_ref()))
        .bind(backup.map(|b| b.bytes.as_slice()))
        .bind(&charts)
        .bind(&c.document_id)
        .execute(&mut *tx)
        .await?;
        if backup.is_some()
            && let Some(budget) = budget
        {
            prune_backups(&mut tx, &c.document_id, &c.id, budget).await?;
        }
        tx.commit().await?;
        Ok(r.rows_affected() > 0)
    }

    /// What a document was before one of its changes, when PDT still keeps it.
    pub async fn document_change_backup(
        &self,
        document_id: &str,
        change_id: &str,
    ) -> Result<Option<DocumentBackup>, StoreError> {
        let row: Option<(Vec<u8>, Option<String>)> = sqlx::query_as(
            "SELECT backup, backup_charts FROM document_changes \
             WHERE document_id = ? AND id = ? AND backup IS NOT NULL",
        )
        .bind(document_id)
        .bind(change_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((bytes, charts)) = row else { return Ok(None) };
        let charts = match charts {
            Some(j) => serde_json::from_str(&j).map_err(|e| unreadable("a document change's backed-up charts", e))?,
            None => vec![],
        };
        Ok(Some(DocumentBackup { bytes, charts }))
    }

    /// One of a document's changes.
    pub async fn document_change(
        &self,
        document_id: &str,
        change_id: &str,
    ) -> Result<Option<DocumentChange>, StoreError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!("{CHANGE_SELECT} WHERE document_id = ? AND id = ?")))
            .bind(document_id)
            .bind(change_id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(to_change).transpose()
    }

    /// Marks a change as the one the document was last put back to before (PDT-783).
    pub async fn mark_document_change_restored(
        &self,
        document_id: &str,
        change_id: &str,
        at: i64,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query("UPDATE document_changes SET restored_at = ? WHERE document_id = ? AND id = ?")
            .bind(at)
            .bind(document_id)
            .bind(change_id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Sets the version a change wrote, once it is known (a restore is recorded before it writes, PDT-854).
    pub async fn set_document_change_version(
        &self,
        document_id: &str,
        change_id: &str,
        version: &str,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query("UPDATE document_changes SET version = ? WHERE document_id = ? AND id = ?")
            .bind(version)
            .bind(document_id)
            .bind(change_id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Drops a change that didn't happen after all (a restore whose write failed, PDT-854).
    pub async fn delete_document_change(&self, document_id: &str, change_id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM document_changes WHERE document_id = ? AND id = ?")
            .bind(document_id)
            .bind(change_id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Up to `limit` of a document's unasked changes and restores, newest first: those before the change `before`
    /// when given (none when that is not one of the document's).
    pub async fn document_changes(
        &self,
        document_id: &str,
        before: Option<&str>,
        limit: u32,
    ) -> Result<Vec<DocumentChange>, StoreError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{CHANGE_SELECT} WHERE document_id = ? \
               AND (? IS NULL OR (at, rowid) < (SELECT at, rowid FROM document_changes WHERE id = ? AND document_id = ?)) \
             ORDER BY at DESC, rowid DESC LIMIT ?"
        )))
        .bind(document_id)
        .bind(before)
        .bind(before)
        .bind(document_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(to_change).collect()
    }

    /// Puts a conversation's tabs in this order; tabs it leaves out keep their places after these.
    pub async fn order_beside(&self, session_id: &str, document_ids: &[String]) -> Result<(), StoreError> {
        let mut tx = self.write_tx().await?;
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT document_id FROM documents_beside WHERE session_id = ? ORDER BY position, opened_at",
        )
        .bind(session_id)
        .fetch_all(&mut *tx)
        .await?;
        let mut order: Vec<String> = document_ids.iter().filter(|d| rows.iter().any(|(r,)| r == *d)).cloned().collect();
        order.dedup();
        for (r,) in rows {
            if !order.contains(&r) {
                order.push(r);
            }
        }
        for (i, d) in order.iter().enumerate() {
            sqlx::query("UPDATE documents_beside SET position = ? WHERE session_id = ? AND document_id = ?")
                .bind(i as i64)
                .bind(session_id)
                .bind(d)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Lets go of a document's copies past its newest [`KEPT_BACKUPS`] (each session's first stays: it is the one from
/// before its run; the user's restores each count as their own), then the oldest across all documents past `budget`,
/// never change `keep`'s.
async fn prune_backups(
    tx: &mut sqlx::Transaction<'static, sqlx::Sqlite>,
    document_id: &str,
    keep: &str,
    budget: i64,
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE document_changes SET backup = NULL, backup_charts = NULL \
         WHERE document_id = ? AND backup IS NOT NULL \
           AND id NOT IN ( \
             SELECT id FROM document_changes WHERE document_id = ? AND backup IS NOT NULL \
             ORDER BY at DESC, rowid DESC LIMIT ?) \
           AND id NOT IN ( \
             SELECT id FROM ( \
               SELECT id, ROW_NUMBER() OVER ( \
                 PARTITION BY COALESCE(json_extract(agent, '$.sessionId'), id) ORDER BY at, rowid) AS n \
               FROM document_changes WHERE document_id = ? AND backup IS NOT NULL) \
             WHERE n = 1)",
    )
    .bind(document_id)
    .bind(document_id)
    .bind(KEPT_BACKUPS)
    .bind(document_id)
    .execute(&mut **tx)
    .await?;
    let kept: Vec<(String, i64)> = sqlx::query_as(KEPT_BACKUPS_SQL).fetch_all(&mut **tx).await?;
    let mut over = kept.iter().map(|(_, n)| n).sum::<i64>() - budget;
    for (id, n) in kept.iter().filter(|(id, _)| id != keep) {
        if over <= 0 {
            break;
        }
        sqlx::query("UPDATE document_changes SET backup = NULL, backup_charts = NULL WHERE id = ?")
            .bind(id)
            .execute(&mut **tx)
            .await?;
        over -= n;
    }
    Ok(())
}

/// Every change that still keeps a backup, oldest first, with its size: read in each backed-up edit's transaction,
/// so it walks the partial index `document_changes_backups` rather than the whole history.
pub(crate) const KEPT_BACKUPS_SQL: &str =
    "SELECT id, length(backup) FROM document_changes WHERE backup IS NOT NULL ORDER BY at, rowid";

#[cfg(test)]
mod tests {
    use super::*;
    use pdt_core::document::{ChartKind, ChartSpec};
    use pdt_core::ticket::NewTicket;

    async fn store_with_ticket(dir: &std::path::Path) -> Store {
        let store = crate::worktrees::tests::store_with_project(dir).await;
        let t = NewTicket { title: "T".into(), ..Default::default() }.validate().unwrap();
        store.create_ticket("t1", "p", &t, 1).await.unwrap();
        store
    }

    fn doc(id: &str, title: &str, kind: DocumentKind, provider: &str, at: i64) -> Document {
        Document {
            id: id.into(),
            title: title.into(),
            kind,
            provider: provider.into(),
            provider_ref: format!("ref-{id}"),
            url: None,
            actor: Actor::User,
            agent: None,
            created_at: at,
            updated_at: at,
            projects: vec![],
            tickets: vec![],
        }
    }

    #[tokio::test]
    async fn documents_are_kept_linked_filtered_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        assert_eq!(
            store.add_document(&doc("d1", "Design 50%", DocumentKind::Doc, "local", 1)).await.unwrap(),
            AddDocument::Added
        );
        store.add_document(&doc("d2", "Budget", DocumentKind::Sheet, "google", 2)).await.unwrap();
        let mut again = doc("d3", "Same file", DocumentKind::Doc, "local", 3);
        again.provider_ref = "ref-d1".into();
        assert_eq!(store.add_document(&again).await.unwrap(), AddDocument::Exists("d1".into()));

        assert!(store.link_document("d1", &DocumentLink::Project("p".into()), 5).await.unwrap());
        assert!(store.link_document("d1", &DocumentLink::Project("p".into()), 5).await.unwrap());
        assert!(store.link_document("d1", &DocumentLink::Ticket("t1".into()), 5).await.unwrap());
        assert!(!store.link_document("d1", &DocumentLink::Ticket("nope".into()), 5).await.unwrap());
        assert!(!store.link_document("nope", &DocumentLink::Project("p".into()), 5).await.unwrap());

        let d1 = store.get_document("d1").await.unwrap().unwrap();
        assert_eq!(d1.projects.len(), 1);
        assert_eq!(d1.tickets.len(), 1);
        assert!(d1.tickets[0].key.ends_with("-1"), "{:?}", d1.tickets);
        assert_eq!(d1.updated_at, 5);
        // The import search's batch lookup: only the provider's own files PDT has, with their links.
        let refs = ["ref-d1", "ref-d2", "ref-none"].map(String::from);
        let found = store.documents_by_refs("local", &refs).await.unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["ref-d1"]);
        assert_eq!((found["ref-d1"].id.as_str(), found["ref-d1"].tickets.len()), ("d1", 1));

        let all = store.list_documents(&DocumentFilter::default()).await.unwrap();
        assert_eq!(all.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["d1", "d2"]);
        assert_eq!((all[0].projects.len(), all[0].tickets.len()), (1, 1), "each listed document gets its own links");
        assert_eq!((all[1].projects.len(), all[1].tickets.len()), (0, 0));
        let f = |f: DocumentFilter| {
            let store = store.clone();
            async move { store.list_documents(&f).await.unwrap().into_iter().map(|d| d.id).collect::<Vec<_>>() }
        };
        assert_eq!(f(DocumentFilter { ticket: Some("t1".into()), ..Default::default() }).await, ["d1"]);
        assert_eq!(f(DocumentFilter { project: Some("p".into()), ..Default::default() }).await, ["d1"]);
        assert_eq!(f(DocumentFilter { kind: Some(DocumentKind::Sheet), ..Default::default() }).await, ["d2"]);
        assert_eq!(f(DocumentFilter { provider: Some("google".into()), ..Default::default() }).await, ["d2"]);
        assert_eq!(f(DocumentFilter { q: Some("bud".into()), ..Default::default() }).await, ["d2"]);
        assert!(f(DocumentFilter { q: Some("%".into()), ..Default::default() }).await == ["d1"]);
        assert_eq!(f(DocumentFilter { limit: Some(1), ..Default::default() }).await, ["d1"]);

        assert!(store.unlink_document("d1", &DocumentLink::Ticket("t1".into())).await.unwrap());
        assert!(!store.unlink_document("d1", &DocumentLink::Ticket("t1".into())).await.unwrap());
        assert!(store.rename_document("d2", "Budget 2027", 9).await.unwrap());
        assert_eq!(store.get_document("d2").await.unwrap().unwrap().title, "Budget 2027");
        assert!(store.delete_document("d2").await.unwrap());
        assert!(store.get_document("d2").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn links_go_with_their_ticket_or_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.add_document(&doc("d1", "Design", DocumentKind::Doc, "local", 1)).await.unwrap();
        store.link_document("d1", &DocumentLink::Ticket("t1".into()), 2).await.unwrap();
        store.link_document("d1", &DocumentLink::Project("p".into()), 2).await.unwrap();
        store
            .put_project_document_settings(
                "p",
                &ProjectDocumentSettings { provider: Some("google".into()), folder: None },
            )
            .await
            .unwrap();
        assert_eq!(store.project_document_settings("p").await.unwrap().provider.as_deref(), Some("google"));
        store.delete_ticket("t1").await.unwrap();
        assert!(store.get_document("d1").await.unwrap().unwrap().tickets.is_empty());
        store.delete_project("p").await.unwrap();
        let d = store.get_document("d1").await.unwrap().unwrap();
        assert!(d.projects.is_empty(), "the document stays, unlinked");
        assert_eq!(store.project_document_settings("p").await.unwrap(), ProjectDocumentSettings::default());
    }

    #[tokio::test]
    async fn comments_and_charts_are_kept_with_their_document() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.add_document(&doc("d1", "Budget", DocumentKind::Sheet, "local", 1)).await.unwrap();
        assert_eq!(store.document_by_ref("local", "ref-d1").await.unwrap().unwrap().id, "d1");
        assert!(store.document_by_ref("google", "ref-d1").await.unwrap().is_none());

        let c = |id: &str, parent: Option<&str>, at: i64| NewDocumentComment {
            id: id.into(),
            document_id: "d1".into(),
            parent_id: parent.map(str::to_string),
            anchor: parent.is_none().then(|| CommentAnchor::Cell { sheet: "Sheet1".into(), range: "B3".into() }),
            author: "You".into(),
            actor: Actor::User,
            body: format!("body {id}"),
            created_at: at,
        };
        assert!(store.add_document_comment(&c("c1", None, 1)).await.unwrap());
        assert!(store.add_document_comment(&c("r1", Some("c1"), 2)).await.unwrap());
        assert!(!store.add_document_comment(&c("r2", Some("r1"), 3)).await.unwrap(), "no replies to replies");
        assert!(
            !store
                .add_document_comment(&NewDocumentComment { document_id: "gone".into(), ..c("x", None, 4) })
                .await
                .unwrap()
        );
        assert!(store.resolve_document_comment("d1", "c1", true).await.unwrap());
        assert!(!store.resolve_document_comment("d1", "r1", true).await.unwrap());
        let all = store.document_comments("d1").await.unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].resolved);
        assert_eq!(all[0].quote.as_deref(), Some("Sheet1!B3"));
        assert_eq!(all[0].replies.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["r1"]);

        store.put_document_chart("d1", "Sheet1", &chart("a", "One")).await.unwrap();
        store.put_document_chart("d1", "Sheet1", &chart("b", "Two")).await.unwrap();
        store.put_document_chart("d1", "Sheet1", &chart("a", "One again")).await.unwrap();
        store.rename_chart_sheet("d1", "Sheet1", "Data").await.unwrap();
        let charts = store.document_charts("d1").await.unwrap();
        assert_eq!(
            charts.iter().map(|(s, c)| (s.as_str(), c.spec.title.as_deref().unwrap())).collect::<Vec<_>>(),
            [("Data", "One again"), ("Data", "Two")]
        );
        assert!(store.delete_document_chart("d1", "b").await.unwrap());
        assert!(!store.delete_document_chart("d1", "b").await.unwrap());

        store.delete_document("d1").await.unwrap();
        assert!(store.document_comments("d1").await.unwrap().is_empty());
        assert!(store.document_charts("d1").await.unwrap().is_empty());
    }

    fn chart(id: &str, title: &str) -> Chart {
        Chart {
            id: id.into(),
            spec: ChartSpec { kind: ChartKind::Bar, data: "A1:B4".into(), title: Some(title.into()), anchor: None },
        }
    }

    #[tokio::test]
    async fn agents_changes_are_kept_newest_first_and_go_with_their_document() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.add_document(&doc("d1", "Spec", DocumentKind::Doc, "local", 1)).await.unwrap();
        let change = |id: &str, at: i64| DocumentChange {
            id: id.into(),
            document_id: "d1".into(),
            at,
            tool: "doc_edit".into(),
            summary: format!("Edited {id}"),
            version: Some(at.to_string()),
            diff: Some("-a\n+b\n".into()),
            agent: Some(pdt_core::ticket::AgentBy {
                session_id: "s1".into(),
                project_id: Some("p".into()),
                persona: Some("Coder".into()),
                from_ticket: Some("P-1".into()),
                from_ticket_id: Some("t1".into()),
            }),
            restorable: false,
            restored_at: None,
        };
        assert!(store.add_document_change(&change("c1", 5), None).await.unwrap());
        assert!(store.add_document_change(&change("c2", 6), None).await.unwrap());
        assert!(
            !store
                .add_document_change(&DocumentChange { document_id: "gone".into(), ..change("c3", 7) }, None)
                .await
                .unwrap()
        );
        assert!(store.add_document_change(&change("c4", 6), None).await.unwrap());
        let ids = |v: Vec<DocumentChange>| v.into_iter().map(|c| c.id).collect::<Vec<_>>();
        let got = store.document_changes("d1", None, 10).await.unwrap();
        assert_eq!(got[2], change("c1", 5));
        assert_eq!(ids(got), ["c4", "c2", "c1"], "newest first, the later of two at the same time first");
        assert_eq!(ids(store.document_changes("d1", None, 2).await.unwrap()), ["c4", "c2"]);
        assert_eq!(ids(store.document_changes("d1", Some("c4"), 1).await.unwrap()), ["c2"], "a page before c4");
        assert_eq!(ids(store.document_changes("d1", Some("c2"), 5).await.unwrap()), ["c1"]);
        assert!(store.document_changes("d1", Some("c1"), 5).await.unwrap().is_empty());
        assert!(store.document_changes("d1", Some("nope"), 5).await.unwrap().is_empty(), "not one of its changes");
        let restore = DocumentChange { agent: None, tool: "restore".into(), ..change("c5", 9) };
        assert!(store.add_document_change(&restore, None).await.unwrap());
        assert!(store.mark_document_change_restored("d1", "c2", 9).await.unwrap());
        assert!(!store.mark_document_change_restored("other", "c2", 9).await.unwrap());
        assert_eq!(store.document_change("d1", "c5").await.unwrap(), Some(restore), "the user's, with no agent");
        assert_eq!(store.document_change("d1", "c2").await.unwrap().unwrap().restored_at, Some(9));
        assert_eq!(store.document_change("other", "c2").await.unwrap(), None);
        store.delete_document("d1").await.unwrap();
        assert!(store.document_changes("d1", None, 10).await.unwrap().is_empty());
    }

    fn sheet_change(n: i64, session: Option<&str>) -> DocumentChange {
        DocumentChange {
            id: format!("c{n}"),
            document_id: "d1".into(),
            at: n,
            tool: "sheet_edit".into(),
            summary: "Edited".into(),
            version: None,
            diff: None,
            agent: session.map(|s| pdt_core::ticket::AgentBy {
                session_id: s.into(),
                project_id: None,
                persona: None,
                from_ticket: None,
                from_ticket_id: None,
            }),
            restorable: false,
            restored_at: None,
        }
    }

    fn backup(n: i64) -> DocumentBackup {
        DocumentBackup { bytes: vec![n as u8; 3], charts: vec![("Sheet1".into(), chart(&format!("ch{n}"), "Sales"))] }
    }

    async fn kept(store: &Store) -> Vec<String> {
        let got = store.document_changes("d1", None, 100).await.unwrap();
        let mut kept: Vec<String> = got.into_iter().filter(|c| c.restorable).map(|c| c.id).collect();
        kept.reverse();
        kept
    }

    /// PDT-709, PDT-783: the newest changes keep their copies, and so does each session's first, so a busy run
    /// can't push out what the document was before it; each of the user's restores is its own.
    #[tokio::test]
    async fn the_newest_changes_and_each_sessions_first_keep_what_the_document_was() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.add_document(&doc("d1", "Plan", DocumentKind::Sheet, "local", 1)).await.unwrap();
        store.add_document_change(&sheet_change(1, Some("s0")), Some(&backup(1))).await.unwrap();
        store.add_document_change(&sheet_change(2, None), Some(&backup(2))).await.unwrap();
        for n in 3..=KEPT_BACKUPS + 5 {
            store.add_document_change(&sheet_change(n, Some("s1")), Some(&backup(n))).await.unwrap();
        }
        store.add_document_change(&sheet_change(100, Some("s1")), None).await.unwrap();
        let kept = kept(&store).await;
        let newest: Vec<String> = (6..=KEPT_BACKUPS + 5).map(|n| format!("c{n}")).collect();
        assert_eq!(kept[..3], ["c1", "c2", "c3"], "each session's first, and the restore: {kept:?}");
        assert_eq!(kept[3..], newest[..], "then the newest");
        assert_eq!(store.document_change_backup("d1", "c12").await.unwrap(), Some(backup(12)));
        assert_eq!(store.document_change_backup("d1", "c3").await.unwrap(), Some(backup(3)));
        assert_eq!(store.document_change_backup("d1", "c4").await.unwrap(), None);
        assert_eq!(store.document_change_backup("other", "c12").await.unwrap(), None);
    }

    /// PDT-783: past the budget the oldest copies go, whatever they were kept for, but never the one just recorded.
    #[tokio::test]
    async fn kept_copies_stay_within_a_budget_oldest_going_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.add_document(&doc("d1", "Plan", DocumentKind::Sheet, "local", 1)).await.unwrap();
        for (n, s) in [(1, "s1"), (2, "s2"), (3, "s3")] {
            store.add_change(&sheet_change(n, Some(s)), Some(&backup(n)), Some(7)).await.unwrap();
        }
        assert_eq!(kept(&store).await, ["c2", "c3"], "3 bytes each, 7 at most");
        store.add_change(&sheet_change(4, Some("s4")), Some(&backup(4)), Some(2)).await.unwrap();
        assert_eq!(kept(&store).await, ["c4"], "the newest, even over the budget");
    }

    /// PDT-918: a restore's record lets no older copy go until its write succeeded, so a failed one loses nothing.
    #[tokio::test]
    async fn a_change_recorded_unpruned_keeps_older_copies_until_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.add_document(&doc("d1", "Plan", DocumentKind::Sheet, "local", 1)).await.unwrap();
        for n in 1..=KEPT_BACKUPS + 1 {
            store.add_document_change(&sheet_change(n, Some("s1")), Some(&backup(n))).await.unwrap();
        }
        let all: Vec<String> = (1..=KEPT_BACKUPS + 1).map(|n| format!("c{n}")).collect();
        assert_eq!(kept(&store).await, all, "the session's first and the newest");
        let restore = sheet_change(KEPT_BACKUPS + 2, None);
        store.add_document_change_unpruned(&restore, Some(&backup(0))).await.unwrap();
        assert_eq!(kept(&store).await.len(), all.len() + 1, "nothing let go yet");
        store.prune_document_backups("d1", &restore.id).await.unwrap();
        let kept = kept(&store).await;
        assert_eq!(kept.len(), all.len(), "{kept:?}");
        assert!(!kept.contains(&"c2".to_string()) && kept.contains(&restore.id), "{kept:?}");
    }

    #[tokio::test]
    async fn a_sheets_charts_are_put_back_as_a_backup_had_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.add_document(&doc("d1", "Plan", DocumentKind::Sheet, "local", 1)).await.unwrap();
        store.put_document_chart("d1", "Sheet1", &chart("a", "One")).await.unwrap();
        let back = vec![("Q1".to_string(), chart("b", "Two")), ("Sheet1".to_string(), chart("c", "Three"))];
        store.set_document_charts("d1", &back).await.unwrap();
        assert_eq!(store.document_charts("d1").await.unwrap(), back);
    }

    #[tokio::test]
    async fn documents_open_beside_a_conversation_in_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_ticket(dir.path()).await;
        store.insert_session(&crate::sessions::tests::session("s1", 1)).await.unwrap();
        for (id, at) in [("d1", 1), ("d2", 2), ("d3", 3)] {
            store.add_document(&doc(id, id, DocumentKind::Doc, "local", at)).await.unwrap();
        }
        assert!(store.documents_beside("s1").await.unwrap().tabs.is_empty());
        assert!(store.open_beside("s1", "d1", Actor::User, 10).await.unwrap());
        assert!(store.open_beside("s1", "d2", Actor::Agent, 11).await.unwrap());
        assert!(store.open_beside("s1", "d3", Actor::User, 12).await.unwrap());
        assert!(!store.open_beside("s1", "nope", Actor::User, 12).await.unwrap());
        assert!(!store.open_beside("gone", "d1", Actor::User, 12).await.unwrap());
        let ids = |b: &DocumentsBeside| b.tabs.iter().map(|t| t.document.id.clone()).collect::<Vec<_>>();
        let b = store.documents_beside("s1").await.unwrap();
        assert_eq!(ids(&b), ["d1", "d2", "d3"]);
        assert_eq!(b.active.as_deref(), Some("d3"));
        assert_eq!(b.tabs[1].by, Actor::Agent);

        // Opening one again shows it, in its place.
        store.open_beside("s1", "d1", Actor::Agent, 13).await.unwrap();
        let b = store.documents_beside("s1").await.unwrap();
        assert_eq!((ids(&b), b.active.as_deref()), (vec!["d1".into(), "d2".into(), "d3".into()], Some("d1")));
        assert_eq!(b.tabs[0].by, Actor::User, "who opened it first stays");

        store.order_beside("s1", &["d3".into(), "d1".into(), "x".into()]).await.unwrap();
        assert_eq!(ids(&store.documents_beside("s1").await.unwrap()), ["d3", "d1", "d2"]);
        assert!(store.close_beside("s1", "d1").await.unwrap());
        assert!(!store.close_beside("s1", "d1").await.unwrap());
        store.delete_document("d3").await.unwrap();
        let b = store.documents_beside("s1").await.unwrap();
        assert_eq!((ids(&b), b.active.as_deref()), (vec!["d2".into()], Some("d2")));
    }
}
