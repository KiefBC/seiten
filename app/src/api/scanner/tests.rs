use super::*;
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use std::{fs, os::unix::fs::symlink};
use uuid::Uuid;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(Uuid::new_v4().to_string());
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    async fn setup(&self) -> AppState {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::api::identity::initialize(&db).await.unwrap();
        let mut state = AppState::new(
            leptos::prelude::get_configuration(None)
                .unwrap()
                .leptos_options,
            db,
        );
        state.scanner = Scanner::parse(
            &serde_json::json!([{"id":"shows","path":self.0,"exclude":["skip"]}]).to_string(),
        );
        store::register(&state, root(&state)).await.unwrap();
        state
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn root(state: &AppState) -> &Root {
    &state.scanner.roots().unwrap()[0]
}

async fn count(state: &AppState, table: &str) -> i64 {
    state
        .db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            format!("SELECT count(*) FROM {table}"),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap()
}

async fn scan(state: &AppState) -> RootStatus {
    request(state, "shows", false).await.unwrap();
    let r = root(state);
    let run = store::claim(state, r).await.unwrap().unwrap();
    execute(state, r, &run).await.unwrap();
    status(state).await.unwrap().remove(0)
}

#[tokio::test]
async fn inventory_versions_only_changed_files_and_never_opens_links() {
    let tree = Fixture::new();
    let outside = Fixture::new();
    fs::write(outside.0.join("secret.mkv"), b"other").unwrap();
    let season = tree.0.join("Season 00");
    fs::create_dir(&season).unwrap();
    fs::create_dir(tree.0.join("skip")).unwrap();
    fs::write(tree.0.join("skip/hidden.mkv"), b"skip").unwrap();
    let file = season.join("one.MKV");
    fs::write(&file, b"one").unwrap();
    fs::hard_link(&file, tree.0.join("copy.mkv")).unwrap();
    fs::write(season.join("one.ass"), b"subtitle").unwrap();
    fs::write(season.join("two.mp4.part"), b"downloading").unwrap();
    symlink(&outside.0, season.join("loop")).unwrap();
    symlink(&file, tree.0.join("fake.mkv")).unwrap();
    let state = tree.setup().await;
    let first = scan(&state).await;
    assert_eq!((first.videos, first.subtitles, first.pending), (2, 1, 3));
    assert_eq!(first.bytes, 6);
    assert!(first.last_success.is_some());
    scan(&state).await;
    assert_eq!(count(&state, "file_observation").await, 3);
    let replacement = season.join("replacement");
    fs::write(&replacement, b"new").unwrap();
    fs::rename(&replacement, season.join("one.ass")).unwrap();
    scan(&state).await;
    assert_eq!(count(&state, "file_observation").await, 4);
    assert_eq!(count(&state, "scan_stage").await, 0);
    assert_eq!(count(&state, "story_episode").await, 0);
    assert_eq!(fs::read(file).unwrap(), b"one");
    assert!(!serde_json::to_string(&status(&state).await.unwrap())
        .unwrap()
        .contains("one.MKV"));
}

#[tokio::test]
async fn disconnected_empty_and_replaced_roots_keep_last_success() {
    let tree = Fixture::new();
    fs::write(tree.0.join("one.mkv"), b"one").unwrap();
    let state = tree.setup().await;
    let first = scan(&state).await;
    fs::remove_file(tree.0.join("one.mkv")).unwrap();
    let empty = scan(&state).await;
    assert_eq!((empty.state.as_str(), empty.videos), ("held", 1));
    let saved = tree.0.with_extension("saved");
    fs::rename(&tree.0, &saved).unwrap();
    let offline = scan(&state).await;
    assert_eq!(
        (offline.state.as_str(), offline.last_success),
        ("offline", first.last_success)
    );
    fs::create_dir(&tree.0).unwrap();
    fs::write(tree.0.join("other.mp4"), b"two").unwrap();
    let replaced = scan(&state).await;
    assert_eq!((replaced.state.as_str(), replaced.videos), ("held", 1));
    fs::remove_dir(saved).unwrap();
    assert_eq!(count(&state, "file_observation").await, 1);
}

#[tokio::test]
async fn repeated_requests_coalesce_and_interrupted_work_recovers() {
    let tree = Fixture::new();
    let state = tree.setup().await;
    let r = root(&state);
    assert!(request(&state, "../outside", false).await.is_err());
    request(&state, "shows", false).await.unwrap();
    request(&state, "shows", false).await.unwrap();
    let old = store::claim(&state, r).await.unwrap().unwrap();
    assert!(store::claim(&state, r).await.unwrap().is_none());
    store::register(&state, r).await.unwrap();
    let new = store::claim(&state, r).await.unwrap().unwrap();
    assert_ne!(old, new);
    request(&state, "shows", true).await.unwrap();
    fs::write(tree.0.join("file.mkv"), b"file").unwrap();
    execute(&state, r, &new).await.unwrap();
    assert_eq!(count(&state, "media_location").await, 0);
    assert_eq!(count(&state, "media_job").await, 1);
    assert_eq!(scan(&state).await.videos, 1);
}

#[test]
fn invalid_or_ambiguous_configuration_disables_scans() {
    assert!(Scanner::parse("").roots().unwrap().is_empty());
    for input in [
        r#"[{"id":"bad","path":"relative"}]"#,
        r#"[{"id":"bad","path":"/"}]"#,
        r#"[{"id":"bad","path":"/a/../b"}]"#,
        r#"[{"id":"a","path":"/a"},{"id":"b","path":"/a/sub"}]"#,
        r#"[{"id":"a","path":"/a"},{"id":"a","path":"/b"}]"#,
        r#"[{"id":"a","path":"/a","interval_minutes":0}]"#,
        r#"[{"id":"a","path":"/a","unknown":true}]"#,
    ] {
        assert!(Scanner::parse(input).roots().is_err());
    }
}

#[tokio::test]
async fn fast_rescan_keeps_settle_check_and_zero_length_stays_pending() {
    let tree = Fixture::new();
    let state = tree.setup().await;
    let file = tree.0.join("one.mkv");
    fs::write(&file, b"one").unwrap();
    fs::File::open(file)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
        .unwrap();
    fs::write(tree.0.join("incomplete.mkv"), b"").unwrap();
    assert_eq!(scan(&state).await.pending, 2);
    let second = scan(&state).await;
    assert!(
        second.due_at.is_some(),
        "an early manual rescan cannot suppress the settling check"
    );
    state
        .db
        .execute_unprepared("UPDATE file_observation SET observed_at=observed_at-120")
        .await
        .unwrap();
    let settled = scan(&state).await;
    assert_eq!(settled.pending, 1);
    assert_eq!(settled.due_at, None);
    assert_eq!(count(&state, "file_observation").await, 2);
}

#[tokio::test]
async fn absence_is_reversible_and_mass_disappearance_never_publishes() {
    let tree = Fixture::new();
    let state = tree.setup().await;
    for i in 0..10 {
        fs::write(tree.0.join(format!("{i}.mkv")), b"one").unwrap();
    }
    assert_eq!(scan(&state).await.videos, 10);
    let first = tree.0.join("0.mkv");
    fs::remove_file(&first).unwrap();
    assert_eq!(scan(&state).await.suspect, 1);
    assert_eq!(scan(&state).await.missing, 0);
    state
        .db
        .execute_unprepared("UPDATE media_location SET absent_since=absent_since-3601")
        .await
        .unwrap();
    assert_eq!(scan(&state).await.missing, 1);
    fs::write(first, b"two").unwrap();
    let restored = scan(&state).await;
    assert_eq!((restored.videos, restored.missing), (10, 0));
    for i in 0..4 {
        fs::remove_file(tree.0.join(format!("{i}.mkv"))).unwrap();
    }
    let held = scan(&state).await;
    assert_eq!(
        (held.videos, held.suspect, held.state.as_str()),
        (10, 0, "held")
    );
}

#[tokio::test]
async fn partial_walk_discards_staging_and_never_repoints_an_existing_root() {
    let tree = Fixture::new();
    let mut state = tree.setup().await;
    fs::write(tree.0.join("one.mkv"), b"one").unwrap();
    let first = scan(&state).await;
    request(&state, "shows", false).await.unwrap();
    let r = root(&state);
    let run = store::claim(&state, r).await.unwrap().unwrap();
    let staged = Entry {
        path: b"two.mkv".to_vec(),
        kind: "video",
        size: 123,
        file_key: "a".into(),
        modified: 0,
        changed: 0,
    };
    store::stage(&state, &run, vec![staged]).await.unwrap();
    store::finish(&state, r, &run, Err("partial"))
        .await
        .unwrap();
    let partial = status(&state).await.unwrap().remove(0);
    assert!(partial.due_at.is_some());
    assert_eq!(partial.last_success, first.last_success);
    assert_eq!(count(&state, "scan_stage").await, 0);
    assert_eq!(count(&state, "media_location").await, 1);
    let other = Fixture::new();
    state.scanner = Scanner::parse(&serde_json::json!([{"id":"shows","path":other.0}]).to_string());
    store::register(&state, root(&state)).await.unwrap();
    assert_eq!(status(&state).await.unwrap()[0].state, "reconfigured");
    assert!(store::delay(&state, root(&state)).await.unwrap().is_none());
}

#[tokio::test]
async fn periodic_schedule_can_be_enabled_and_disabled_on_existing_roots() {
    let tree = Fixture::new();
    let mut state = tree.setup().await;
    assert_eq!(store::delay(&state, root(&state)).await.unwrap(), None);
    let prior = state.scanner.clone();
    state.scanner = Scanner::parse(
        &serde_json::json!([{"id":"shows","path":tree.0,"exclude":["skip"],"interval_minutes":30}])
            .to_string(),
    );
    store::register(&state, root(&state)).await.unwrap();
    assert_eq!(store::delay(&state, root(&state)).await.unwrap(), Some(0));
    state.scanner = prior;
    store::register(&state, root(&state)).await.unwrap();
    assert_eq!(store::delay(&state, root(&state)).await.unwrap(), None);
}

#[tokio::test]
async fn settle_deadline_includes_fractional_modification_time() {
    let tree = Fixture::new();
    let state = tree.setup().await;
    fs::write(tree.0.join("one.mkv"), b"one").unwrap();
    scan(&state).await;
    // The filesystem reports nanoseconds and scheduler timestamps are seconds.
    // At second 160 the observed version is still half a second too young.
    state
        .db
        .execute_unprepared(
            "UPDATE file_observation SET observed_at=100,modified_ns=100500000000;
        UPDATE media_root SET last_success=160;",
        )
        .await
        .unwrap();
    store::register(&state, root(&state)).await.unwrap();
    assert_eq!(status(&state).await.unwrap()[0].due_at, Some(161));
}

#[tokio::test]
async fn byte_paths_are_preserved_and_identical_size_replacements_advance_generation() {
    use std::os::unix::ffi::OsStrExt;
    let tree = Fixture::new();
    let state = tree.setup().await;
    // APFS rejects invalid UTF-8 before a file can even be created.
    let names: [&[u8]; 2] = if cfg!(target_vendor = "apple") {
        ["第一.mkv".as_bytes(), "第二.mkv".as_bytes()]
    } else {
        [b"test-\xff.mkv", b"test-\xfe.mkv"]
    };
    let [one, two] = names.map(|n| tree.0.join(std::ffi::OsStr::from_bytes(n)));
    fs::write(&one, b"abc").unwrap();
    fs::write(two, b"abc").unwrap();
    let original = fs::metadata(&one).unwrap().modified().unwrap();
    assert_eq!(scan(&state).await.videos, 2);
    let replacement = tree.0.join("replacement");
    fs::write(&replacement, b"def").unwrap();
    fs::File::open(&replacement)
        .unwrap()
        .set_modified(original)
        .unwrap();
    fs::rename(replacement, &one).unwrap();
    assert_eq!(scan(&state).await.videos, 2);
    assert_eq!(count(&state, "file_observation").await, 3);
}

fn age(path: &std::path::Path) {
    fs::File::open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
        .unwrap();
}

async fn settle(state: &AppState) {
    scan(state).await;
    state
        .db
        .execute_unprepared("UPDATE file_observation SET observed_at=observed_at-120")
        .await
        .unwrap();
    scan(state).await;
}

#[tokio::test]
async fn probing_is_opt_in_and_sidecars_are_local_candidates() {
    let tree = Fixture::new();
    for name in [
        "ep.mkv",
        "ep.mp4",
        "ep.eng.forced.srt",
        "ep2.ass",
        "ep.02.mp4",
        "ep.02.jpn.ass",
    ] {
        let path = tree.0.join(name);
        fs::write(&path, b"x").unwrap();
        age(&path);
    }
    let state = tree.setup().await;
    settle(&state).await;
    assert_eq!(count(&state, "media_probe").await, 0);
    assert_eq!(
        count(
            &state,
            "sidecar_link WHERE ambiguous=1 AND forced_hint=1 AND language_hint='eng'"
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &state,
            "sidecar_link WHERE ambiguous=0 AND language_hint='jpn'"
        )
        .await,
        1
    );
    assert_eq!(count(&state, "sidecar_link").await, 3);
}

async fn enabled(tree: &Fixture) -> AppState {
    let mut state = tree.setup().await;
    state.scanner = Scanner::parse(
        &serde_json::json!([{"id":"shows","path":tree.0,"exclude":["skip"],"probe":true}])
            .to_string(),
    );
    state
}

#[tokio::test]
async fn probe_queue_resumes_and_rejects_a_swapped_path() {
    let tree = Fixture::new();
    let file = tree.0.join("one.mkv");
    fs::write(&file, b"video").unwrap();
    age(&file);
    let state = enabled(&tree).await;
    scan(&state).await;
    assert_eq!(count(&state, "media_probe").await, 0);
    settle(&state).await;
    assert_eq!(count(&state, "media_probe WHERE status='queued'").await, 1);
    let root = root(&state);
    store::register(&state, root).await.unwrap();
    let job = probe::next(&state, root).await.unwrap().unwrap();
    let handle = walk::input(root, &job).unwrap();
    fs::rename(&file, tree.0.join("old")).unwrap();
    symlink(tree.0.join("old"), &file).unwrap();
    assert!(walk::input(root, &job).is_err());
    assert!(walk::validate(root, &job, &handle).is_err());
    probe::process(&state, root, job).await.unwrap();
    assert_eq!(
        count(&state, "media_probe WHERE error_code='changed'").await,
        1
    );
    assert_eq!(count(&state, "media_stream").await, 0);
    assert_eq!(status(&state).await.unwrap()[0].videos, 1);
}

#[tokio::test]
async fn probe_reads_real_streams_once_and_preserves_unknowns() {
    let tree = Fixture::new();
    let video = tree.0.join("private.mkv");
    let sub = tree.0.join("private.eng.forced.srt");
    fs::write(&sub, "1\n00:00:00,000 --> 00:00:00,150\nText\n").unwrap();
    let result = std::process::Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=64x48:d=0.2",
            "-f",
            "lavfi",
            "-i",
            "anullsrc",
            "-i",
        ])
        .arg(&sub)
        .args([
            "-t",
            "0.2",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "1:a",
            "-map",
            "2:s",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-c:s",
            "srt",
            "-metadata:s:a:0",
            "language=jpn",
            "-metadata:s:a:1",
            "language=eng",
            "-metadata:s:a:1",
            "title=Commentary /private/hidden",
            "-metadata:s:s:0",
            "title=Signs and songs",
            "-disposition:a:0",
            "default",
            "-disposition:s:0",
            "forced",
        ])
        .arg(&video)
        .status()
        .unwrap();
    assert!(result.success());
    age(&video);
    age(&sub);
    let state = enabled(&tree).await;
    settle(&state).await;
    let root = root(&state);
    let job = probe::next(&state, root).await.unwrap().unwrap();
    state
        .db
        .execute_unprepared(
            "CREATE TRIGGER fail_probe BEFORE INSERT ON media_stream WHEN NEW.stream_index=2
        BEGIN SELECT RAISE(ABORT,'simulated failure'); END;",
        )
        .await
        .unwrap();
    assert!(probe::process(&state, root, job).await.is_err());
    assert_eq!(count(&state, "media_stream").await, 0);
    assert_eq!(count(&state, "media_probe WHERE status='queued'").await, 1);
    state
        .db
        .execute_unprepared("DROP TRIGGER fail_probe")
        .await
        .unwrap();
    store::register(&state, root).await.unwrap();
    let job = probe::next(&state, root).await.unwrap().unwrap();
    probe::process(&state, root, job).await.unwrap();
    assert_eq!(
        count(
            &state,
            "media_probe WHERE status='ready' AND duration_ms>0 AND tool_version IS NOT NULL"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &state,
            "media_stream WHERE width=64 AND height=48 AND hdr_metadata IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &state,
            "media_stream WHERE language_tag='jpn' AND language='ja' AND is_default=1"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &state,
            "media_stream WHERE language='en' AND title_hint='commentary'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &state,
            "media_stream WHERE forced=1 AND title_hint='signs/songs'"
        )
        .await,
        1
    );
    assert_eq!(count(&state, "sidecar_link").await, 1);
    scan(&state).await;
    assert!(probe::next(&state, root).await.unwrap().is_none());
    fs::write(&sub, b"new").unwrap();
    scan(&state).await;
    assert_eq!(count(&state, "sidecar_link").await, 0);
    assert!(probe::next(&state, root).await.unwrap().is_none());
    fs::write(&video, b"malformed").unwrap();
    age(&video);
    settle(&state).await;
    let job = probe::next(&state, root).await.unwrap().unwrap();
    probe::process(&state, root, job).await.unwrap();
    assert_eq!(
        count(&state, "media_probe WHERE generation=2 AND status='failed'").await,
        1
    );
    assert_eq!(count(&state, "media_stream WHERE generation=1").await, 4);
}

#[tokio::test]
async fn paused_jobs_are_fenced_and_external_playlists_never_connect() {
    let tree = Fixture::new();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let file = tree.0.join("list.mp4");
    fs::write(
        &file,
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\nhttp://{}/sample.ts\n#EXT-X-ENDLIST\n",
            listener.local_addr().unwrap()
        ),
    )
    .unwrap();
    age(&file);
    let state = enabled(&tree).await;
    settle(&state).await;
    let root = root(&state);
    let stale = probe::next(&state, root).await.unwrap().unwrap();
    request(&state, "shows", true).await.unwrap();
    assert!(probe::next(&state, root).await.unwrap().is_none());
    probe::process(&state, root, stale).await.unwrap();
    assert_eq!(count(&state, "media_probe WHERE status='queued'").await, 1);
    scan(&state).await;
    let job = probe::next(&state, root).await.unwrap().unwrap();
    probe::process(&state, root, job).await.unwrap();
    assert_eq!(
        count(&state, "media_probe WHERE error_code='unsupported'").await,
        1
    );
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    assert_eq!(scan(&state).await.probe_errors, 1);
    assert!(probe::next(&state, root).await.unwrap().is_none());
    retry(&state, "shows").await.unwrap();
    assert!(probe::next(&state, root).await.unwrap().is_some());
}

#[tokio::test]
async fn probes_handle_legacy_and_mp4_and_reject_parent_swaps() {
    let tree = Fixture::new();
    let dir = tree.0.join("season");
    fs::create_dir(&dir).unwrap();
    for name in ["movie.mp4", "legacy.avi"] {
        let path = dir.join(name);
        assert!(std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=s=96x64:d=0.2",
                "-c:v",
                "mpeg4"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        age(&path);
    }
    let state = enabled(&tree).await;
    settle(&state).await;
    let root = root(&state);
    let job = probe::next(&state, root).await.unwrap().unwrap();
    let original = tree.0.join("original");
    fs::rename(&dir, &original).unwrap();
    symlink(&original, &dir).unwrap();
    assert!(walk::input(root, &job).is_err());
    fs::remove_file(&dir).unwrap();
    fs::rename(&original, &dir).unwrap();
    for _ in 0..2 {
        let job = probe::next(&state, root).await.unwrap().unwrap();
        probe::process(&state, root, job).await.unwrap();
    }
    let page = details(&state, "shows", 0).await.unwrap();
    assert_eq!(page.len(), 2);
    assert!(page.iter().all(|item| item.tracks.len() == 1
        && item.tracks[0].width == Some(96)
        && item.tracks[0].language.is_none()));
    assert!(details(&state, "shows", 1).await.unwrap().is_empty());
    assert!(details(&state, "not-a-root", 0).await.is_err());
    let serialized = serde_json::to_string(&page).unwrap();
    assert!(!serialized.contains("season") && !serialized.contains("movie.mp4"));
}

#[tokio::test]
async fn v7_upgrade_associates_settled_sidecars_without_opening_media() {
    let tree = Fixture::new();
    for name in ["one.mkv", "one.en.srt"] {
        let file = tree.0.join(name);
        fs::write(&file, b"old").unwrap();
        age(&file);
    }
    let state = tree.setup().await;
    settle(&state).await;
    crate::api::identity::drop_evidence(&state.db).await;
    state
        .db
        .execute_unprepared(
            concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE hash_job; DROP TABLE observation_content; DROP TABLE media_digest; DROP TABLE media_content;
        DROP TABLE media_stream; DROP TABLE media_probe; DROP TABLE sidecar_link;
        DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>7;"),
        )
        .await
        .unwrap();
    fs::remove_file(tree.0.join("one.mkv")).unwrap();
    crate::api::identity::initialize(&state.db).await.unwrap();
    assert_eq!(
        count(&state, "sidecar_link WHERE language_hint='en'").await,
        1
    );
    assert_eq!(count(&state, "media_probe").await, 0);
}

mod bytes;
mod changes;
mod evidence;
mod scale;
mod verification;

#[tokio::test]
async fn publication_preserves_unrelated_sidecars_and_probe_jobs() {
    let tree = Fixture::new();
    let state = enabled(&tree).await;
    fs::create_dir(tree.0.join("same.name")).unwrap();
    for name in [
        "ep.mkv",
        "ep.eng.forced.ass",
        "ep.eng.mp4",
        "same.name/ep.mkv",
        "same.name/ep.eng.ass",
        "ep2.mkv",
        "ep2.en.srt",
    ] {
        let file = tree.0.join(name);
        fs::write(&file, b"original").unwrap();
        age(&file);
    }
    settle(&state).await;
    assert_eq!(count(&state, "sidecar_link WHERE ambiguous=1").await, 2);
    // Fail even on a redundant delete/reinsert or an ignored insert.
    state.db.execute_unprepared("CREATE TRIGGER untouched_sub BEFORE DELETE ON sidecar_link
        WHEN OLD.video_id IN (SELECT id FROM media_location WHERE CAST(relative_path AS TEXT) IN ('same.name/ep.mkv','ep2.mkv'))
        BEGIN SELECT RAISE(ABORT,'unrelated subtitle'); END;
        CREATE TRIGGER untouched_probe BEFORE INSERT ON media_probe
        WHEN NEW.location_id IN (SELECT id FROM media_location WHERE CAST(relative_path AS TEXT) IN ('same.name/ep.mkv','ep2.mkv'))
        BEGIN SELECT RAISE(ABORT,'unrelated probe'); END;").await.unwrap();
    let file = tree.0.join("ep.eng.mp4");
    fs::write(&file, b"upgrade").unwrap();
    age(&file);
    assert_eq!(scan(&state).await.pending, 1);
    assert_eq!(count(&state, "sidecar_link WHERE ambiguous=0").await, 3);
    assert_eq!(count(&state, "media_probe").await, 3);
    settle(&state).await;
    assert_eq!(count(&state, "sidecar_link WHERE ambiguous=1").await, 2);
    assert_eq!(count(&state, "media_probe").await, 4);
    fs::remove_file(tree.0.join("ep.eng.forced.ass")).unwrap();
    assert_eq!(scan(&state).await.suspect, 1);
    assert_eq!(count(&state, "sidecar_link").await, 2);
}

#[tokio::test]
async fn targeted_links_match_a_rebuild_with_dotted_directories_and_literal_wildcards() {
    let tree = Fixture::new();
    let state = tree.setup().await;
    fs::create_dir(tree.0.join("a.extras")).unwrap();
    for name in [
        "a.mkv",
        "a.en.ass",
        "a.extras/a.mkv",
        "a.extras/a.en.ass",
        "%_い.v1.mkv",
        "%_い.v1.ja.srt",
    ] {
        let file = tree.0.join(name);
        fs::write(&file, b"test").unwrap();
        age(&file);
    }
    settle(&state).await;
    assert_eq!(count(&state, "sidecar_link").await, 3);
    fs::remove_file(tree.0.join("%_い.v1.mkv")).unwrap();
    let new = tree.0.join("a.mp4");
    fs::write(&new, b"test").unwrap();
    age(&new);
    settle(&state).await;
    assert_eq!(count(&state, "sidecar_link WHERE ambiguous=1").await, 2);
    state
        .db
        .execute_unprepared("CREATE TABLE expected AS SELECT * FROM sidecar_link")
        .await
        .unwrap();
    use sea_orm::TransactionTrait;
    let tx = state.db.begin().await.unwrap();
    sidecar::reconcile(&tx, "shows").await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        count(
            &state,
            "(SELECT * FROM expected EXCEPT SELECT * FROM sidecar_link)"
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &state,
            "(SELECT * FROM sidecar_link EXCEPT SELECT * FROM expected)"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn failed_delta_rolls_back_all_batches_and_queue_changes() {
    let tree = Fixture::new();
    let state = enabled(&tree).await;
    for n in 0..405 {
        let file = tree.0.join(format!("{n}.mkv"));
        fs::write(&file, b"first").unwrap();
        age(&file);
    }
    settle(&state).await;
    for n in 0..405 {
        fs::write(tree.0.join(format!("{n}.mkv")), b"upgrade").unwrap();
    }
    state
        .db
        .execute_unprepared(
            "CREATE TRIGGER abort_publish BEFORE UPDATE OF last_success ON media_root
        BEGIN SELECT RAISE(ABORT,'injected failure'); END;",
        )
        .await
        .unwrap();
    request(&state, "shows", false).await.unwrap();
    let r = root(&state);
    let run = store::claim(&state, r).await.unwrap().unwrap();
    assert!(execute(&state, r, &run).await.is_err());
    store::finish(&state, r, &run, Err("failed")).await.unwrap();
    assert_eq!(count(&state, "file_observation").await, 405);
    assert_eq!(
        count(
            &state,
            "media_location WHERE generation=1 AND presence='present'"
        )
        .await,
        405
    );
    assert_eq!(
        count(&state, "media_probe WHERE status='queued'").await,
        405
    );
    assert_eq!(count(&state, "scan_stage").await, 0);
    state
        .db
        .execute_unprepared("DROP TRIGGER abort_publish")
        .await
        .unwrap();
    assert_eq!(scan(&state).await.pending, 405);
    assert_eq!(count(&state, "media_probe").await, 0);
}

#[tokio::test]
async fn changed_observations_retire_stale_jobs_even_when_probing_is_switched_off() {
    let tree = Fixture::new();
    let mut state = enabled(&tree).await;
    for name in ["upgrade.mkv", "keep.mkv", "absent.mkv", "conflict.mkv"] {
        let file = tree.0.join(name);
        fs::write(&file, b"original").unwrap();
        age(&file);
    }
    settle(&state).await;
    state.scanner = Scanner::parse(&serde_json::json!([{"id":"shows","path":tree.0,"exclude":["skip"],"hash_mib_per_second":64}]).to_string());
    store::register(&state, root(&state)).await.unwrap();
    verify(&state, "shows", crate::HashAction::Start)
        .await
        .unwrap();
    state
        .db
        .execute_unprepared(
            "UPDATE hash_job SET state='conflict' WHERE location_id IN
        (SELECT id FROM media_location WHERE CAST(relative_path AS TEXT)='conflict.mkv')",
        )
        .await
        .unwrap();
    fs::write(tree.0.join("upgrade.mkv"), b"upgrade").unwrap();
    fs::write(tree.0.join("conflict.mkv"), b"upgrade").unwrap();
    fs::remove_file(tree.0.join("absent.mkv")).unwrap();
    assert_eq!(scan(&state).await.suspect, 1);
    assert_eq!(count(&state, "hash_job WHERE state='queued'").await, 1);
    assert_eq!(count(&state, "hash_job WHERE state='conflict'").await, 1);
    assert_eq!(count(&state, "media_probe WHERE status='queued'").await, 1);
}
