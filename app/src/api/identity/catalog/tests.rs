use super::*;
use sea_orm::{Database, TransactionTrait};
use serde_json::json;

fn item(v: serde_json::Value) -> Item {
    serde_json::from_value(v).unwrap()
}

#[test]
fn export_guard_tracks_explicit_editions_without_churning_legacy_digests() {
    let mut show = item(json!({"ratingKey":"11","title":"Example","year":2002}));
    let mut episodes = [item(
        json!({"ratingKey":"42","title":"Pilot","parentIndex":1,"index":1}),
    )];
    let previous = fingerprint(&json!(["Example",2002,{"42":["Pilot",1,1,null]},[]]));
    assert_eq!(Capture::new("2", &show, &episodes).digest, previous);
    show.edition_title = Some("Extended".into());
    assert!(!Capture::new("2", &show, &episodes).standard);
    let changed = Capture::new("2", &show, &episodes).digest;
    assert_ne!(changed, previous);
    show.edition_title = None;
    episodes[0].edition_title = Some("Extended".into());
    assert!(!Capture::new("2", &show, &episodes).standard);
    let episode_change = Capture::new("2", &show, &episodes).digest;
    assert_ne!(episode_change, previous);
    assert_ne!(episode_change, changed);
    assert!(!serde_json::to_string(&episodes)
        .unwrap()
        .contains("Extended"));
}

#[tokio::test]
async fn guid_history_is_scoped_repeatable_and_retains_missing_evidence() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    super::super::initialize(&db).await.unwrap();
    let tx = db.begin().await.unwrap();
    tx.execute_unprepared("INSERT INTO source_entry(id,provider,instance,library,external_key,title,edition_year)
 VALUES ('e','plex','m','l','11','Batman',1992),('other','plex','other','l','11','Batman',1992),('moved','plex','m','l2','11','Batman',1992);
 INSERT INTO source_revision(id,entry_id,digest) VALUES('r','e','v');
 INSERT INTO source_episode(id,entry_id,key_kind,source_key,revision_id,title) VALUES('s','e','rating_key','42','r','Pilot')").await.unwrap();
    let show = item(
        json!({"ratingKey":"11","title":"Batman","year":1992,"Guid":[{"id":"tvdb://76168"},{"id":"imdb://tt0103359"},{"id":"https://private.invalid/path"}]}),
    );
    let ep = item(
        json!({"ratingKey":"42","title":"Pilot","index":3,"parentIndex":1,"Guid":[{"id":"tmdb://4321"},{"id":"tvdb://534"},{"id":"tvdb://534"},{"id":"tvdb://10?key=secret"}]}),
    );
    let a = Capture::new("l", &show, &[ep]);
    a.save(&tx, "m").await.unwrap();
    a.save(&tx, "m").await.unwrap();
    let count = async |s: &str| {
        tx.query_one_raw(sql(s, []))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index::<i64>(0)
            .unwrap()
    };
    assert_eq!(count("SELECT count(*) FROM plex_guid").await, 4);
    assert_eq!(
        count("SELECT count(*) FROM provider_snapshot WHERE entry_id='e'").await,
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM plex_guid WHERE source_episode_id='s'").await,
        2
    );
    assert_eq!(count("SELECT count(*) FROM provider_head").await, 1);
    let no_ids = item(json!({"ratingKey":"11","title":"Batman","year":1992}));
    Capture::new("l", &no_ids, &[])
        .save(&tx, "other")
        .await
        .unwrap();
    Capture::new("l2", &no_ids, &[])
        .save(&tx, "m")
        .await
        .unwrap();
    Capture::new("l", &no_ids, &[])
        .save(&tx, "m")
        .await
        .unwrap();
    assert_eq!(count("SELECT count(*) FROM provider_head").await, 3);
    assert_eq!(count("SELECT count(*) FROM provider_snapshot").await, 4);
    assert_eq!(
        count(
            "SELECT count(*) FROM plex_guid g JOIN provider_head h ON g.snapshot_id=h.snapshot_id"
        )
        .await,
        0
    );
    assert_eq!(count("SELECT count(*) FROM plex_guid").await, 4);
}

#[test]
fn only_authoritative_changes_resolve_and_cycles_are_held() {
    let mut changes = Changes::default();
    assert_eq!(changes.resolve("series", "361140"), Ok(None));
    changes.add("series", "361140", Some("400000")).unwrap();
    changes.add("series", "400000", Some("473467")).unwrap();
    assert_eq!(
        changes.resolve("series", "361140"),
        Ok(Some("473467".to_owned()))
    );
    assert_eq!(changes.resolve("episodes", "361140"), Ok(None));
    changes.add("series", "473467", Some("361140")).unwrap();
    assert_eq!(changes.resolve("series", "361140"), Err(Failure::Conflict));
    changes.add("episodes", "55", None).unwrap();
    assert_eq!(changes.resolve("episodes", "55"), Err(Failure::Deleted));
}

use super::compare::Episode;
use serde_json::Value;
use std::collections::VecDeque;

struct Fake(VecDeque<(&'static str, Result<Value, Failure>)>);
impl Transport for Fake {
    async fn get(&mut self, _: Provider, path: &str) -> Result<Value, Failure> {
        let (expected, body) = self.0.pop_front().expect("unexpected network request");
        assert_eq!(path, expected);
        body
    }
}
fn batman() -> Series {
    let mut s = Series {
        year: Some(1992),
        ..Default::default()
    };
    s.ids.insert(("tvdb".into(), "76168".into()));
    for (n, title, date) in [
        (1, "The Cat and the Claw", "1992-09-05"),
        (3, "Heart of Ice", "1992-09-07"),
    ] {
        s.items.insert(
            n.to_string(),
            Episode {
                title: title.into(),
                date: date.parse().ok(),
                position: Some((1, n)),
                ..Default::default()
            },
        );
    }
    s
}
fn maze() -> Fake {
    Fake(VecDeque::from([
        ("/lookup/shows?thetvdb=76168", Ok(json!({"id":757}))),
        (
            "/shows/757",
            Ok(json!({"id":757,"premiered":"1992-09-05","externals":{"thetvdb":76168}})),
        ),
        (
            "/shows/757/episodes?specials=1",
            Ok(json!([
             {"id":66782,"type":"regular","season":1,"number":1,"name":"The Cat and the Claw","airdate":"1992-09-05"},
             {"id":66783,"type":"regular","season":1,"number":2,"name":"On Leather Wings","airdate":"1992-09-06"},
             {"id":66784,"type":"regular","season":1,"number":3,"name":"Heart of Ice","airdate":"1992-09-07"},
             {"id":456,"type":"significant_special","season":1,"number":null}
            ])),
        ),
    ]))
}
#[tokio::test]
async fn unseen_batman_keeps_gaps_and_cannot_resolve_a_remake_or_split_by_title() {
    let mut s = batman();
    let list = remote::lookup(&mut maze(), Provider::Maze, &s, &Changes::default())
        .await
        .unwrap();
    let compare = |s: &Series| {
        s.compare(Provider::Maze, &list, &Changes::default())
            .references
    };
    let refs = compare(&s);
    assert_eq!(
        refs.iter()
            .map(|r| r.external.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["66782", "66784"]
    );
    assert!(refs.iter().all(|r| r.basis == "title and position"));
    s.year = Some(2004);
    assert!(compare(&s).iter().all(|r| r.basis == "ambiguous"));
    s.year = Some(1992);
    let ep = s.items.get_mut("3").unwrap();
    ep.title = "氷の心".into();
    assert_eq!(compare(&s)[1].basis, "insufficient evidence");
    s.items
        .get_mut("3")
        .unwrap()
        .ids
        .insert(("tvmaze".into(), "66784".into()));
    assert_eq!(compare(&s)[1].basis, "identifier and position");
    s.items.get_mut("3").unwrap().position = Some((1, 2));
    assert_eq!(compare(&s)[1].basis, "order conflict");
    s.items.get_mut("3").unwrap().position = Some((1, 1));
    assert!(compare(&s).iter().all(|r| r.basis == "ambiguous"));
    s.items.get_mut("3").unwrap().position = Some((0, 3));
    assert_eq!(compare(&s)[1].basis, "order conflict");
    s.items.get_mut("3").unwrap().blocked = true;
    assert_eq!(compare(&s)[1].basis, "ambiguous");
}

fn tvpage(number: i32, id: u64, next: Value) -> Value {
    json!({"status":"success","data":{"series":{"id":76168,"year":"1992"},"episodes":[{"id":id,"seasonNumber":1,"number":number,"seriesId":76168,"aired":"1992-09-05","name":"Pilot"}]},"links":{"next":next,"total_items":2}})
}
#[tokio::test]
async fn paged_order_rejects_truncation_repeated_positions_ids_empty_pages_and_loops() {
    let check = async |a: Value, b: Result<Value, Failure>| {
        let mut api = Fake(VecDeque::from([
            ("/series/76168/episodes/official?page=0", Ok(a)),
            ("/series/76168/episodes/official?page=1", b),
        ]));
        remote::lookup(&mut api, Provider::Tvdb, &batman(), &Changes::default())
            .await
            .map(|r| r.episodes.len())
    };
    let one = tvpage(
        1,
        5,
        json!("https://api4.thetvdb.com/v4/series/76168/episodes/official?page=1"),
    );
    assert_eq!(
        check(one.clone(), Ok(tvpage(2, 6, Value::Null))).await,
        Ok(2)
    );
    for (n, id) in [(1, 6), (2, 5)] {
        assert_eq!(
            check(one.clone(), Ok(tvpage(n, id, Value::Null))).await,
            Err(Failure::Conflict)
        );
    }
    assert_eq!(
        check(tvpage(1, 5, Value::Null), Err(Failure::Offline)).await,
        Err(Failure::Partial)
    );
    assert_eq!(
        check(
            tvpage(
                1,
                5,
                json!("https://api4.thetvdb.com/v4/series/76168/episodes/official?page=0")
            ),
            Err(Failure::Offline)
        )
        .await,
        Err(Failure::Partial)
    );
    let mut empty = one.clone();
    empty["data"]["episodes"] = json!([]);
    assert_eq!(
        check(empty, Err(Failure::Offline)).await,
        Err(Failure::Unsupported)
    );
    for error in [
        Failure::Offline,
        Failure::Throttled,
        Failure::Auth,
        Failure::Missing,
    ] {
        assert_eq!(check(one.clone(), Err(error)).await, Err(error));
    }
}
#[tokio::test]
async fn tvdb_deletes_require_typed_events_and_never_follow_cross_kind_merges() {
    let changes = async |kind: &str, method: i32| {
        let mut api = Fake(VecDeque::from([
            (
                "/updates?since=100&type=series&action=delete&page=0",
                Ok(
                    json!({"status":"success","data":[{"recordId":361140,"mergeToType":kind,"mergeToId":473467,"entityType":"series","methodInt":method,"timeStamp":101}],"links":{"next":null}}),
                ),
            ),
            (
                "/updates?since=100&type=episodes&action=delete&page=0",
                Ok(
                    json!({"status":"success","data":[{"recordId":456,"entityType":"episodes","methodInt":3,"timeStamp":102},{"recordId":457,"entityType":"episodes","methodInt":3,"timeStamp":102,"mergeToType":"episode","mergeToId":458}],"links":{"next":null}}),
                ),
            ),
        ]));
        remote::updates(&mut api, 100).await
    };
    let events = changes("series", 3).await.unwrap();
    assert_eq!(events[0].to.as_deref(), Some("473467"));
    assert!(events[1].to.is_none());
    assert_eq!(events[2].to.as_deref(), Some("458"));
    let cross = changes("movie", 3).await.unwrap();
    assert!(cross[0].to.is_none());
    assert_eq!(cross[2].to.as_deref(), Some("458"));
    assert!(changes("series", 2).await.is_err());
}
#[tokio::test]
async fn tmdb_find_never_uses_movie_results_or_a_different_season() {
    let mut api = Fake(VecDeque::from([
        (
            "/find/76168?external_source=tvdb_id",
            Ok(json!({"movie_results":[{"id":1}],"tv_results":[{"id":2098}]})),
        ),
        (
            "/tv/2098",
            Ok(json!({"id":2098,"first_air_date":"1992-09-05"})),
        ),
        (
            "/tv/2098/season/1",
            Ok(
                json!({"season_number":1,"episodes":[{"season_number":2,"episode_number":1,"id":99,"show_id":2098}]}),
            ),
        ),
    ]));
    assert_eq!(
        remote::lookup(&mut api, Provider::Tmdb, &batman(), &Changes::default())
            .await
            .unwrap_err(),
        Failure::Conflict
    );
}

#[tokio::test]
async fn v14_upgrade_rolls_back_all_new_tables_and_is_retryable() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    super::super::initialize(&db).await.unwrap();
    db.execute_unprepared(include_str!("../tests/drop_catalog.sql"))
        .await
        .unwrap();
    db.execute_unprepared(
        "DELETE FROM identity_migration WHERE version>=15; CREATE TABLE provider_cursor(bad TEXT)",
    )
    .await
    .unwrap();
    assert!(super::super::initialize(&db).await.is_err());
    assert_eq!(entity::identity::check_version(&db).await.unwrap(), 14);
    assert!(db
        .query_one_raw(sql(
            "SELECT 1 FROM sqlite_master WHERE name='provider_snapshot'",
            []
        ))
        .await
        .unwrap()
        .is_none());
    db.execute_unprepared("DROP TABLE provider_cursor")
        .await
        .unwrap();
    super::super::initialize(&db).await.unwrap();
    assert_eq!(
        entity::identity::check_version(&db).await.unwrap(),
        entity::identity::LATEST
    );
}

#[tokio::test]
async fn shadow_worker_reserves_two_stable_candidates_but_never_overwrites_decisions() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    super::super::initialize(&db).await.unwrap();
    let state = crate::AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    let show = item(
        json!({"title":"Batman: The Animated Series","ratingKey":"11","year":1992,"Guid":[{"id":"tvdb://76168"}]}),
    );
    let items:Vec<_>=batman().items.into_iter().map(|(key,e)|item(json!({"ratingKey":key,"title":e.title,"parentIndex":1,"index":e.position.unwrap().1,"originallyAvailableAt":e.date}))).collect();
    let tx = db.begin().await.unwrap();
    tx.execute_raw(sql(
        "INSERT INTO plex_shows(rating_key,machine,section,title,year,pinned,episodes,synced_at)
        VALUES ('11','server','a','Batman: The Animated Series',1992,0,?,'2026-01-01T00:00:00Z')",
        [serde_json::to_string(&items).unwrap().into()],
    ))
    .await
    .unwrap();
    super::super::sync_library(&tx, "server", &[])
        .await
        .unwrap();
    Capture::new("a", &show, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let run = async |mut api: Fake| {
        worker::run(&state, &mut api, |p| p == Provider::Maze)
            .await
            .unwrap();
        assert!(api.0.is_empty())
    };
    run(maze()).await;
    run(Fake(VecDeque::new())).await;
    let count = async |s: &str| {
        db.query_one_raw(sql(s, []))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index::<i64>(0)
            .unwrap()
    };
    assert_eq!(count("SELECT count(*) FROM provider_check").await, 1);
    assert_eq!(
        count("SELECT count(DISTINCT candidate_id) FROM provider_candidate").await,
        2
    );
    assert_eq!(count("SELECT count(*) FROM decision_part").await, 0);
    let episodes = crate::api::library::detail(&state, "11").await.unwrap();
    assert!(episodes
        .iter()
        .all(|e| e.kind == crate::EpisodeType::Unknown && e.absolute.is_none()));
    let data = preview(&state, "11").await.unwrap();
    assert_eq!(data.episodes.len(), 2);
    assert!(data.episodes[1].contains("66784"));
    db.execute_unprepared("UPDATE provider_check SET checked_at=0")
        .await
        .unwrap();
    run(Fake(VecDeque::from([(
        "/lookup/shows?thetvdb=76168",
        Err(Failure::Offline),
    )])))
    .await;
    let cached = preview(&state, "11").await.unwrap();
    assert_eq!(data.episodes, cached.episodes);
    assert!(cached.messages.iter().any(|m| m.contains("unavailable")));
    let snapshot: String = db
        .query_one_raw(sql("SELECT snapshot_id FROM provider_head", []))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap();
    let old = Series::read(&db, &snapshot).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    let mut changed = show;
    changed.guids.clear();
    Capture::new("a", &changed, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    worker::publish(&state, &old, Provider::Tvdb, Err(Failure::Deleted))
        .await
        .unwrap();
    assert_eq!(count("SELECT count(*) FROM provider_check").await, 2);
    let missing = preview(&state, "11").await.unwrap();
    assert!(missing.episodes.is_empty());
    assert!(missing
        .messages
        .iter()
        .any(|m| m.contains("no longer supplies tvdb 76168")));
    assert!(!missing.messages.iter().any(|m| m.contains("deletion")));
}

#[tokio::test]
async fn conflicting_series_ids_require_review_before_external_requests() {
    let mut series = batman();
    series.ids = BTreeSet::from([
        ("tvdb".into(), "284131".into()),
        ("tvdb".into(), "429267".into()),
    ]);
    for provider in [Provider::Maze, Provider::Tmdb, Provider::Tvdb] {
        assert_eq!(
            remote::lookup(
                &mut Fake(VecDeque::new()),
                provider,
                &series,
                &Changes::default()
            )
            .await
            .unwrap_err(),
            Failure::Conflict
        );
    }
}

#[test]
fn tvmaze_redirect_is_a_numeric_identifier_on_the_expected_host_only() {
    assert_eq!(
        remote::maze_redirect("https://api.tvmaze.com/shows/757"),
        Ok(757)
    );
    for url in [
        "http://api.tvmaze.com/shows/757",
        "https://api.tvmaze.com/shows/757?token=private",
        "https://api.tvmaze.com.evil.invalid/shows/757",
        "https://api.tvmaze.com/shows/0",
        "https://api.tvmaze.com/shows/../42",
    ] {
        assert!(remote::maze_redirect(url).is_err())
    }
}
#[test]
fn translated_titles_repeated_dates_and_renumbered_cours_do_not_shift_a_story() {
    let mut s = batman();
    let day = "1992-09-05".parse().ok();
    for e in s.items.values_mut() {
        e.date = day;
    }
    let list = remote::Listing {
        id: "757".into(),
        year: s.year,
        episodes: vec![
            remote::RemoteEpisode {
                id: "66782".into(),
                title: "The Cat and the Claw".into(),
                date: day,
                season: 1,
                number: 1,
            },
            remote::RemoteEpisode {
                id: "66784".into(),
                title: "Heart of Ice".into(),
                date: day,
                season: 2,
                number: 1,
            },
        ],
    };
    let r = s.compare(Provider::Maze, &list, &Changes::default());
    assert_eq!(r.references[0].basis, "title and position");
    assert_eq!(r.references[1].basis, "order conflict");
    assert_eq!(r.references[1].position, Some((2, 1)));
    s.items.get_mut("3").unwrap().title = "氷の心".into();
    assert_eq!(
        s.compare(Provider::Maze, &list, &Changes::default())
            .references[1]
            .basis,
        "uncovered"
    );
}

#[tokio::test]
async fn simultaneous_conflicting_tombstones_never_pick_the_first_replacement() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    super::super::initialize(&db).await.unwrap();
    db.execute_unprepared(
        "INSERT INTO provider_change VALUES
            ('tvdb','series','100',1,'200'),
            ('tvdb','series','100',1,'300'),
            ('tvdb','series','100',1,'200'),
            ('tvdb','episodes','100',1,NULL),
            ('tvdb','episodes','100',1,NULL)
         ON CONFLICT DO NOTHING",
    )
    .await
    .unwrap();
    let saved = worker::saved_changes(&db).await.unwrap();
    assert_eq!(saved.resolve("series", "100"), Err(Failure::Conflict));
    assert_eq!(saved.resolve("episodes", "100"), Err(Failure::Deleted));
    let count = db
        .query_one_raw(sql("SELECT count(*) FROM provider_change", []))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index::<i64>(0)
        .unwrap();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn provider_review_promotes_a_candidate_only_once_and_undo_restores_the_original() {
    let (state, show, items) = review_fixture(false).await;
    let db = state.db.clone();
    let get = async || {
        preview(&state, "11")
            .await
            .unwrap()
            .reviews
            .into_iter()
            .find(|r| r.title.contains("S01 E01"))
            .unwrap()
    };
    let act = async |r: &crate::IdentityReview, action: &str, id: &str| {
        review_identity(&state, "11", &r.token, action, id).await
    };
    let first = get().await;
    assert_eq!(review_counts(&db).await.unwrap()["11"], 2);
    assert!(act(&first, "accept", "66784").await.is_err());
    act(&first, "dismiss", "").await.unwrap();
    assert!(act(&first, "accept", "66782").await.is_err());
    assert_eq!(review_counts(&db).await.unwrap()["11"], 1);
    act(&get().await, "restore", "").await.unwrap();
    let ready = get().await;
    db.execute_unprepared("CREATE TRIGGER fail_event BEFORE INSERT ON provider_review_event BEGIN SELECT RAISE(ABORT,'simulated'); END").await.unwrap();
    assert!(act(&ready, "accept", "66782").await.is_err());
    db.execute_unprepared("DROP TRIGGER fail_event")
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        act(&ready, "accept", "66782"),
        act(&ready, "accept", "66782")
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let tx = db.begin().await.unwrap();
    super::super::sync_library(&tx, "server", &[])
        .await
        .unwrap();
    Capture::new("a", &show, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let count = async || {
        db.query_one_raw(sql("SELECT count(*) FROM current_identity i JOIN decision_part d ON i.decision_id=d.decision_id JOIN provider_candidate c ON c.candidate_id=d.story_episode_id",[])).await.unwrap().unwrap().try_get_by_index::<i64>(0).unwrap()
    };
    assert_eq!(count().await, 1);
    assert_eq!(get().await.accepted.as_deref(), Some("66782"));
    act(&get().await, "undo", "").await.unwrap();
    assert_eq!(count().await, 0);
    assert!(act(&ready, "accept", "66782").await.is_err());
    act(&get().await, "accept", "66782").await.unwrap();
    assert_eq!(count().await, 1);
    let mut changed = show;
    changed.guids =
        serde_json::from_value(json!([{"id":"tvdb://76168"},{"id":"tvdb://284131"}])).unwrap();
    let tx = db.begin().await.unwrap();
    Capture::new("a", &changed, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(count().await, 0);
    assert!(get().await.stale);
    let pick = preview(&state, "11")
        .await
        .unwrap()
        .reviews
        .into_iter()
        .find(|r| r.title == "Series · tvdb")
        .unwrap();
    assert_eq!(pick.choices.len(), 2);
    assert!(act(&pick, "accept", "https://invalid.example")
        .await
        .is_err());
    act(&pick, "accept", "76168").await.unwrap();
    let snapshot: String = db
        .query_one_raw(sql("SELECT snapshot_id FROM provider_head", []))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap();
    let series = Series::read(&db, &snapshot).await.unwrap().unwrap();
    assert_eq!(series.unique("tvdb"), Ok(Some("76168")));
    act(&get().await, "undo", "").await.unwrap();
    entity::identity::check_integrity(&db).await.unwrap();
}

async fn review_fixture(strong: bool) -> (crate::AppState, Item, Vec<Item>) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    super::super::initialize(&db).await.unwrap();
    let state = crate::AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    let show = item(
        json!({"title":"Batman: The Animated Series","ratingKey":"11","year":1992,"Guid":[{"id":"tvdb://76168"}]}),
    );
    let mut items:Vec<_>=batman().items.into_iter().map(|(key,e)|item(json!({"ratingKey":key,"title":e.title,"parentIndex":1,"index":e.position.unwrap().1,"originallyAvailableAt":e.date}))).collect();
    if strong {
        items[1].guids = serde_json::from_value(json!([{"id":"tvmaze://66784"}])).unwrap();
    }
    let tx = db.begin().await.unwrap();
    tx.execute_raw(sql("INSERT INTO plex_shows(rating_key,machine,section,title,year,pinned,episodes,synced_at) VALUES ('11','server','a','Batman: The Animated Series',1992,0,?,'2026-01-01T00:00:00Z')",[serde_json::to_string(&items).unwrap().into()])).await.unwrap();
    super::super::sync_library(&tx, "server", &[])
        .await
        .unwrap();
    Capture::new("a", &show, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    worker::run(&state, &mut maze(), |p| p == Provider::Maze)
        .await
        .unwrap();

    (state, show, items)
}

#[tokio::test]
async fn automatic_requires_fresh_exact_identifier_title_date_and_order_and_honors_undo() {
    let (state, _, _) = review_fixture(true).await;
    let db = &state.db;
    let snapshot: String = db
        .query_one_raw(sql("SELECT snapshot_id FROM provider_head", []))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap();
    let run = async || {
        review::automatic(&state, &snapshot, &BTreeSet::from(["tvmaze"]))
            .await
            .unwrap()
    };
    let count = async || {
        db.query_one_raw(sql("SELECT count(*) FROM current_identity c JOIN identity_decision i ON c.decision_id=i.id WHERE i.state='confirmed'",[])).await.unwrap().unwrap().try_get_by_index::<i64>(0).unwrap()
    };
    assert_eq!(count().await, 0);
    review::automatic(&state, &snapshot, &BTreeSet::new())
        .await
        .unwrap();
    assert_eq!(count().await, 0);
    run().await;
    assert_eq!(count().await, 1);
    let row = preview(&state, "11")
        .await
        .unwrap()
        .reviews
        .into_iter()
        .find(|r| r.accepted.is_some())
        .unwrap();
    assert_eq!(row.accepted.as_deref(), Some("66784"));
    review_identity(&state, "11", &row.token, "undo", "")
        .await
        .unwrap();
    run().await;
    assert_eq!(count().await, 0);
}

#[tokio::test]
async fn edition_order_conflicts_group_without_losing_episode_evidence() {
    let (state, _, _) = review_fixture(false).await;
    state
        .db
        .execute_unprepared("UPDATE provider_reference SET basis='order conflict'")
        .await
        .unwrap();
    let get = async || preview(&state, "11").await.unwrap();
    let before = get().await;
    assert_eq!(before.reviews.len(), 1);
    assert!(before.reviews[0].explanation.contains("2 episodes"));
    assert!(before.reviews[0].choices.is_empty());
    assert_eq!(
        before
            .episodes
            .iter()
            .filter(|line| line.contains("order conflict"))
            .count(),
        2
    );
    review_identity(&state, "11", &before.reviews[0].token, "dismiss", "")
        .await
        .unwrap();
    assert!(get().await.reviews[0].dismissed);
    state
        .db
        .execute_unprepared("UPDATE provider_reference SET number=88")
        .await
        .unwrap();
    assert!(!get().await.reviews[0].dismissed);
}

#[tokio::test]
async fn missing_series_ids_allow_local_selection_without_fabricating_episodes() {
    let (state, mut show, items) = review_fixture(false).await;
    show.guids.clear();
    let tx = state.db.begin().await.unwrap();
    Capture::new("a", &show, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let before = preview(&state, "11").await.unwrap();
    let absent = before
        .reviews
        .iter()
        .find(|r| r.title == "Series · tvdb")
        .unwrap();
    assert!(absent.explanation.contains("No public series ID"));
    review_identity(&state, "11", &absent.token, "accept", "76168")
        .await
        .unwrap();
    assert!(preview(&state, "11")
        .await
        .unwrap()
        .reviews
        .iter()
        .any(|r| r.accepted.as_deref() == Some("76168")));
    assert!(state
        .db
        .query_one_raw(sql(
            "SELECT 1 FROM provider_review_event WHERE promoted IS NOT NULL",
            []
        ))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_position_alone_needs_explicit_record_verification() {
    let (state, _, _) = review_fixture(false).await;
    state
        .db
        .execute_unprepared("UPDATE provider_reference SET basis='insufficient evidence'")
        .await
        .unwrap();
    let rows = preview(&state, "11").await.unwrap().reviews;
    let row = rows.iter().find(|r| r.title.contains("E01")).unwrap();
    assert!(row.choices.is_empty());
    assert!(row.manual_episode);
    let save =
        async |choice: &str| review_identity(&state, "11", &row.token, "accept", choice).await;
    assert!(save("66784").await.is_err());
    save("66782").await.unwrap();
    assert!(save("66782").await.is_err());
    assert!(preview(&state, "11")
        .await
        .unwrap()
        .reviews
        .iter()
        .any(|r| r.accepted.as_deref() == Some("66782")));
}

#[tokio::test]
async fn changing_series_selection_suspends_promotions_from_another_edition() {
    let (state, _, _) = review_fixture(false).await;
    let get = async || preview(&state, "11").await.unwrap().reviews;
    let episode = get()
        .await
        .into_iter()
        .find(|r| r.title.contains("E01"))
        .unwrap();
    review_identity(&state, "11", &episode.token, "accept", "66782")
        .await
        .unwrap();
    state.db.execute_unprepared("INSERT INTO plex_guid(snapshot_id,entry_id,namespace,external_id) SELECT snapshot_id,entry_id,'tvdb','1234' FROM provider_head").await.unwrap();
    let series = get().await.into_iter().find(|r| r.manual_series).unwrap();
    review_identity(&state, "11", &series.token, "accept", "1234")
        .await
        .unwrap();
    assert!(get()
        .await
        .iter()
        .any(|r| r.stale && r.accepted.as_deref() == Some("66782")));
    assert!(state.db.query_one_raw(sql("SELECT 1 FROM current_identity c JOIN identity_decision d ON d.id=c.decision_id WHERE d.reason='provider_review'",[])).await.unwrap().is_none());
}
