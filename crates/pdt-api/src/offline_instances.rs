//! Remote instances offline with work waiting (PDT-636): pickup keeps a ticket placed on an offline instance in To do
//! ("waiting for win-box (offline)") until it is back. Once the instance has been offline for
//! [`pdt_core::link::OFFLINE_NOTIFY_AFTER_MS`] with tickets still waiting for it, the owner notifies the user, once
//! per absence; the notification clears when it is back, nothing waits for it any more or it is no longer joined. One
//! that needs an update (it speaks another link protocol) says so, and is notified about at once: it won't come back
//! by itself.

use crate::routes::{AppState, now_ms};
use pdt_core::link::RemoteInstance;
use pdt_core::notification::{NewNotification, NotificationKind, NotificationTarget, Severity};
use pdt_core::placement::Away;

const KEY_PREFIX: &str = "instance-offline:";

fn key(link_id: &str) -> String {
    format!("{KEY_PREFIX}{link_id}")
}

/// Clears `link_id`'s notification: the instance was removed, left or paired again.
pub(crate) async fn forget(st: &AppState, link_id: &str) {
    crate::notifications::clear(st, &key(link_id)).await;
}

/// The tickets pickup holds for `i` lately (their ids), oldest hold first.
fn waiting_for(st: &AppState, i: &RemoteInstance, now: i64) -> Vec<String> {
    let holds = st.pickup.pickup_holds.lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<(&String, i64)> = holds
        .iter()
        .filter(|(_, h)| {
            h.project_id == i.project_id
                && h.waits_for.as_deref() == Some(i.instance_id.as_str())
                && now - h.at < crate::scheduler::PICKUP_HOLD_SHOWN_MS
        })
        .map(|(id, h)| (id, h.at))
        .collect();
    out.sort_by_key(|(id, at)| (*at, (*id).clone()));
    out.into_iter().map(|(id, _)| id.clone()).collect()
}

/// Notifies about each of `instances` (every joined one) offline or needing an update too long with work waiting, and
/// clears the others' notifications, and those of instances no longer joined.
pub(crate) async fn check(st: &AppState, instances: &[RemoteInstance]) {
    let now = now_ms();
    let protocol = st.link.protocol();
    let live: Option<Vec<String>> = st
        .store
        .live_notifications(&[NotificationKind::ConnectionFailed])
        .await
        .ok()
        .map(|l| l.into_iter().map(|x| x.dedupe_key).filter(|k| k.starts_with(KEY_PREFIX)).collect());
    for k in live.iter().flatten().filter(|k| k.starts_with(KEY_PREFIX)) {
        if !instances.iter().any(|i| key(&i.link_id) == *k) {
            crate::notifications::clear(st, k).await;
        }
    }
    for i in instances {
        let since = i.last_seen_at.unwrap_or(i.created_at);
        let away = match Away::of(i.state(protocol, now)) {
            Some(Away::NeedsUpdate) => Some(Away::NeedsUpdate),
            Some(Away::Offline) if now - since >= pdt_core::link::OFFLINE_NOTIFY_AFTER_MS => Some(Away::Offline),
            _ => None,
        };
        let waiting = if away.is_some() { waiting_for(st, i, now) } else { vec![] };
        let (Some(away), Some(first)) = (away, waiting.first()) else {
            crate::notifications::clear(st, &key(&i.link_id)).await;
            continue;
        };
        // Once per absence: a live one stays as it is.
        if live.as_ref().is_none_or(|l| l.contains(&key(&i.link_id))) {
            continue;
        }
        let n = waiting.len();
        let (title, until) = match away {
            Away::NeedsUpdate => (
                format!("{} needs an update, with work waiting", i.name),
                "until it is updated (Settings › This host › Updates)",
            ),
            _ => (format!("{} is offline with work waiting", i.name), "for it to come back"),
        };
        let mut note = NewNotification::new(
            NotificationKind::ConnectionFailed,
            key(&i.link_id),
            title,
            NotificationTarget::Ticket { id: first.clone(), project_id: i.project_id.clone() },
        );
        note.severity = Severity::Warning;
        note.project_id = Some(i.project_id.clone());
        note.body = format!(
            "{n} ticket{} placed on {} {} waiting {until}.",
            if n == 1 { "" } else { "s" },
            i.name,
            if n == 1 { "is" } else { "are" },
        );
        crate::notifications::notify(st, note).await;
    }
}
