use super::*;
use sea_orm::{Database, TransactionTrait};
use serde_json::json;

fn item(v: serde_json::Value) -> Item {
    serde_json::from_value(v).unwrap()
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
                    json!({"status":"success","data":[{"recordId":456,"entityType":"episodes","methodInt":3,"timeStamp":102}],"links":{"next":null}}),
                ),
            ),
        ]));
        remote::updates(&mut api, 100).await
    };
    let events = changes("series", 3).await.unwrap();
    assert_eq!(events[0].to.as_deref(), Some("473467"));
    assert!(events[1].to.is_none());
    assert!(changes("episodes", 3).await.is_err());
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
    assert_eq!(entity::identity::check_version(&db).await.unwrap(), 16);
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
