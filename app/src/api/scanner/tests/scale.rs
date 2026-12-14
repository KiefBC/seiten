//! Opt-in scale checks. Every invocation owns its tree and file-backed database.
//! No server, provider, configured database or configured media root is used.
use super::*;
use crate::{api::library, HashAction::*};
use sea_orm::{ConnectOptions, TransactionTrait};
use serde_json::json;
use std::time::Instant;

fn report(label: &str, start: Instant) {
    println!("metric {label}_us {}", start.elapsed().as_micros());
}

fn populate(tree: &Fixture, groups: i64) {
    for i in 0..groups {
        let dir = tree.0.join(i.to_string());
        fs::create_dir(&dir).unwrap();
        // 90 videos (two extra hardlinks and three independent copies),
        // ten matching sidecars and one ineligible download fragment.
        for n in 0..90 {
            let file = dir.join(format!("{n}.mkv"));
            if matches!(n, 1 | 2) {
                fs::hard_link(dir.join("0.mkv"), file).unwrap();
            } else {
                fs::write(&file, format!("{i}:{}", if n < 6 { 0 } else { n })).unwrap();
                age(&file);
            }
            if n < 10 {
                let sub = dir.join(format!("{n}.en.ass"));
                fs::write(&sub, b"subtitle").unwrap();
                age(&sub);
            }
        }
        fs::write(dir.join("extra.mp4.part"), b"partial").unwrap();
    }
}

async fn open(tree: &Fixture, scratch: &Fixture) -> AppState {
    let mut state = database(scratch).await;
    state.scanner = Scanner::parse(
        &json!([{"id":"shows","path":tree.0,"probe":true,
        "hash_mib_per_second":64,"sonarr":[{"instance":"test","prefix":"/imported"}]}])
        .to_string(),
    );
    store::register(&state, root(&state)).await.unwrap();
    state
}

pub(super) async fn database(scratch: &Fixture) -> AppState {
    let file = url::Url::from_file_path(scratch.0.join("bench.sqlite")).unwrap();
    let mut options = ConnectOptions::new(format!("sqlite://{}?mode=rwc", file.path()));
    options
        .min_connections(1)
        .max_connections(10)
        .sqlx_logging(false);
    let db = Database::connect(options).await.unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db,
        Default::default(),
    )
}

pub(super) async fn seed_library(state: &AppState) {
    // Fixed interactive workload independent of the filesystem population.
    let tx = state.db.begin().await.unwrap();
    for show in 1..=147 {
        let items: Vec<_> = (1..=56).map(|n| {
            json!({"ratingKey":format!("{show}-{n}"),"title":"Episode","parentIndex":1,"index":n})
        }).collect();
        tx.execute_raw(store::sql(
            "INSERT INTO plex_shows(rating_key,machine,section,title,pinned,episodes,synced_at)
            VALUES(?,'fixture','1','Synthetic',0,?,?)",
            [
                show.to_string().into(),
                json!(items).to_string().into(),
                chrono::Local::now().into(),
            ],
        ))
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

pub(super) async fn sample(state: &AppState, label: &str) {
    let start = Instant::now();
    assert_eq!(library::library(state).await.unwrap().shows.len(), 147);
    let list = start.elapsed();
    let start = Instant::now();
    assert_eq!(library::detail(state, "1").await.unwrap().len(), 56);
    println!(
        "response {label} {} {}",
        list.as_micros(),
        start.elapsed().as_micros()
    );
}

async fn space(state: &AppState, scratch: &Fixture, label: &str) {
    let bytes = fs::metadata(scratch.0.join("bench.sqlite")).unwrap().len();
    let query = "SELECT (page_count-freelist_count)*page_size
        FROM pragma_page_count,pragma_freelist_count,pragma_page_size";
    let used: i64 = state
        .db
        .query_one_raw(store::sql(query, []))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap();
    println!("space {label} {bytes} {used}");
}

async fn walk_only(state: &AppState, paths: i64) {
    let worker = root(state).clone();
    let (tx, mut rx) = mpsc::channel(2);
    let start = Instant::now();
    let task =
        tokio::task::spawn_blocking(move || walk::scan(&worker, None, store::Scope::Full, tx));
    let mut seen = 0;
    while let Some(batch) = rx.recv().await {
        if seen == 0 {
            report("first_batch", start);
        }
        seen += batch.len() as i64;
    }
    task.await.unwrap().unwrap();
    report("walk", start);
    assert_eq!(seen, paths);
}

async fn pass(state: &AppState, label: &str) {
    let start = Instant::now();
    request(state, "shows", false).await.unwrap();
    let r = root(state);
    let run = store::claim(state, r).await.unwrap().unwrap();
    execute(state, r, &run).await.unwrap();
    report(label, start);
    assert_eq!(count(state, "scan_stage").await, 0);
    assert_eq!(count(state, "scan_run WHERE outcome!='complete'").await, 0);
}

async fn loaded(state: &AppState) {
    let (done, mut stop) = tokio::sync::watch::channel(false);
    let mut stopped = stop.clone();
    let scan = async {
        pass(state, "loaded").await;
        done.send(true).unwrap();
    };
    let reads = async {
        loop {
            sample(state, "busy").await;
            tokio::select! {
                _ = stop.changed() => break,
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }
    };
    let writers = async {
        loop {
            let start = Instant::now();
            drop(state.writer.lock().await);
            println!("wait {}", start.elapsed().as_micros());
            tokio::select! {
                _ = stopped.changed() => break,
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    };
    tokio::join!(scan, reads, writers);
}

// Deliberately target a writer stall, rather than interpreting a worst-case
// admission result as the probability of failure for a random notification.
async fn churn(state: &AppState) {
    use axum::http::StatusCode;
    let (done, mut stop) = tokio::sync::oneshot::channel();
    let scan = async {
        pass(state, "churn").await;
        let _ = done.send(());
    };
    let arrival = async {
        loop {
            tokio::select! {
                _ = &mut stop => return,
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
            if tokio::time::timeout(Duration::from_millis(20), state.writer.lock())
                .await
                .is_err()
            {
                let start = Instant::now();
                let code = changes::send(state, 2, "/imported/0/89.mkv").await;
                println!(
                    "admission {} {}",
                    code.as_u16(),
                    start.elapsed().as_micros()
                );
                assert!(matches!(
                    code,
                    StatusCode::ACCEPTED | StatusCode::SERVICE_UNAVAILABLE
                ));
                assert_eq!(
                    count(state, "media_delivery").await,
                    1 + i64::from(code == StatusCode::ACCEPTED)
                );
                return;
            }
        }
    };
    tokio::join!(scan, arrival);
    // A retry must be safe whether the first arrival was accepted or timed out.
    assert_eq!(
        changes::send(state, 2, "/imported/0/89.mkv").await,
        StatusCode::ACCEPTED
    );
    assert_eq!(count(state, "media_delivery").await, 2);
}

// Interrupt a full pass after one committed batch. The previous scan
// must already be published, and no part of this run may leak into inventory.
async fn interrupt(state: &AppState) {
    let r = root(state);
    request(state, "shows", false).await.unwrap();
    let run = store::claim(state, r).await.unwrap().unwrap();
    let worker = r.clone();
    let (tx, mut rx) = mpsc::channel(2);
    let task =
        tokio::task::spawn_blocking(move || walk::scan(&worker, None, store::Scope::Full, tx));
    let batch = rx.recv().await.unwrap();
    drop(rx);
    assert!(matches!(task.await.unwrap(), Ok(_) | Err("cancelled")));
    let start = Instant::now();
    assert!(store::stage(state, &run, batch).await.unwrap());
    report("stage_100", start);
    assert_eq!(count(state, "scan_stage").await, 100);
}

async fn backlog(state: AppState, tree: &Fixture, scratch: &Fixture, videos: i64) -> AppState {
    let r = root(&state);
    let start = Instant::now();
    verify(&state, "shows", Start).await.unwrap();
    report("enqueue", start);
    assert_eq!(count(&state, "hash_job").await, videos);
    space(&state, scratch, "queued").await;
    let start = Instant::now();
    let stale = hashing::claim(&state, r).await.unwrap().unwrap();
    report("claim", start);
    let start = Instant::now();
    verify(&state, "shows", Pause).await.unwrap();
    report("pause", start);
    assert!(hashing::claim(&state, r).await.unwrap().is_none());
    state.db.close().await.unwrap();
    // Reopen with a pausing lease, as after interruption before acknowledgement.
    let start = Instant::now();
    let state = open(tree, scratch).await;
    report("restart", start);
    let r = root(&state);
    assert_eq!(count(&state, "hash_job WHERE state='paused'").await, videos);
    verify(&state, "shows", Resume).await.unwrap();
    hashing::process(&state, r, stale).await.unwrap();
    assert_eq!(count(&state, "observation_content").await, 0);
    let start = Instant::now();
    for _ in 0..10 {
        let task = hashing::claim(&state, r).await.unwrap().unwrap();
        hashing::process(&state, r, task).await.unwrap();
    }
    report("ten_jobs", start);
    let verified = count(&state, "observation_content").await;
    assert!(verified >= 10);
    assert_eq!(count(&state, "hash_job").await, videos - verified);
    fs::write(tree.0.join("0/import.mkv"), b"import").unwrap();
    let start = Instant::now();
    assert_eq!(
        changes::send(&state, 1, "/imported/0/import.mkv").await,
        axum::http::StatusCode::ACCEPTED
    );
    changes::drain(&state).await;
    report("import", start);
    assert_eq!(
        count(&state, "media_location WHERE presence='pending'").await,
        1
    );
    assert_eq!(count(&state, "media_target_run").await, 1);
    assert_eq!(count(&state, "hash_job").await, videos - verified);
    let start = Instant::now();
    verify(&state, "shows", Cancel).await.unwrap();
    report("cancel", start);
    assert_eq!(count(&state, "hash_job").await, 0);
    assert_eq!(count(&state, "observation_content").await, verified);
    state
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "creates a temporary synthetic library and SQLite database"]
async fn synthetic_scale() {
    let paths: i64 = std::env::var("SEITEN_BENCH_PATHS")
        .unwrap_or_else(|_| "100".into())
        .parse()
        .unwrap();
    assert!(matches!(paths, 100 | 1000 | 8000 | 16000 | 82000));
    let groups = paths / 100;
    let videos = groups * 90;
    let tree = Fixture::new();
    let scratch = Fixture::new();
    populate(&tree, groups);
    let start = Instant::now();
    let state = open(&tree, &scratch).await;
    report("startup", start);
    seed_library(&state).await;
    space(&state, &scratch, "base").await;
    for _ in 0..20 {
        sample(&state, "idle").await;
    }
    walk_only(&state, paths).await;
    pass(&state, "initial").await;
    assert_eq!(
        count(&state, "media_location WHERE presence='pending'").await,
        paths
    );
    space(&state, &scratch, "initial").await;
    state
        .db
        .execute_unprepared("UPDATE file_observation SET observed_at=observed_at-120")
        .await
        .unwrap();
    pass(&state, "settle").await;
    assert_eq!(count(&state, "sidecar_link").await, groups * 10);
    assert_eq!(
        count(&state, "media_probe WHERE status='queued'").await,
        videos
    );
    space(&state, &scratch, "settled").await;
    // Simulate completed probes without opening the video payloads.
    state
        .db
        .execute_unprepared(
            "UPDATE media_probe SET status='ready',container='matroska';
        INSERT INTO media_stream(location_id,generation,profile,stream_index,kind,codec)
        SELECT location_id,generation,profile,0,'video','hevc' FROM media_probe",
        )
        .await
        .unwrap();
    space(&state, &scratch, "streams").await;
    pass(&state, "unchanged").await;
    space(&state, &scratch, "unchanged").await;
    // Short passes otherwise yield too few latency samples for percentiles.
    for _ in 0..(96_000 / paths).clamp(2, 32) {
        loaded(&state).await;
    }
    space(&state, &scratch, "loaded").await;
    let start = Instant::now();
    let row = status(&state).await.unwrap().remove(0);
    report("summary", start);
    assert_eq!(
        (row.analyzed, row.probe_queue, row.hash_queue, row.settled),
        (videos, 0, 0, videos)
    );
    assert_eq!(count(&state, "file_observation").await, paths);
    let start = Instant::now();
    assert!(!details(&state, "shows", 0).await.unwrap().is_empty());
    report("tracks", start);
    let state = backlog(state, &tree, &scratch, videos).await;
    for i in 0..groups {
        fs::write(tree.0.join(format!("{i}/89.mkv")), b"changed version").unwrap();
    }
    churn(&state).await;
    assert_eq!(count(&state, "file_observation").await, paths + groups + 1);
    assert_eq!(
        count(&state, "media_location WHERE generation=2").await,
        groups
    );
    interrupt(&state).await;
    state.db.close().await.unwrap();
    let state = open(&tree, &scratch).await;
    assert_eq!(count(&state, "scan_stage").await, 0);
    assert_eq!(
        count(&state, "scan_run WHERE outcome='interrupted'").await,
        1
    );
    assert_eq!(count(&state, "media_job WHERE state='queued'").await, 1);
    assert_eq!(count(&state, "file_observation").await, paths + groups + 1);
    let offline = scratch.0.join("offline");
    fs::rename(&tree.0, &offline).unwrap();
    let row = scan(&state).await;
    fs::rename(&offline, &tree.0).unwrap();
    assert_eq!(
        (row.state.as_str(), row.suspect, row.missing),
        ("offline", 0, 0)
    );
    assert_eq!(row.videos, videos + 1);
    assert_eq!(count(&state, "story_episode").await, 0);
    entity::identity::check_integrity(&state.db).await.unwrap();
    state.db.close().await.unwrap();
}
