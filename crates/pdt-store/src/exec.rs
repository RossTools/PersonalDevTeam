//! Remote attempts (PDT-632). On a remote instance: the sessions it runs for an owner (`exec_sessions`). On the owner:
//! each project's placement rules (`project_settings.placement`).

use crate::error::unreadable;
use crate::{Store, StoreError};

/// A session a remote instance runs for its owner: what the relay needs. The session's row is the owner's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecSession {
    pub session_id: String,
    pub link_id: String,
    pub agent: String,
    pub title: String,
    pub ticket_key: Option<String>,
    pub cwd: String,
    /// The session's pdt-mcp token, as the owner made it: the relay passes calls with it on to the owner.
    pub token: String,
    pub created_at: i64,
    pub ended_at: Option<i64>,
    /// A terminal (a PTY, which ends with this instance), not a conversation.
    pub terminal: bool,
}

type Row = (String, String, String, String, Option<String>, String, String, i64, Option<i64>, bool);

fn to_exec(
    (session_id, link_id, agent, title, ticket_key, cwd, token, created_at, ended_at, terminal): Row,
) -> ExecSession {
    ExecSession { session_id, link_id, agent, title, ticket_key, cwd, token, created_at, ended_at, terminal }
}

const COLUMNS: &str = "session_id, link_id, agent, title, ticket_key, cwd, token, created_at, ended_at, terminal";

impl Store {
    /// Records (or, opened again, refreshes) a session this instance runs for an owner.
    pub async fn put_exec_session(&self, e: &ExecSession) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO exec_sessions (session_id, link_id, agent, title, ticket_key, cwd, token, created_at, ended_at, \
             terminal) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?) ON CONFLICT(session_id) DO UPDATE SET \
             agent = excluded.agent, title = excluded.title, ticket_key = excluded.ticket_key, cwd = excluded.cwd, \
             token = excluded.token, ended_at = NULL, terminal = excluded.terminal",
        )
        .bind(&e.session_id)
        .bind(&e.link_id)
        .bind(&e.agent)
        .bind(&e.title)
        .bind(&e.ticket_key)
        .bind(&e.cwd)
        .bind(&e.token)
        .bind(e.created_at)
        .bind(e.terminal)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_exec_session(&self, session_id: &str) -> Result<Option<ExecSession>, StoreError> {
        let sql = format!("SELECT {COLUMNS} FROM exec_sessions WHERE session_id = ?");
        let row: Option<Row> =
            sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(session_id).fetch_optional(&self.pool).await?;
        Ok(row.map(to_exec))
    }

    /// The sessions still open (running, or parked until the owner sends to them) for the owner on `link_id` (every
    /// link's when None), newest first.
    pub async fn list_open_exec_sessions(&self, link_id: Option<&str>) -> Result<Vec<ExecSession>, StoreError> {
        let filter = if link_id.is_some() { "link_id = ? AND ended_at IS NULL" } else { "ended_at IS NULL" };
        let sql = format!("SELECT {COLUMNS} FROM exec_sessions WHERE {filter} ORDER BY created_at DESC, session_id");
        let mut q = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql));
        if let Some(link_id) = link_id {
            q = q.bind(link_id);
        }
        Ok(q.fetch_all(&self.pool).await?.into_iter().map(to_exec).collect())
    }

    /// Its process ended: its pdt-mcp token no longer passes calls on to the owner.
    pub async fn end_exec_session(&self, session_id: &str, at: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE exec_sessions SET ended_at = COALESCE(ended_at, ?), token = '' WHERE session_id = ?")
            .bind(at)
            .bind(session_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Ends every terminal still open: this instance just started, so none of their PTYs runs.
    pub async fn end_open_exec_terminals(&self, at: i64) -> Result<u64, StoreError> {
        let r =
            sqlx::query("UPDATE exec_sessions SET ended_at = ?, token = '' WHERE terminal = 1 AND ended_at IS NULL")
                .bind(at)
                .execute(&self.pool)
                .await?;
        Ok(r.rows_affected())
    }

    /// Forgets the sessions that ended before `before` (opened again, a session gets a new row).
    pub async fn prune_exec_sessions(&self, before: i64) -> Result<u64, StoreError> {
        let r = sqlx::query("DELETE FROM exec_sessions WHERE ended_at IS NOT NULL AND ended_at < ?")
            .bind(before)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected())
    }

    /// A project's placement rules on the owner; none until it is given some.
    pub async fn get_project_placement(
        &self,
        project_id: &str,
    ) -> Result<pdt_core::placement::PlacementSettings, StoreError> {
        let row: Option<(Option<String>,)> =
            sqlx::query_as("SELECT placement FROM project_settings WHERE project_id = ?")
                .bind(project_id)
                .fetch_optional(&self.pool)
                .await?;
        match row.and_then(|(v,)| v) {
            None => Ok(Default::default()),
            Some(v) => serde_json::from_str(&v).map_err(|e| unreadable("placement settings", e)),
        }
    }

    pub async fn put_project_placement(
        &self,
        project_id: &str,
        s: &pdt_core::placement::PlacementSettings,
    ) -> Result<(), StoreError> {
        // The row gets the other settings as they read now, so a project with none keeps its defaults.
        let current = self.get_project_settings(project_id).await?;
        self.put_project_settings(project_id, &current).await?;
        sqlx::query("UPDATE project_settings SET placement = ? WHERE project_id = ?")
            .bind(serde_json::to_string(s).expect("placement settings serialize"))
            .bind(project_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exec_sessions_are_kept_per_link_and_end() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("pdt.db")).await.unwrap();
        let (p, link) = crate::links::tests::remote("rp");
        store.insert_remote_project(&p, &link).await.unwrap();
        let e = ExecSession {
            session_id: "s".into(),
            link_id: link.link_id.clone(),
            agent: "claude".into(),
            title: "Coder · VAL-1".into(),
            ticket_key: Some("VAL-1".into()),
            cwd: "/c".into(),
            token: "s.t".into(),
            created_at: 1,
            ended_at: None,
            terminal: false,
        };
        store.put_exec_session(&e).await.unwrap();
        assert_eq!(store.get_exec_session("s").await.unwrap(), Some(e.clone()));
        store.end_exec_session("s", 5).await.unwrap();
        let ended = store.get_exec_session("s").await.unwrap().unwrap();
        assert_eq!((ended.ended_at, ended.token.as_str()), (Some(5), ""), "its token goes with it");
        assert!(store.list_open_exec_sessions(Some(&link.link_id)).await.unwrap().is_empty());
        store.put_exec_session(&e).await.unwrap();
        assert_eq!(store.get_exec_session("s").await.unwrap(), Some(e.clone()), "opened again");
        assert_eq!(store.list_open_exec_sessions(Some(&link.link_id)).await.unwrap(), std::slice::from_ref(&e));
        assert!(store.list_open_exec_sessions(Some("other")).await.unwrap().is_empty());

        // At startup only the terminals end: a conversation is parked, and starts again when the owner sends to it.
        let shell = ExecSession { session_id: "t".into(), agent: "shell".into(), terminal: true, ..e.clone() };
        store.put_exec_session(&shell).await.unwrap();
        assert_eq!(store.end_open_exec_terminals(9).await.unwrap(), 1);
        let t = store.get_exec_session("t").await.unwrap().unwrap();
        assert_eq!((t.ended_at, t.token.as_str()), (Some(9), ""));
        assert_eq!(store.get_exec_session("s").await.unwrap().unwrap().ended_at, None);
        assert_eq!(store.list_open_exec_sessions(None).await.unwrap(), std::slice::from_ref(&e));

        // Ended sessions are forgotten once they ended long enough ago; open ones never are.
        assert_eq!(store.prune_exec_sessions(9).await.unwrap(), 0, "ended at 9, not before");
        assert_eq!(store.prune_exec_sessions(10).await.unwrap(), 1);
        assert_eq!(store.get_exec_session("t").await.unwrap(), None);
        assert!(store.get_exec_session("s").await.unwrap().is_some());

        store.delete_project("rp").await.unwrap();
        assert_eq!(store.get_exec_session("s").await.unwrap(), None, "gone with the remote project");
    }
}
