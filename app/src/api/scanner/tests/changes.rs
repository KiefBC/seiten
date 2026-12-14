use super::super::changes::{rescan, sonarr};
use super::*;
use axum::http::StatusCode as Code;
use serde_json::json;

async fn setup(tree: &Fixture) -> AppState {
    let mut state = tree.setup().await;
    state.scanner=Scanner::parse(&json!([{"id":"shows","path":tree.0,"exclude":["skip"],
        "on_library_change":true,"sonarr":[{"instance":"test","prefix":"/imported"},{"instance":"test","prefix":"D:\\TV"}]
    }]).to_string());
    state
}
fn file(id: i64, path: &str) -> serde_json::Value {
    json!({"id":id,"path":path,"sourcePath":"/ignored/download.mkv"})
}
pub(super) async fn send(state: &AppState, id: i64, path: &str) -> Code {
    sonarr(
        state,
        &serde_json::to_vec(
            &json!({"instanceName":"test","eventType":"Download","isUpgrade":true,
        "episodeFile":file(id,path),"deletedFiles":[{"path":"/ignored/former.mkv"}]}),
        )
        .unwrap(),
    )
    .await
}
async fn due(state: &AppState) -> String {
    state
        .db
        .execute_unprepared("UPDATE media_change SET due_at=0")
        .await
        .unwrap();
    store::claim(state, root(state)).await.unwrap().unwrap()
}
pub(super) async fn drain(state: &AppState) {
    let run = due(state).await;
    execute(state, root(state), &run).await.unwrap();
}

#[tokio::test]
async fn scoped_import_rechecks_only_one_directory_and_survives_restart() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    fs::create_dir_all(tree.0.join("series/extras")).unwrap();
    for name in [
        "series/one.mkv",
        "series/one.ass",
        "series/extras/bonus.mkv",
        "outside.mkv",
    ] {
        fs::write(tree.0.join(name), "first").unwrap();
        age(&tree.0.join(name));
    }
    assert_eq!(
        send(&state, 10, "/imported/series/one.mkv").await,
        Code::ACCEPTED
    );
    let batch = json!({"eventType":"Download","instanceName":"test","episodeFiles":[file(10,"/imported/series/one.mkv"),file(11,"D:\\TV\\series\\second.mkv")]});
    assert_eq!(
        sonarr(&state, &serde_json::to_vec(&batch).unwrap()).await,
        Code::ACCEPTED
    );
    assert_eq!(count(&state, "media_change").await, 1);
    assert_eq!(count(&state, "media_delivery").await, 2);
    let first = due(&state).await;
    store::register(&state, root(&state)).await.unwrap();
    execute(&state, root(&state), &first).await.unwrap();
    assert_eq!(
        count(&state, "scan_run WHERE outcome='interrupted'").await,
        1
    );
    drain(&state).await;
    assert_eq!(count(&state, "media_location").await, 2);
    assert_eq!(
        count(&state, "media_location WHERE presence='pending'").await,
        2
    );
    store::register(&state, root(&state)).await.unwrap();
    assert_eq!(count(&state, "media_job WHERE due_at IS NOT NULL").await, 0);
    state
        .db
        .execute_unprepared("UPDATE file_observation SET observed_at=observed_at-120")
        .await
        .unwrap();
    drain(&state).await;
    assert_eq!(
        count(&state, "media_location WHERE presence='present'").await,
        2
    );
    assert_eq!(count(&state, "media_change").await, 0);
    assert_eq!(count(&state, "hash_job").await, 0);
    assert_eq!(count(&state, "media_source_ref").await, 0);
    assert_eq!(
        count(&state, "media_root WHERE last_success IS NOT NULL").await,
        0
    );
    assert_eq!(
        send(&state, 10, "/imported/series/one.mkv").await,
        Code::ACCEPTED
    );
    assert_eq!(count(&state, "media_change").await, 0);
}

#[tokio::test]
async fn upgrade_replay_followup_and_out_of_order_do_not_lose_changes() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    for name in ["one.mkv", "unrelated.mkv"] {
        fs::write(tree.0.join(name), "first").unwrap();
        age(&tree.0.join(name));
    }
    settle(&state).await;
    let path = "/imported/one.mkv";
    fs::remove_file(tree.0.join("unrelated.mkv")).unwrap();
    assert_eq!(send(&state, 20, path).await, Code::ACCEPTED);
    let run = due(&state).await;
    for id in [21, 21, 19, 20] {
        assert_eq!(send(&state, id, path).await, Code::ACCEPTED);
    }
    execute(&state, root(&state), &run).await.unwrap();
    assert_eq!(count(&state, "media_change").await, 1);
    fs::write(tree.0.join("one.mkv"), "replacement").unwrap();
    drain(&state).await;
    assert_eq!(
        count(
            &state,
            "media_location WHERE generation=2 AND presence='pending'"
        )
        .await,
        1
    );
    assert_eq!(
        count(&state, "media_location WHERE presence='present'").await,
        1
    );
    assert_eq!(count(&state, "media_delivery").await, 3);
    assert_eq!(count(&state, "media_target_run").await, 2);
    request(&state, "shows", true).await.unwrap();
    assert_eq!(count(&state, "media_change").await, 0);
    assert_eq!(send(&state, 22, path).await, Code::CONFLICT);
}

#[tokio::test]
async fn invalid_paths_and_saturation_reject_the_entire_delivery() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    for path in [
        "/imported/../x.mkv",
        "/imported/skip/x.mkv",
        "/imported/hidden/.x.mkv",
        "/imported2/x.mkv",
        "/imported/x.mkv.part",
        "/imported/a\\b.mkv",
        "D:\\TV\\..\\x.mkv",
    ] {
        assert!(send(&state, 9, path).await.is_client_error());
    }
    let batch = json!({"eventType":"Download","instanceName":"test","episodeFiles":[file(1,"/imported/x.mkv"),file(2,"/other/x.mkv")]});
    assert!(sonarr(&state, &serde_json::to_vec(&batch).unwrap())
        .await
        .is_client_error());
    assert_eq!(count(&state, "media_delivery").await, 0);
    assert_eq!(count(&state, "media_change").await, 0);
    state.db.execute_unprepared("WITH RECURSIVE nums(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM nums WHERE n<128)
      INSERT INTO media_change(root_id,scope,directory,due_at) SELECT 'shows','folder','d'||n,1 FROM nums;").await.unwrap();
    assert_eq!(
        send(&state, 9, "/imported/new/x.mkv").await,
        Code::TOO_MANY_REQUESTS
    );
    assert_eq!(count(&state, "media_delivery").await, 0);
    assert_eq!(send(&state, 9, "/imported/d1/x.mkv").await, Code::ACCEPTED);
    assert_eq!(count(&state, "media_delivery").await, 1);
}

#[tokio::test]
async fn targeted_scans_never_follow_links_or_publish_unobserved_files() {
    let tree = Fixture::new();
    let outside = Fixture::new();
    let state = setup(&tree).await;
    fs::write(tree.0.join("old.mkv"), "old").unwrap();
    age(&tree.0.join("old.mkv"));
    settle(&state).await;
    fs::write(outside.0.join("new.mkv"), "outside").unwrap();
    symlink(&outside.0, tree.0.join("alias")).unwrap();
    assert_eq!(
        send(&state, 42, "/imported/alias/new.mkv").await,
        Code::ACCEPTED
    );
    drain(&state).await;
    assert_eq!(
        count(&state, "media_location WHERE presence='present'").await,
        1
    );
    assert_eq!(count(&state, "media_change WHERE attempts=1").await, 1);
    fs::remove_file(tree.0.join("alias")).unwrap();
    let moved = tree.0.join("offline");
    let away = outside.0.join("offline");
    fs::rename(&tree.0, &away).unwrap();
    drain(&state).await;
    fs::rename(&away, &tree.0).unwrap();
    assert!(!moved.exists());
    assert_eq!(
        count(&state, "media_change WHERE attempts=2 AND error='offline'").await,
        1
    );
    assert_eq!(
        count(&state, "media_location WHERE presence='present'").await,
        1
    );
}

#[tokio::test]
async fn durable_root_rescan_is_bounded_and_fails_fast_when_busy() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    let body = br#"{"root":"shows","requestId":"message-1"}"#;
    let guard = state.writer.lock().await;
    assert_eq!(rescan(&state, body).await, Code::SERVICE_UNAVAILABLE);
    drop(guard);
    assert_eq!(count(&state, "media_delivery").await, 0);
    for _ in 0..2 {
        assert_eq!(rescan(&state, body).await, Code::ACCEPTED);
    }
    assert_eq!(count(&state, "media_change").await, 1);
    assert!(rescan(
        &state,
        br#"{"root":"shows","path":"../bad","requestId":"2"}"#
    )
    .await
    .is_client_error());
    store::register(&state, root(&state)).await.unwrap();
    fs::write(tree.0.join("ok.mkv"), "ok").unwrap();
    drain(&state).await;
    assert_eq!(
        count(&state, "media_root WHERE last_success IS NOT NULL").await,
        1
    );
    assert_eq!(count(&state, "media_change").await, 0);
}

#[tokio::test]
async fn scoped_settling_leaves_other_pending_items_and_manual_work_alone() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    for folder in ["A", "B"] {
        fs::create_dir(tree.0.join(folder)).unwrap();
        let f = tree.0.join(folder).join("one.mkv");
        fs::write(&f, "entry").unwrap();
        age(&f);
    }
    scan(&state).await;
    state.db.execute_unprepared("UPDATE file_observation SET observed_at=observed_at-120; UPDATE media_job SET due_at=NULL").await.unwrap();
    assert_eq!(send(&state, 3, "/imported/A/one.mkv").await, Code::ACCEPTED);
    drain(&state).await;
    assert_eq!(
        count(&state, "media_location WHERE presence='present'").await,
        1
    );
    assert_eq!(
        count(&state, "media_location WHERE presence='pending'").await,
        1
    );
    let r = status(&state).await.unwrap().remove(0);
    assert!(r.last_folder_check.is_some());
    assert_eq!(r.change_queue, 0);
    assert_eq!(send(&state, 4, "/imported/A/one.mkv").await, Code::ACCEPTED);
    let run = due(&state).await;
    request(&state, "shows", true).await.unwrap();
    execute(&state, root(&state), &run).await.unwrap();
    assert_eq!(count(&state, "scan_stage").await, 0);
    assert_eq!(count(&state, "scan_run WHERE outcome='cancelled'").await, 1);
    assert_eq!(
        count(&state, "media_location WHERE presence='pending'").await,
        1
    );
}

#[tokio::test]
async fn new_import_can_retry_a_folder_after_exhaustion_but_replays_cannot() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    let path = "/imported/season/a.mkv";
    assert_eq!(send(&state, 1, path).await, Code::ACCEPTED);
    state
        .db
        .execute_unprepared("UPDATE media_change SET attempts=9,due_at=NULL,error='partial'")
        .await
        .unwrap();
    assert_eq!(send(&state, 1, path).await, Code::ACCEPTED);
    assert!(store::delay(&state, root(&state)).await.unwrap().is_none());
    assert_eq!(send(&state, 2, path).await, Code::ACCEPTED);
    assert!(store::delay(&state, root(&state)).await.unwrap().is_some());
    state
        .db
        .execute_unprepared("UPDATE media_delivery SET expires_at=0")
        .await
        .unwrap();
    assert_eq!(send(&state, 1, path).await, Code::ACCEPTED);
    assert_eq!(count(&state, "media_delivery").await, 1);
}

#[tokio::test]
async fn empty_import_destination_retries_without_binding_an_empty_mount() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    assert_eq!(send(&state, 1, "/imported/wait.mkv").await, Code::ACCEPTED);
    drain(&state).await;
    assert_eq!(
        count(&state, "media_root WHERE volume IS NOT NULL").await,
        0
    );
    assert_eq!(
        count(&state, "media_change WHERE attempts=1 AND error='partial'").await,
        1
    );
    fs::write(tree.0.join("wait.mkv"), "arrived").unwrap();
    drain(&state).await;
    assert_eq!(count(&state, "media_location").await, 1);
}

#[tokio::test]
async fn stopped_root_cannot_acknowledge_an_unrunnable_request() {
    let tree = Fixture::new();
    let state = setup(&tree).await;
    state
        .db
        .execute_unprepared("UPDATE media_job SET state='offline',attempts=9,due_at=NULL")
        .await
        .unwrap();
    assert_eq!(send(&state, 1, "/imported/one.mkv").await, Code::CONFLICT);
    assert_eq!(count(&state, "media_delivery").await, 0);
    assert_eq!(count(&state, "media_change").await, 0);
}

#[tokio::test]
async fn stalled_folder_makes_offline_evidence_stale_until_recovery() {
    let tree = Fixture::new();
    let mut state = verification::configured(&tree, false).await;
    fs::write(tree.0.join("video.mkv"), "video").unwrap();
    age(&tree.0.join("video.mkv"));
    settle(&state).await;
    verify(&state, "shows", crate::HashAction::Start)
        .await
        .unwrap();
    verification::drain(&state).await;
    state.scanner = Scanner::parse(
        &json!([{"id":"shows","path":tree.0,"exclude":["skip"],
      "sonarr":[{"instance":"test","prefix":"/imported"}]}])
        .to_string(),
    );
    assert_eq!(send(&state, 7, "/imported/video.mkv").await, Code::ACCEPTED);
    let run = due(&state).await;
    store::finish(&state, root(&state), &run, Err("offline"))
        .await
        .unwrap();
    assert_eq!(
        audit::report(&state, 0, crate::AuditFilter::Stale)
            .await
            .unwrap()
            .total,
        1
    );
    drain(&state).await;
    assert_eq!(
        audit::report(&state, 0, crate::AuditFilter::Stale)
            .await
            .unwrap()
            .total,
        0
    );
}
