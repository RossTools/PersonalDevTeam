//! Connections of kinds no integration adds any more ([`RETIRED_CONNECTION_KINDS`]): nothing uses or shows them, so
//! an upgraded install deletes them, keychain item first, when it starts.

use crate::AppState;
use pdt_core::integration::RETIRED_CONNECTION_KINDS;

/// Deletes each retired connection's secret, then the connection. One whose secret can't be deleted (a locked
/// keychain) stays, logged, for the next start to try again.
pub async fn forget_retired_connections(st: &AppState) {
    let all = match st.store.list_connections().await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, "could not list the connections");
            return;
        }
    };
    let retired: Vec<_> = all.into_iter().filter(|c| RETIRED_CONNECTION_KINDS.contains(&c.kind.as_str())).collect();
    let mut names = Vec::new();
    for c in &retired {
        let (secrets, account) = (st.secrets.clone(), crate::workflow::routes::secret_account(&c.id));
        match tokio::task::spawn_blocking(move || secrets.delete(&account)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::warn!(error = %e, connection = %c.name, "could not delete a retired connection's secret");
                continue;
            }
            Err(e) => {
                tracing::warn!(error = %e, connection = %c.name, "could not delete a retired connection's secret");
                continue;
            }
        }
        match st.store.delete_connection(&c.id).await {
            Ok(_) => {
                tracing::info!(connection = %c.name, kind = %c.kind, "deleted a retired connection");
                names.push(c.name.as_str());
            }
            Err(e) => tracing::warn!(error = %e, connection = %c.name, "could not delete a retired connection"),
        }
    }
    if !names.is_empty() {
        crate::connection_health::forget(st, &names).await;
    }
}
