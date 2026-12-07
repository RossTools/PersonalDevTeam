//! PDT-805: the user's keyboard shortcuts are kept over a restart, and only well-formed changes are.

use crate::common;
use axum::http::StatusCode;
use common::call;
use pdt_api::router;
use pdt_store::Store;
use serde_json::json;

#[tokio::test]
async fn changes_are_kept_over_a_restart_and_reset() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("pdt.db");
    let app = router(common::app_state(Store::open(&db).await.unwrap(), tmp.path()), None);
    let (s, v) = call(&app, "GET", "/api/keymap", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!({"prefix": null, "keys": {}}));

    let changes = json!({"prefix": "Ctrl+B", "keys": {"tab.close": "Ctrl+Shift+Q", "notes.chord": null}});
    let (s, v) = call(&app, "PUT", "/api/keymap", Some(changes.clone())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, changes);

    // A new pdtd on the same data reads them back.
    drop(app);
    let app = router(common::app_state(Store::open(&db).await.unwrap(), tmp.path()), None);
    let (_, v) = call(&app, "GET", "/api/keymap", None).await;
    assert_eq!(v, changes);

    let (s, _) = call(&app, "DELETE", "/api/keymap", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = call(&app, "GET", "/api/keymap", None).await;
    assert_eq!(v, json!({"prefix": null, "keys": {}}));
}

#[tokio::test]
async fn malformed_changes_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(common::app_state(Store::open(&tmp.path().join("pdt.db")).await.unwrap(), tmp.path()), None);
    for bad in [
        json!({"prefix": "]"}),
        json!({"keys": {"Bad id": "c"}}),
        json!({"keys": {"tab.close": ""}}),
        // Keys a press never matches (PDT-856), and a one-step key that would catch typing.
        json!({"prefix": "Ctrl+k"}),
        json!({"keys": {"nonexistent.action": "garbage!!"}}),
        json!({"keys": {"tab.close": "X"}}),
    ] {
        let (s, v) = call(&app, "PUT", "/api/keymap", Some(bad.clone())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} → {v}");
    }
    let (_, v) = call(&app, "GET", "/api/keymap", None).await;
    assert_eq!(v, json!({"prefix": null, "keys": {}}));
}
