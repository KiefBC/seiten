use super::super::hashing;
use super::*;
use crate::HashAction::*;

pub(super) async fn configured(tree: &Fixture, ed2k: bool) -> AppState {
    let mut state = tree.setup().await;
    state.scanner=Scanner::parse(&serde_json::json!([{"id":"shows","path":tree.0,"exclude":["skip"],"hash_mib_per_second":64,"ed2k":ed2k}]).to_string());
    store::register(&state, root(&state)).await.unwrap();
    state
}

pub(super) async fn drain(state: &AppState) {
    let root = root(state);
    while let Some(task) = hashing::claim(state, root).await.unwrap() {
        hashing::process(state, root, task).await.unwrap();
    }
}

#[tokio::test]
async fn explicit_verification_deduplicates_only_equal_content() {
    let tree = Fixture::new();
    let file = tree.0.join("a.mkv");
    fs::write(&file, b"abc").unwrap();
    fs::hard_link(&file, tree.0.join("linked.mp4")).unwrap();
    fs::copy(&file, tree.0.join("copy.mkv")).unwrap();
    fs::create_dir(tree.0.join("other")).unwrap();
    fs::write(tree.0.join("other/a.mkv"), b"xyz").unwrap();
    fs::write(tree.0.join("a.ass"), b"sub").unwrap();
    for name in ["a.mkv", "linked.mp4", "copy.mkv", "other/a.mkv", "a.ass"] {
        age(&tree.0.join(name));
    }
    let disabled = tree.setup().await;
    assert!(verify(&disabled, "shows", Start).await.is_err());
    let state = configured(&tree, true).await;
    scan(&state).await;
    verify(&state, "shows", Start).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 0);
    settle(&state).await;
    assert_eq!(count(&state, "hash_job").await, 0);
    verify(&state, "shows", Start).await.unwrap();
    verify(&state, "shows", Start).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 4);
    drain(&state).await;
    assert_eq!(count(&state, "media_content").await, 2);
    assert_eq!(count(&state, "media_digest WHERE variant='red'").await, 2);
    assert_eq!(count(&state, "observation_content").await, 4);
    assert_eq!(count(&state, "story_episode").await, 0);
    assert_eq!(count(&state, "hash_job").await, 0);
    let row = scan(&state).await;
    assert_eq!(
        (row.verified, row.verified_bytes, row.distinct_content),
        (4, 12, 2)
    );
    verify(&state, "shows", Start).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 0);
    verify(&state, "shows", Force).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 4);
    verify(&state, "shows", Pause).await.unwrap();
    assert!(hashing::claim(&state, root(&state))
        .await
        .unwrap()
        .is_none());
    store::register(&state, root(&state)).await.unwrap();
    assert_eq!(count(&state, "hash_job WHERE state='paused'").await, 4);
    verify(&state, "shows", Resume).await.unwrap();
    let stale = hashing::claim(&state, root(&state)).await.unwrap().unwrap();
    store::register(&state, root(&state)).await.unwrap();
    hashing::process(&state, root(&state), stale).await.unwrap();
    assert_eq!(count(&state, "hash_job WHERE state='queued'").await, 4);
    verify(&state, "shows", Cancel).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 0);
    assert_eq!(count(&state, "observation_content").await, 4);
}

#[tokio::test]
async fn verification_fences_replaced_files_and_conflicting_evidence() {
    let tree = Fixture::new();
    let file = tree.0.join("sample.mkv");
    fs::write(&file, b"abc").unwrap();
    age(&file);
    let state = configured(&tree, true).await;
    settle(&state).await;
    verify(&state, "shows", Start).await.unwrap();
    let root = root(&state);
    let job = hashing::claim(&state, root).await.unwrap().unwrap();
    let old = fs::metadata(&file).unwrap().modified().unwrap();
    fs::rename(&file, tree.0.join("old")).unwrap();
    fs::write(&file, b"xyz").unwrap();
    fs::File::open(&file).unwrap().set_modified(old).unwrap();
    hashing::process(&state, root, job).await.unwrap();
    assert_eq!(count(&state, "media_content").await, 0);
    settle(&state).await;
    verify(&state, "shows", Start).await.unwrap();
    drain(&state).await;
    assert_eq!(
        count(&state, "observation_content WHERE generation=2").await,
        1
    );
    state
        .db
        .execute_unprepared("UPDATE media_digest SET digest='contradiction'")
        .await
        .unwrap();
    verify(&state, "shows", Force).await.unwrap();
    drain(&state).await;
    assert_eq!(
        count(
            &state,
            "hash_job WHERE state='conflict' AND candidate_red IS NOT NULL"
        )
        .await,
        1
    );
    assert_eq!(
        count(&state, "media_digest WHERE digest='contradiction'").await,
        1
    );
    assert_eq!(count(&state, "observation_content").await, 1);
    assert_eq!(status(&state).await.unwrap()[0].verified, 0);
    verify(&state, "shows", Cancel).await.unwrap();
    assert_eq!(count(&state, "hash_job WHERE state='conflict'").await, 1);
}

#[tokio::test]
async fn verification_rolls_back_and_upgrades_optional_hashes() {
    let tree = Fixture::new();
    let file = tree.0.join("video.mkv");
    fs::write(&file, vec![0u8; 9_728_000]).unwrap();
    age(&file);
    let mut state = configured(&tree, false).await;
    settle(&state).await;
    verify(&state, "shows", Start).await.unwrap();
    state
        .db
        .execute_unprepared(
            "CREATE TRIGGER fail_content BEFORE INSERT ON observation_content
        BEGIN SELECT RAISE(ABORT,'simulated failure'); END;",
        )
        .await
        .unwrap();
    let task = hashing::claim(&state, root(&state)).await.unwrap().unwrap();
    assert!(hashing::process(&state, root(&state), task).await.is_err());
    assert_eq!(count(&state, "media_content").await, 0);
    assert_eq!(
        count(&state, "hash_job WHERE state='queued' AND token IS NULL").await,
        1
    );
    state
        .db
        .execute_unprepared("DROP TRIGGER fail_content; UPDATE hash_job SET due_at=0;")
        .await
        .unwrap();
    drain(&state).await;
    assert_eq!(count(&state, "media_digest").await, 0);
    assert_eq!(count(&state, "observation_content").await, 1);
    state.scanner=Scanner::parse(&serde_json::json!([{"id":"shows","path":tree.0,"exclude":["skip"],"hash_mib_per_second":64,"ed2k":true}]).to_string());
    store::register(&state, root(&state)).await.unwrap();
    verify(&state, "shows", Start).await.unwrap();
    drain(&state).await;
    assert_eq!(
        count(
            &state,
            "media_digest WHERE variant='red' AND digest='fc21d9af828f92a8df64beac3357425d'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &state,
            "media_digest WHERE variant='blue' AND digest='d7def262a127cd79096a108e7a9fc138'"
        )
        .await,
        1
    );
    assert_eq!(count(&state, "media_content").await, 1);
    assert_eq!(count(&state, "observation_content").await, 1);
    store::register(&state, root(&state)).await.unwrap();
    verify(&state, "shows", Start).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 0);
}

#[tokio::test]
async fn verification_move_across_roots_reuses_content_after_full_read() {
    let a = Fixture::new();
    let b = Fixture::new();
    let file = a.0.join("start.mkv");
    fs::write(&file, b"video").unwrap();
    age(&file);
    let mut state = configured(&a, false).await;
    settle(&state).await;
    verify(&state, "shows", Start).await.unwrap();
    drain(&state).await;
    fs::rename(file, b.0.join("renamed.mp4")).unwrap();
    state.scanner = Scanner::parse(
        &serde_json::json!([{"id":"second","path":b.0,"hash_mib_per_second":64}]).to_string(),
    );
    let r = root(&state);
    store::register(&state, r).await.unwrap();
    for _ in 0..2 {
        request(&state, "second", false).await.unwrap();
        let run = store::claim(&state, r).await.unwrap().unwrap();
        execute(&state, r, &run).await.unwrap();
        state
            .db
            .execute_unprepared("UPDATE file_observation SET observed_at=observed_at-120")
            .await
            .unwrap();
    }
    verify(&state, "second", Start).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 1);
    drain(&state).await;
    assert_eq!(count(&state, "media_content").await, 1);
    assert_eq!(count(&state, "observation_content").await, 2);
}

#[tokio::test]
async fn verification_rejects_mutation_and_cancels_during_read() {
    use std::sync::atomic::Ordering;
    let tree = Fixture::new();
    let file = tree.0.join("writing.mkv");
    let mut state = tree.setup().await;
    state.scanner=Scanner::parse(&serde_json::json!([{"id":"shows","path":tree.0,"exclude":["skip"],"hash_mib_per_second":1}]).to_string());
    for action in [Cancel, Pause] {
        fs::write(&file, vec![7; 1024 * 1024]).unwrap();
        age(&file);
        settle(&state).await;
        verify(&state, "shows", Start).await.unwrap();
        let r = root(&state);
        let task = hashing::claim(&state, r).await.unwrap().unwrap();
        let control = async {
            while r.meter.bytes.load(Ordering::Relaxed) == 0 {
                tokio::task::yield_now().await;
            }
            // The worker must not hold the application writer while reading.
            verify(&state, "shows", action).await.unwrap();
            if action == Pause {
                fs::write(&file, vec![9; 1024 * 1024]).unwrap();
            }
        };
        let (outcome, controlled) = tokio::join!(
            hashing::process(&state, r, task),
            tokio::time::timeout(Duration::from_secs(4), control)
        );
        controlled.unwrap();
        outcome.unwrap();
        assert_eq!(count(&state, "media_content").await, 0);
        assert_eq!(count(&state, "observation_content").await, 0);
        if action == Cancel {
            assert_eq!(count(&state, "hash_job").await, 0);
        } else {
            assert_eq!(
                count(
                    &state,
                    "hash_job WHERE state='paused' AND error_code='changed'"
                )
                .await,
                1
            );
        }
    }
}

#[tokio::test]
async fn verification_revalidates_after_waiting_for_a_busy_writer() {
    let tree = Fixture::new();
    let file = tree.0.join("movie.mkv");
    fs::write(&file, b"stable").unwrap();
    age(&file);
    let state = configured(&tree, false).await;
    settle(&state).await;
    verify(&state, "shows", Start).await.unwrap();
    let r = root(&state);
    let task = hashing::claim(&state, r).await.unwrap().unwrap();
    let guard = state.writer.lock().await;
    let replace = async {
        while r.meter.bytes.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        fs::rename(&file, tree.0.join("old")).unwrap();
        fs::write(&file, b"new").unwrap();
        drop(guard);
    };
    let (outcome, changed) = tokio::join!(
        hashing::process(&state, r, task),
        tokio::time::timeout(Duration::from_secs(4), replace)
    );
    changed.unwrap();
    outcome.unwrap();
    assert_eq!(count(&state, "media_content").await, 0);
    assert_eq!(
        count(&state, "hash_job WHERE error_code='changed'").await,
        1
    );
}

#[tokio::test]
async fn library_hardlinks_share_one_read_but_copies_and_downloads_do_not() {
    let library = Fixture::new();
    let downloads = Fixture::new();
    let seed = downloads.0.join("seeding.mkv");
    fs::write(&seed, b"library").unwrap();
    age(&seed);
    fs::hard_link(&seed, library.0.join("one.mkv")).unwrap();
    fs::hard_link(&seed, library.0.join("two.mkv")).unwrap();
    let copy = library.0.join("copy.mkv");
    fs::copy(&seed, &copy).unwrap();
    age(&copy);
    let state = configured(&library, true).await;
    settle(&state).await;
    assert_eq!(count(&state, "media_location").await, 3);
    verify(&state, "shows", Start).await.unwrap();
    let mut reads = 0;
    let r = root(&state);
    while let Some(task) = hashing::claim(&state, r).await.unwrap() {
        reads += 1;
        hashing::process(&state, r, task).await.unwrap();
    }
    // CI can itself run from an untrusted container overlay.
    let shared = i64::from(hashing::links::local(&fs::File::open(&seed).unwrap()));
    assert_eq!(reads, 3 - shared);
    assert_eq!(
        count(&state, "observation_content WHERE method='hardlink'").await,
        shared
    );
    assert_eq!(
        count(&state, "observation_content WHERE method='full-read'").await,
        3 - shared
    );
    assert_eq!(count(&state, "media_content").await, 1);
    assert_eq!(count(&state, "media_digest").await, 1);
    assert_eq!(fs::read(seed).unwrap(), b"library");
    verify(&state, "shows", Force).await.unwrap();
    assert_eq!(count(&state, "hash_job").await, 3);
}

#[tokio::test]
async fn library_notification_only_schedules_opted_in_roots_and_coalesces() {
    let tree = Fixture::new();
    fs::write(tree.0.join("new.mkv"), b"new").unwrap();
    let mut state = tree.setup().await;
    super::super::changes::tautulli(&state, false).await;
    state
        .db
        .execute_unprepared("UPDATE media_change SET due_at=0")
        .await
        .unwrap();
    assert_eq!(store::delay(&state, root(&state)).await.unwrap(), None);
    state.scanner=Scanner::parse(&serde_json::json!([{"id":"shows","path":tree.0,"exclude":["skip"],"on_library_change":true,"hash_mib_per_second":1}]).to_string());
    let r = root(&state);
    super::super::changes::tautulli(&state, false).await;
    state
        .db
        .execute_unprepared("UPDATE media_change SET due_at=0")
        .await
        .unwrap();
    let first = store::claim(&state, r).await.unwrap().unwrap();
    super::super::changes::tautulli(&state, false).await;
    state
        .db
        .execute_unprepared("UPDATE media_change SET due_at=0")
        .await
        .unwrap();
    super::super::changes::tautulli(&state, false).await;
    state
        .db
        .execute_unprepared("UPDATE media_change SET due_at=0")
        .await
        .unwrap();
    execute(&state, r, &first).await.unwrap();
    let followup = store::claim(&state, r).await.unwrap().unwrap();
    execute(&state, r, &followup).await.unwrap();
    assert!(store::claim(&state, r).await.unwrap().is_none());
    assert_eq!(count(&state, "scan_run").await, 2);
    assert_eq!(count(&state, "hash_job").await, 0);
    request(&state, "shows", true).await.unwrap();
    super::super::changes::tautulli(&state, false).await;
    state
        .db
        .execute_unprepared("UPDATE media_change SET due_at=0")
        .await
        .unwrap();
    assert!(store::claim(&state, r).await.unwrap().is_none());
}

#[tokio::test]
async fn hardlink_alias_replaced_by_a_directory_symlink_stays_unverified() {
    let tree = Fixture::new();
    for folder in ["one", "two"] {
        fs::create_dir(tree.0.join(folder)).unwrap();
    }
    let source = tree.0.join("one/video.mkv");
    fs::write(&source, b"linked").unwrap();
    age(&source);
    fs::hard_link(&source, tree.0.join("two/video.mkv")).unwrap();
    let state = configured(&tree, false).await;
    settle(&state).await;
    verify(&state, "shows", Start).await.unwrap();
    let r = root(&state);
    let task = hashing::claim(&state, r).await.unwrap().unwrap();
    let other: Vec<u8> = state
        .db
        .query_one_raw(store::sql(
            "SELECT l.relative_path FROM hash_job h
        JOIN media_location l ON l.id=h.location_id WHERE h.state='queued'",
            [],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap();
    let dir = tree.0.join(if other.starts_with(b"one/") {
        "one"
    } else {
        "two"
    });
    let moved = tree.0.join("moved");
    fs::rename(&dir, &moved).unwrap();
    symlink(&moved, &dir).unwrap();
    hashing::process(&state, r, task).await.unwrap();
    assert_eq!(count(&state, "observation_content").await, 1);
    assert_eq!(count(&state, "hash_job WHERE state='queued'").await, 1);
    drain(&state).await;
    assert_eq!(count(&state, "observation_content").await, 1);
    assert_eq!(
        count(&state, "hash_job WHERE error_code='changed'").await,
        1
    );
}
