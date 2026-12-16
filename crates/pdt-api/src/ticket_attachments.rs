//! A ticket's attachments (PDT-300): screenshots and text files in `<data dir>/tickets/<ticket id>/attachments/`,
//! their metadata in the store. The user adds them from the UI (`POST /api/tickets/{id}/attachments`), the PM and
//! agents through pdt-mcp by local path ([`attach_path`]). Removed with their ticket ([`prune`]).

use crate::error::{ApiError, OrNotFound, codes};
use crate::extract::ApiBytes;
use crate::extract::ApiPath;
use crate::extract::ApiQuery;
use crate::routes::{AppState, now_ms};
use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use pdt_core::conversation::composer::MAX_IMAGE_BYTES;
use pdt_core::session::Session;
use pdt_core::ticket::{Actor, By};
use pdt_core::ticket_attachment::{
    Refused, TicketAttachment, clean_name, home_dot_refusal, outside_roots, path_refusal, sniff,
};
use pdt_store::AddAttachment;
use std::path::PathBuf;

fn tickets_dir(st: &AppState) -> PathBuf {
    st.data_dir.join("tickets")
}

fn dir(st: &AppState, ticket_id: &str) -> PathBuf {
    tickets_dir(st).join(ticket_id).join("attachments")
}

/// Where an attachment's file is (what `get_ticket` gives agents).
pub(crate) fn path_of(st: &AppState, a: &TicketAttachment) -> PathBuf {
    dir(st, &a.ticket_id).join(a.file_name())
}

/// A `ticket.commented` trigger with its attachments' local paths filled in (`attachments[].path`), and
/// `attachmentList`, the lines a message gives them in (PDT-341).
pub(crate) fn fill_paths(st: &AppState, trigger: &mut serde_json::Value) {
    let Some(ticket) = trigger["ticketId"].as_str().map(String::from) else { return };
    let Some(list) = trigger.get_mut("attachments").and_then(|a| a.as_array_mut()) else { return };
    let mut lines = Vec::new();
    for a in list {
        let Some(file) = a["fileName"].as_str().filter(|f| !f.is_empty()) else { continue };
        let path = dir(st, &ticket).join(file);
        lines.push(format!("- {}: {}", a["name"].as_str().unwrap_or(file), path.display()));
        a["path"] = serde_json::json!(path);
    }
    if !lines.is_empty() {
        trigger["attachmentList"] =
            serde_json::json!(format!("\n\nAttached (open them at these paths):\n{}", lines.join("\n")));
    }
}

fn refused(r: Refused) -> ApiError {
    let status = if r.too_large { StatusCode::PAYLOAD_TOO_LARGE } else { StatusCode::BAD_REQUEST };
    ApiError::new(status, r.code, r.message)
}

/// A ticket's id from its id or key (PDT-271).
async fn ticket_id(st: &AppState, given: &str) -> Result<String, ApiError> {
    if st.store.get_ticket_summary(given).await?.is_some() {
        return Ok(given.to_string());
    }
    st.store.ticket_id_by_key(given).await?.or_404("ticket")
}

/// Keeps `bytes` as an attachment of the ticket, by `by`. The bytes decide what it is ([`sniff`]).
pub(crate) async fn attach(
    st: &AppState,
    ticket_id: &str,
    name: &str,
    bytes: Vec<u8>,
    by: &By,
) -> Result<TicketAttachment, ApiError> {
    let media_type = sniff(name, &bytes).map_err(refused)?;
    let a = TicketAttachment {
        id: uuid::Uuid::now_v7().to_string(),
        ticket_id: ticket_id.to_string(),
        name: clean_name(name, media_type),
        media_type: media_type.to_string(),
        size: bytes.len() as i64,
        actor: if by.actor == Actor::User { Actor::User } else { Actor::Agent },
        agent: by.agent.clone(),
        event_id: None,
        created_at: now_ms(),
    };
    let file = path_of(st, &a);
    let written = file.clone();
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(written.parent().expect("attachments dir"))?;
        std::fs::write(&written, &bytes)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(|e| ApiError::io("saving the attachment", e))?;
    let added = st.store.add_ticket_attachment(&a).await;
    if !matches!(added, Ok(AddAttachment::Added)) {
        let _ = std::fs::remove_file(&file);
    }
    match added? {
        AddAttachment::Added => Ok(a),
        AddAttachment::NoTicket => Err(ApiError::not_found("ticket")),
        AddAttachment::Full => Err(ApiError::conflict(
            codes::TOO_MANY_ATTACHMENTS,
            format!(
                "a ticket holds at most {} attachments; remove one first",
                pdt_core::ticket_attachment::MAX_PER_TICKET
            ),
        )),
    }
}

/// Where an agent may attach files from ([`outside_roots`]), with links resolved: its own folders (see
/// [`own_folders`]), the temporary folder (where screenshots usually go) and PDT's data folder. Blocking.
fn attach_roots(own: Vec<PathBuf>, data_dir: &std::path::Path) -> Vec<PathBuf> {
    let mut roots = own;
    roots.extend([std::env::temp_dir(), data_dir.to_path_buf()]);
    if cfg!(unix) {
        roots.push(PathBuf::from("/tmp"));
    }
    roots.into_iter().filter_map(|r| r.canonicalize().ok()).collect()
}

/// The file an agent names, as `(name, bytes)`: a local path (absolute; a readable regular file in the session's
/// folder, the temporary folder or PDT's attachments, never a secret, see [`attach_roots`], [`path_refusal`] and
/// [`home_dot_refusal`]), or `pasted:N`, the Nth newest image the user pasted into this conversation (`pasted:1` the
/// latest). A session on another instance attaches only `pasted:N`: its folder is on that machine, so it is no folder
/// here, and this machine's temporary folder is none of its agent's business (PDT-740).
pub(crate) async fn read_for_agent(st: &AppState, session: &Session, given: &str) -> Result<(String, Vec<u8>), String> {
    let given = given.trim();
    let path = match (given.strip_prefix("pasted:"), &session.instance) {
        (Some(n), _) => pasted(st, session, n)?,
        (None, Some(on)) => {
            return Err(format!(
                "{given}: this session runs on {}, so it can attach only images pasted into the conversation \
                 (pasted:1 the newest), not files by path",
                on.name
            ));
        }
        (None, None) => PathBuf::from(given),
    };
    let data_dir = st.data_dir.canonicalize().unwrap_or_else(|_| st.data_dir.clone());
    let own = own_folders(st, session).await;
    let home = st.home_dir.get().and_then(|h| h.canonicalize().ok());
    tokio::task::spawn_blocking(move || {
        if !path.is_absolute() {
            return Err(format!("{} is not an absolute path", path.display()));
        }
        let real = path.canonicalize().map_err(|e| format!("can't read {}: {e}", path.display()))?;
        let refused = path_refusal(&real, &data_dir).or_else(|| path_refusal(&path, &data_dir)).or_else(|| {
            let roots = attach_roots(own, &data_dir);
            outside_roots(&real, &roots).or_else(|| home.and_then(|h| home_dot_refusal(&real, &h, &roots)))
        });
        if let Some(why) = refused {
            return Err(format!("{}: {why}", path.display()));
        }
        let meta = std::fs::metadata(&real).map_err(|e| format!("can't read {}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("{} is not a file", path.display()));
        }
        if meta.len() > MAX_IMAGE_BYTES as u64 {
            return Err(format!("{} is too big: an image may be at most 10 MB, a text file 1 MB", path.display()));
        }
        let bytes = std::fs::read(&real).map_err(|e| format!("can't read {}: {e}", path.display()))?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok((name, bytes))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The folders a session attaches its own files from: its folder, or for the PM (whose folder is the one all
/// checkouts share, maybe the home folder) the projects' checkouts (PDT-891).
async fn own_folders(st: &AppState, session: &Session) -> Vec<PathBuf> {
    if !crate::pm::is_pm_session(st, session).await {
        return vec![PathBuf::from(&session.cwd)];
    }
    let projects = st.store.list_projects().await.unwrap_or_default();
    projects.into_iter().filter(|p| !p.is_host()).map(|p| PathBuf::from(p.repo_path)).collect()
}

/// The Nth newest image pasted into the session's conversation (attachment ids are time-ordered).
fn pasted(st: &AppState, session: &Session, n: &str) -> Result<PathBuf, String> {
    let n: usize = n.trim().parse().ok().filter(|n| *n >= 1).ok_or("pasted:N needs a number from 1 (the latest)")?;
    let folder = crate::sessions::session_data_dir(st, &session.id).join("attachments");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    files.sort();
    files.into_iter().rev().nth(n - 1).ok_or_else(|| match n {
        1 => "no image has been pasted into this conversation".to_string(),
        _ => format!("this conversation has fewer than {n} pasted images"),
    })
}

/// Reads and checks each file an agent names (see [`read_for_agent`]) before any is kept, so a bad one changes nothing.
pub(crate) async fn read_files(
    st: &AppState,
    session: &Session,
    files: &[String],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    // A session reading outside input attaches nothing: it could be talked into attaching a private file (PDT-201).
    if crate::untrusted::triaging(st, session).await {
        return Err("this session triages input from outside PDT, so it can't attach files".into());
    }
    let mut read = Vec::new();
    for f in files {
        let (name, bytes) = read_for_agent(st, session, f).await?;
        sniff(&name, &bytes).map_err(|r| format!("{f}: {}", r.message))?;
        read.push((name, bytes));
    }
    Ok(read)
}

/// Attaches files [`read_files`] read.
pub(crate) async fn attach_read(
    st: &AppState,
    ticket_id: &str,
    read: Vec<(String, Vec<u8>)>,
    by: &By,
) -> Result<Vec<TicketAttachment>, String> {
    let mut out = Vec::new();
    for (name, bytes) in read {
        out.push(attach(st, ticket_id, &name, bytes, by).await.map_err(|e| e.message().to_string())?);
    }
    Ok(out)
}

/// What a tool's answer says about the files it attached.
pub(crate) fn attached_json(st: &AppState, list: &[TicketAttachment]) -> serde_json::Value {
    serde_json::Value::Array(
        list.iter()
            .map(|a| {
                serde_json::json!({"id": a.id, "name": a.name, "mediaType": a.media_type, "size": a.size,
                                   "path": path_of(st, a), "markdown": a.markdown()})
            })
            .collect(),
    )
}

/// Removes the attachment folders of tickets that no longer exist (after a ticket or project is deleted). Never fails.
/// The folder holds one entry per ticket that ever had an attachment, so it is listed and pruned on the blocking pool.
pub(crate) async fn prune(st: &AppState) {
    let root = tickets_dir(st);
    let listed = root.clone();
    let ids: Vec<String> = tokio::task::spawn_blocking(move || {
        std::fs::read_dir(&listed)
            .map(|r| {
                r.flatten()
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    if ids.is_empty() {
        return;
    }
    let Ok(live) = st.store.existing_ticket_ids(&ids).await else { return };
    let gone: Vec<String> = ids.into_iter().filter(|id| !live.contains(id)).collect();
    let _ = tokio::task::spawn_blocking(move || {
        for id in gone {
            if let Err(e) = std::fs::remove_dir_all(root.join(&id)) {
                tracing::warn!(ticket = %id, error = %e, "could not remove a deleted ticket's attachments");
            }
        }
    })
    .await;
}

#[derive(serde::Deserialize)]
pub(crate) struct UploadQuery {
    /// The file's name (its extension names a text file's type).
    #[serde(default)]
    name: String,
    /// `user` from PDT's UI; anything else is an agent.
    #[serde(default)]
    by: Option<Actor>,
}

/// `POST /api/tickets/{id}/attachments?name=`: the body is the file itself (an image up to 10 MB, or UTF-8 text up
/// to 1 MB).
pub(crate) async fn upload(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<UploadQuery>,
    ApiBytes(body): ApiBytes,
) -> Result<(StatusCode, Json<TicketAttachment>), ApiError> {
    let id = ticket_id(&st, &id).await?;
    let by = By::from(if q.by == Some(Actor::User) { Actor::User } else { Actor::Agent });
    let a = attach(&st, &id, &q.name, body.to_vec(), &by).await?;
    Ok((StatusCode::CREATED, Json(a)))
}

/// `GET /api/tickets/{id}/attachments`: oldest first.
pub(crate) async fn list(
    State(st): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Vec<TicketAttachment>>, ApiError> {
    let id = ticket_id(&st, &id).await?;
    Ok(Json(st.store.ticket_attachments(&id).await?))
}

#[derive(serde::Deserialize)]
pub(crate) struct GetQuery {
    /// `1`: save it (`Content-Disposition: attachment`) rather than show it.
    #[serde(default)]
    download: Option<String>,
}

/// `GET /api/tickets/{id}/attachments/{aid}`: the file. Text is always `text/plain` (never rendered as a page).
/// `?download=1` sends it to be saved under its name.
pub(crate) async fn get(
    State(st): State<AppState>,
    ApiPath((id, aid)): ApiPath<(String, String)>,
    ApiQuery(q): ApiQuery<GetQuery>,
) -> Result<Response, ApiError> {
    let id = ticket_id(&st, &id).await?;
    let a = st.store.get_ticket_attachment(&id, &aid).await?.or_404("attachment")?;
    let bytes = tokio::fs::read(path_of(&st, &a))
        .await
        .map_err(|e| ApiError::io_404("attachment", "reading the attachment", e))?;
    let media_type = if a.is_image() { a.media_type.clone() } else { "text/plain; charset=utf-8".into() };
    let kind = if crate::files_download::flag(&q.download) { "attachment" } else { "inline" };
    Ok((
        [
            (header::CONTENT_TYPE, media_type),
            (header::CONTENT_DISPOSITION, crate::files_download::disposition(kind, &a.name)),
            // Ids are never reused, so the bytes never change.
            (header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox".to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// `DELETE /api/tickets/{id}/attachments/{aid}`.
pub(crate) async fn remove(
    State(st): State<AppState>,
    ApiPath((id, aid)): ApiPath<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let id = ticket_id(&st, &id).await?;
    let a = st.store.get_ticket_attachment(&id, &aid).await?.or_404("attachment")?;
    st.store.delete_ticket_attachment(&id, &aid).await?;
    let _ = tokio::fs::remove_file(path_of(&st, &a)).await;
    Ok(StatusCode::NO_CONTENT)
}

/// This module's API routes; `routes::router` merges them under `/api`.
pub(crate) fn router() -> axum::Router<crate::AppState> {
    use axum::routing::get;
    axum::Router::new()
        .route(
            "/tickets/{id}/attachments",
            get(list)
                .post(upload)
                // Room for the largest image; anything bigger is refused with a clear error.
                .layer(axum::extract::DefaultBodyLimit::max(pdt_core::conversation::composer::MAX_IMAGE_BYTES + 1)),
        )
        .route("/tickets/{id}/attachments/{attachment_id}", get(self::get).delete(remove))
}
