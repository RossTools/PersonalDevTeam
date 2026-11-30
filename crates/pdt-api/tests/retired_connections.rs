//! PDT-791: connections of kinds no integration adds any more (the cloud instances' AWS and Azure, only in nightlies)
//! go when PDT starts, with their keychain items; every other connection stays.

use crate::common;

use pdt_core::workflow::api::Connection;
use pdt_store::Store;
use serde_json::json;

fn connection(id: &str, kind: &str) -> Connection {
    Connection {
        id: id.into(),
        name: id.into(),
        kind: kind.into(),
        url: String::new(),
        config: json!({}),
        has_secret: true,
        created_at: 1,
        updated_at: 1,
        last_error: None,
        last_error_at: None,
    }
}

#[tokio::test]
async fn retired_connections_and_their_secrets_go_on_start_and_others_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("pdt.db")).await.unwrap();
    let st = common::app_state(store, tmp.path());
    for (id, kind) in [("ec2", "aws"), ("vm", "azure"), ("hook", "http")] {
        st.store.insert_connection(&connection(id, kind)).await.unwrap();
        st.secrets.set(&format!("connection:{id}"), &format!("{id}-secret")).unwrap();
    }

    pdt_api::forget_retired_connections(&st).await;

    let left: Vec<_> = st.store.list_connections().await.unwrap().into_iter().map(|c| c.id).collect();
    assert_eq!(left, ["hook"]);
    assert_eq!(st.secrets.get("connection:ec2").unwrap(), None, "the AWS key is gone from the keychain");
    assert_eq!(st.secrets.get("connection:vm").unwrap(), None, "the Azure secret is gone from the keychain");
    assert_eq!(st.secrets.get("connection:hook").unwrap().as_deref(), Some("hook-secret"));

    // Nothing left to do the next time.
    pdt_api::forget_retired_connections(&st).await;
    assert_eq!(st.store.list_connections().await.unwrap().len(), 1);
}
