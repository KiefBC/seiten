use super::*;

const FRIBB: &[u8] = br#"[{"anidb_id":8550,"tvdb_id":252322},{"anidb_id":132,"tvdb_id":79076}]"#;
const LISTS: &[u8] = br#"<anime-list>
<anime anidbid="8550" tvdbid="252322"><mapping-list>
<mapping anidbseason="1" tvdbseason="3" start="137" end="148" offset="-136"/>
</mapping-list></anime>
<anime anidbid="132" tvdbid="79076"/>
</anime-list>"#;
const BRIDGE:&[u8]=br#"{"$meta":{"schema_version":"3.0.3","generated_on":"2026-12-13T15:20:06Z"},
"tvdb_show:252322:s3":{"anidb:8550:R":{"1-12":"137-148"},"anilist:11061":{"1-12":"137-148"},"mal:11061":{"1-12":"137-148"}},
"tvdb_show:74796:s17":{"anidb:15449:R":{"1-13":"1-13"},"anidb:17765:R":{"14-26":"1-13"},"anilist:159322":{"14-26":"1-13"},"anilist:185874":{"41-":"1-"}},
"tvdb_show:81797:s16":{"anidb:69:R":{"1-49":"579-627"},"anilist:21":{"1-49":"580-628"}},
"tvdb_show:81797:s0":{"anilist:21":{"39":"542"}},
"tvdb_show:1:s1":{"anidb:2:R":{"1-6|2":"1-12"},"anilist:3":{"1-6":"1-12"},"mal:2":{"1-4":"1-4","3":"9"}}}"#;

#[test]
fn imports_only_explicit_directed_bounded_ranges_and_keeps_orders_independent() {
    let data = Catalog::parse(FRIBB, LISTS, BRIDGE).unwrap();
    assert_eq!(data.series.get(&8550), Some(&252322));
    assert_eq!(data.lookup(252322, 3, 1, "anidb"), Ok(Some((8550, 137))));
    assert_eq!(data.lookup(252322, 3, 12, "mal"), Ok(Some((11061, 148))));
    assert_eq!(data.lookup(252322, 3, 13, "mal"), Ok(None));
    assert_eq!(data.lookup(74796, 17, 13, "anidb"), Ok(Some((15449, 13))));
    assert_eq!(data.lookup(74796, 17, 14, "anilist"), Ok(Some((159322, 1))));
    assert_eq!(data.lookup(74796, 17, 41, "anilist"), Ok(None));
    assert_eq!(data.lookup(81797, 16, 12, "anidb"), Ok(Some((69, 590))));
    assert_eq!(data.lookup(81797, 16, 12, "anilist"), Ok(Some((21, 591))));
    assert_eq!(data.lookup(81797, 0, 39, "anilist"), Ok(Some((21, 542))));
    assert_eq!(data.lookup(1, 1, 1, "anidb"), Ok(None));
    assert_eq!(data.lookup(1, 1, 1, "anilist"), Ok(None));
    assert_eq!(data.lookup(1, 1, 3, "mal"), Ok(Some((2, 9))));
}

#[test]
fn conflicting_ids_and_disagreeing_ranges_are_held() {
    let fribb=br#"[{"anidb_id":8550,"tvdb_id":252322},{"anidb_id":8550,"tvdb_id":79076},{"anidb_id":132,"tvdb_id":79076}]"#;
    let other = String::from_utf8(BRIDGE.to_vec())
        .unwrap()
        .replace("137-148", "138-149");
    let data = Catalog::parse(fribb, LISTS, other.as_bytes()).unwrap();
    assert!(!data.series.contains_key(&8550));
    assert_eq!(data.series.get(&132), Some(&79076));
    assert_eq!(
        data.lookup(252322, 3, 1, "anidb"),
        Err(LookupError::Conflict(vec![(8550, 137), (8550, 138)]))
    );
    assert_eq!(data.lookup(252322, 3, 1, "mal"), Ok(Some((11061, 138))));
}

#[test]
fn incomplete_or_incompatible_downloads_are_rejected() {
    for bad in [
        b"{}".as_slice(),
        &BRIDGE[..BRIDGE.len() - 5],
        br#"{"$meta":{"schema_version":"4.0.0"}}"#,
    ] {
        assert!(Catalog::parse(FRIBB, LISTS, bad).is_err());
    }
    assert!(Catalog::parse(b"[]", LISTS, BRIDGE).is_err());
    assert!(Catalog::parse(FRIBB, b"<broken>", BRIDGE).is_err());
}

#[test]
fn local_cache_reads_are_offline_and_leave_the_file_untouched() {
    let dir = std::env::temp_dir().join(format!("seiten-cache-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("public-mappings-v1.json");
    assert!(Catalog::cached(&dir).is_err());
    let catalog = Catalog::parse(FRIBB, LISTS, BRIDGE).unwrap();
    let data = serde_json::to_vec(&catalog).unwrap();
    std::fs::write(&path, &data).unwrap();
    let first = Catalog::cached(&dir).unwrap();
    assert_eq!(first.lookup(252322, 3, 1, "anidb"), Ok(Some((8550, 137))));
    assert_eq!(std::fs::read(&path).unwrap(), data);
    std::fs::write(&path, b"<html>").unwrap();
    assert!(Catalog::cached(&dir).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"<html>");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[tokio::test]
async fn local_preview_reports_new_matches_without_changing_pins_or_exposing_private_data() {
    use sea_orm::{ConnectionTrait, Database};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
    INSERT INTO series(id,slug,title,anidb_id) VALUES(randomblob(16),'hunter','Hunter',8550);
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,137,'canon','Unique','2014-07-09' FROM series;
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,139,'canon','Third','2014-07-23' FROM series;
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,140,'canon','Fourth','2014-07-30' FROM series;
    INSERT INTO plex_shows(rating_key,machine,section,title,slug,pinned,episodes,synced_at)
        VALUES ('private-key','private-server','private-section','Hunter','hunter',true,
        '[{"ratingKey":"abc","parentIndex":3,"index":1,"title":"Unique","originallyAvailableAt":"2014-07-08"},
          {"ratingKey":"xyz","parentIndex":3,"index":2,"title":"Missing"},
          {"ratingKey":"other","parentIndex":3,"index":3,"title":"Third","originallyAvailableAt":"2014-07-22"},
          {"ratingKey":"outlier","parentIndex":3,"index":4,"title":"Fourth","originallyAvailableAt":"2014-08-06"}]',
        '2024-02-01T00:00:00Z');
    "#).await.unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    let catalog = Catalog::parse(FRIBB, LISTS, BRIDGE).unwrap();
    let report = catalog.audit(&db).await.unwrap();
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].items[0].status, "candidate");
    assert_eq!(report[0].items[0].mapped, Some(137));
    assert_eq!(report[0].items[0].current, None);
    assert_eq!(report[0].items[1].status, "missing_target");
    assert_eq!(report[0].items[2].status, "candidate");
    assert_eq!(report[0].items[3].status, "date_conflict");
    assert_eq!(report[0].items[3].mapped, None);
    assert!(!serde_json::to_string(&report).unwrap().contains("private-"));
    crate::api::identity::providers::replace(&db,r#"{"version":1,"rules":[{"provider":"tvdb","entry":"252322","order":"aired","season":3,"kind":"block","start":1}]}"#).await.unwrap();
    db.execute_unprepared("PRAGMA query_only=ON").await.unwrap();
    let again = catalog.audit(&db).await.unwrap();
    assert_eq!(again[0].items[0].status, "reviewed");
    assert_eq!(again[0].items[0].mapped, None);
}

async fn preview_fixture() -> (sea_orm::DatabaseConnection, Catalog) {
    use sea_orm::{ConnectionTrait, Database};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
    INSERT INTO series(id,slug,title,anidb_id) VALUES(randomblob(16),'example','Example',132);
    WITH g(n,t,d) AS (VALUES(32,'First','2015-01-01'),(34,'Third','2015-01-15'),(35,'Fourth','2015-01-22'),(36,'Fifth','2015-01-29'))
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,n,'canon',t,d FROM series,g;
    INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at,discovery)
        VALUES ('private','server','section','Example',2015,'example',false,
        '[{"ratingKey":"a","parentIndex":2,"index":1,"title":"First","originallyAvailableAt":"2015-01-02"},
          {"ratingKey":"b","parentIndex":2,"index":3,"title":"Third","originallyAvailableAt":"2015-01-16"},
          {"ratingKey":"c","parentIndex":2,"index":4,"title":"Fourth","originallyAvailableAt":"2015-01-23"},
          {"ratingKey":"d","parentIndex":2,"index":5,"title":"Different","originallyAvailableAt":"2015-01-30"}]',
        '2024-02-01T00:00:00Z','{"ids":[100]}');
    INSERT INTO anidb_titles VALUES(randomblob(16),132,1,'en','Example','example');
    "#).await.unwrap();
    let catalog = Catalog::parse(
        FRIBB,
        LISTS,
        br#"{"$meta":{"schema_version":"3.0.3","generated_on":"2026-12-13T15:20:06Z"},
    "tvdb_show:79076:s2":{"anidb:8550:R":{"1-5":"1-5"},"anilist:100":{"1-5":"1-5"}}}"#,
    )
    .unwrap();
    let mut catalog = catalog;
    catalog.series.insert(8550, 79076);
    (db, catalog)
}

#[tokio::test]
async fn preview_repeated_shift_never_fills_gaps_or_changes_labels() {
    use sea_orm::ConnectionTrait;
    let (db, catalog) = preview_fixture().await;
    crate::api::identity::initialize(&db).await.unwrap();
    let report = catalog.audit(&db).await.unwrap();
    let rows = &report[0].items;
    assert_eq!(
        rows.iter().map(|r| r.mapped).collect::<Vec<_>>(),
        [Some(32), Some(34), Some(35), None]
    );
    assert!(rows
        .iter()
        .all(|r| r.current.is_none() && r.current_kind == crate::EpisodeType::Unknown));
    assert_eq!(rows[0].anidb, Some((8550, 1)));
    db.execute_unprepared("UPDATE episodes SET episode_num=38 WHERE episode_num=34")
        .await
        .unwrap();
    assert!(catalog.audit(&db).await.unwrap()[0]
        .items
        .iter()
        .all(|r| r.mapped.is_none()));
}

#[tokio::test]
async fn preview_identity_without_a_guide_requires_two_series_hints() {
    use sea_orm::ConnectionTrait;
    let (db, catalog) = preview_fixture().await;
    db.execute_unprepared("UPDATE plex_shows SET slug=NULL")
        .await
        .unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    let show = &catalog.audit(&db).await.unwrap()[0];
    assert_eq!(show.tvdb, Some(79076));
    assert_eq!(show.items[1].anidb, Some((8550, 3)));
    assert!(show.items.iter().all(|r| r.status == "identity_candidate"
        && r.current.is_none()
        && r.mapped.is_none()
        && r.current_kind == crate::EpisodeType::Unknown));
    db.execute_unprepared("UPDATE plex_shows SET discovery=NULL")
        .await
        .unwrap();
    assert_eq!(
        catalog.audit(&db).await.unwrap()[0].items[0].status,
        "unlinked"
    );
}

#[tokio::test]
async fn jojo_preview_keeps_part_numbers_separate_from_guide_numbers() {
    use sea_orm::ConnectionTrait;
    let (db, mut catalog) = preview_fixture().await;
    db.execute_unprepared(r#"
        UPDATE series SET slug='jojos-bizarre-adventure-tv',title='JoJo''s Bizarre Adventure',anidb_id=NULL;
        UPDATE plex_shows SET slug='jojos-bizarre-adventure-tv',title='JoJo''s Bizarre Adventure',year=2012;
        UPDATE episodes SET episode_num=episode_num-5;
    "#).await.unwrap();
    let ranges = catalog.spans.remove(&79076).unwrap();
    catalog.spans.insert(262954, ranges);
    catalog.series.insert(8550, 262954);
    for span in catalog.spans.get_mut(&262954).unwrap() {
        if span.provider == "anidb" {
            span.entry = 10206;
        }
    }
    catalog.series.insert(10206, 262954);
    crate::api::identity::initialize(&db).await.unwrap();
    let report = catalog.audit(&db).await.unwrap();
    assert_eq!(report[0].items[1].mapped, Some(29));
    assert_eq!(report[0].items[1].anidb, Some((10206, 3)));
    db.execute_unprepared("UPDATE plex_shows SET year=1993")
        .await
        .unwrap();
    assert!(catalog.audit(&db).await.unwrap()[0]
        .items
        .iter()
        .all(|r| r.mapped.is_none()));
}

#[tokio::test]
async fn saved_shift_can_be_undone_without_cache_and_stale_evidence_is_refused() {
    use crate::api::identity::{initialize, reviews, seasons};
    use sea_orm::{ConnectionTrait, EntityTrait, TransactionTrait};
    let (db, catalog) = preview_fixture().await;
    initialize(&db).await.unwrap();
    let show = entity::plex_show::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let tokens: Vec<_> = seasons::load_with(&db, Some(&catalog)).await.unwrap()["private"]
        .reviews
        .iter()
        .map(|r| r.token.clone())
        .collect();
    assert_eq!(tokens.len(), 3);
    let tx = db.begin().await.unwrap();
    reviews::apply_with(&tx, &show, &tokens, true, Some(&catalog))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        3
    );
    let tx = db.begin().await.unwrap();
    reviews::apply_with(&tx, &show, &tokens[..1], false, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        2
    );
    db.execute_unprepared("UPDATE episodes SET title='Changed' WHERE episode_num=32")
        .await
        .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        reviews::apply_with(&tx, &show, &tokens[..1], true, Some(&catalog))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    let links = seasons::load_with(&db, Some(&catalog))
        .await
        .unwrap()
        .remove("private")
        .unwrap_or_default();
    assert!(links.reviews.is_empty() && links.confirmed.is_empty());
}

#[tokio::test]
async fn overlapping_identity_hints_and_explicit_blocks_are_withheld() {
    use sea_orm::ConnectionTrait;
    let (db, catalog) = preview_fixture().await;
    db.execute_unprepared("UPDATE plex_shows SET slug=NULL")
        .await
        .unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    crate::api::identity::providers::replace(&db,r#"{"version":1,"rules":[{"provider":"tvdb","entry":"79076","order":"aired","season":2,"kind":"block","start":1}]}"#).await.unwrap();
    let report = catalog.audit(&db).await.unwrap();
    assert_eq!(report[0].items[0].anidb, None);
    assert!(report[0].items[1].anidb.is_some());
    db.execute_unprepared("INSERT INTO plex_shows(rating_key,machine,section,title,year,pinned,episodes,synced_at,discovery)
        SELECT 'other',machine,'other',title,year,false,episodes,synced_at,discovery FROM plex_shows").await.unwrap();
    let both = catalog.audit(&db).await.unwrap();
    assert!(both
        .iter()
        .flat_map(|s| &s.items)
        .all(|r| r.anidb.is_none()));
}

#[tokio::test]
async fn ambiguous_titles_and_reused_broadcast_dates_are_not_shift_evidence() {
    use sea_orm::ConnectionTrait;
    let (db, catalog) = preview_fixture().await;
    crate::api::identity::initialize(&db).await.unwrap();
    for update in [
        "title='First'",
        "airdate='2015-01-02'",
        "airdate='2015-01-01'",
    ] {
        db.execute_unprepared(&format!(
            "UPDATE episodes SET {update} WHERE episode_num=36"
        ))
        .await
        .unwrap();
        assert!(catalog.audit(&db).await.unwrap()[0]
            .items
            .iter()
            .all(|r| r.status != "part_candidate"));
        db.execute_unprepared(
            "UPDATE episodes SET title='Fifth',airdate='2015-01-29' WHERE episode_num=36",
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn identity_hint_is_withheld_when_a_linked_show_already_claims_that_series() {
    use sea_orm::ConnectionTrait;
    let (db, catalog) = preview_fixture().await;
    db.execute_unprepared("INSERT INTO plex_shows(rating_key,machine,section,title,year,pinned,episodes,synced_at,discovery)
        SELECT 'second',machine,'other',title,year,false,episodes,synced_at,discovery FROM plex_shows").await.unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    let report = catalog.audit(&db).await.unwrap();
    let unlinked = report.iter().find(|s| s.guide.is_none()).unwrap();
    assert!(unlinked.items.iter().all(|r| r.anidb.is_none()));
}

async fn primary_fixture() -> (sea_orm::DatabaseConnection, Catalog) {
    use sea_orm::ConnectionTrait;
    let (db, mut catalog) = preview_fixture().await;
    db.execute_unprepared(
        r#"
        UPDATE episodes SET episode_num=episode_num-31;
        UPDATE plex_shows SET episodes=replace(episodes,'"parentIndex":2','"parentIndex":1');
    "#,
    )
    .await
    .unwrap();
    catalog.spans.insert(
        79076,
        vec![Span {
            season: 1,
            first: 1,
            last: 5,
            provider: "anidb".into(),
            entry: 132,
            target: 1,
            exact: false,
        }],
    );
    (db, catalog)
}

#[tokio::test]
async fn provisional_primary_dates_are_eligible_only_during_approval() {
    use crate::api::identity::{initialize, reviews, seasons};
    use sea_orm::{EntityTrait, TransactionTrait};
    let (db, catalog) = primary_fixture().await;
    initialize(&db).await.unwrap();
    let show = entity::plex_show::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let before = catalog.audit(&db).await.unwrap();
    let current = |s: &Show| {
        s.items
            .iter()
            .map(|r| (r.current, r.current_kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(before[0].items[0].current, None);
    assert_eq!(before[0].items[0].current_kind, crate::EpisodeType::Unknown);
    let links = seasons::load_with(&db, Some(&catalog))
        .await
        .unwrap()
        .remove("private")
        .unwrap_or_default();
    assert_eq!(
        links.reviews.iter().map(|r| r.target).collect::<Vec<_>>(),
        [1, 3, 4]
    );
    assert!(links.reviews.iter().all(|r| !r.approved && !r.exception));
    assert!(links.confirmed.is_empty());
    let tokens: Vec<_> = links.reviews.iter().map(|r| r.token.clone()).collect();
    let tx = db.begin().await.unwrap();
    assert!(reviews::apply_with(&tx, &show, &tokens, true, None)
        .await
        .is_err());
    reviews::apply_with(&tx, &show, &tokens, true, Some(&catalog))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        3
    );
    let after = catalog.audit(&db).await.unwrap();
    assert_eq!(after[0].items[0].current, Some(1));
    assert_eq!(after[0].items[0].current_kind, crate::EpisodeType::Canon);
    assert_eq!(after[0].items[0].status, "reviewed");
    let tx = db.begin().await.unwrap();
    reviews::apply_with(&tx, &show, &tokens[..1], false, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        2
    );
    let undone = catalog.audit(&db).await.unwrap();
    assert_eq!(current(&undone[0])[0], current(&before[0])[0]);
    assert_eq!(current(&undone[0])[1..], current(&after[0])[1..]);
}

#[tokio::test]
async fn primary_dates_reject_inconsistent_or_ambiguous_evidence() {
    use crate::api::identity::{initialize, seasons};
    use sea_orm::ConnectionTrait;
    for update in [
        "UPDATE episodes SET airdate='2015-01-03' WHERE episode_num=1",
        "UPDATE episodes SET airdate='2016-01-01' WHERE episode_num=1",
        "UPDATE episodes SET airdate='2015-01-02' WHERE episode_num=5",
        "UPDATE episodes SET title='First' WHERE episode_num=5",
        "UPDATE plex_shows SET episodes=replace(episodes,'2015-01-30','2015-01-02')",
        "UPDATE episodes SET episode_type='unknown' WHERE episode_num=3",
    ] {
        let (db, catalog) = primary_fixture().await;
        db.execute_unprepared(update).await.unwrap();
        initialize(&db).await.unwrap();
        let links = seasons::load_with(&db, Some(&catalog))
            .await
            .unwrap()
            .remove("private")
            .unwrap_or_default();
        assert!(links.reviews.is_empty(), "{update}");
    }
    let (db, mut catalog) = primary_fixture().await;
    initialize(&db).await.unwrap();
    catalog.spans.get_mut(&79076).unwrap().push(Span {
        season: 1,
        first: 1,
        last: 1,
        provider: "anidb".into(),
        entry: 132,
        target: 3,
        exact: false,
    });
    let links = seasons::load_with(&db, Some(&catalog))
        .await
        .unwrap()
        .remove("private")
        .unwrap_or_default();
    assert!(links.reviews.is_empty());
}

async fn numbered_fixture() -> (sea_orm::DatabaseConnection, Catalog) {
    use sea_orm::ConnectionTrait;
    let (db, catalog) = primary_fixture().await;
    db.execute_unprepared(
        r#"
        UPDATE episodes SET airdate=date(airdate, '+1 day'),
            title='Journey, Part '||episode_num;
        UPDATE plex_shows SET episodes=replace(replace(replace(episodes,
            'First','Journey (1)'),'Third','Journey (3)'),'Fourth','Journey (4)');
    "#,
    )
    .await
    .unwrap();
    (db, catalog)
}

#[tokio::test]
async fn numbered_titles_require_approval_and_support_offline_undo() {
    use crate::api::identity::{initialize, reviews, seasons};
    use sea_orm::{EntityTrait, TransactionTrait};
    let (db, catalog) = numbered_fixture().await;
    initialize(&db).await.unwrap();
    let show = entity::plex_show::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let links = seasons::load_with(&db, Some(&catalog))
        .await
        .unwrap()
        .remove("private")
        .unwrap_or_default();
    assert_eq!(
        links.reviews.iter().map(|r| r.target).collect::<Vec<_>>(),
        [1, 3, 4]
    );
    assert!(links
        .reviews
        .iter()
        .all(|r| !r.approved && !r.exception && r.date == r.guide_date));
    assert!(links.confirmed.is_empty());
    let tokens: Vec<_> = links.reviews.iter().map(|r| r.token.clone()).collect();
    let tx = db.begin().await.unwrap();
    assert!(reviews::apply_with(&tx, &show, &tokens, true, None)
        .await
        .is_err());
    reviews::apply_with(&tx, &show, &tokens, true, Some(&catalog))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        3
    );
    let tx = db.begin().await.unwrap();
    reviews::apply_with(&tx, &show, &tokens, false, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let links = seasons::load_with(&db, Some(&catalog)).await.unwrap();
    assert!(links["private"].confirmed.is_empty());
    assert_eq!(links["private"].reviews.len(), 3);
    assert_eq!(catalog.audit(&db).await.unwrap()[0].items[0].current, None);
}

#[tokio::test]
async fn numbered_titles_reject_ambiguous_or_unrelated_suffixes() {
    use crate::api::identity::{initialize, seasons};
    use sea_orm::ConnectionTrait;
    for change in [
        "UPDATE episodes SET title='Journey, Part 2' WHERE episode_num=1",
        "UPDATE episodes SET title='Journey, Verse 1' WHERE episode_num=1",
        "UPDATE episodes SET title='Other, Part 1' WHERE episode_num=1",
        "UPDATE episodes SET airdate='2015-01-01' WHERE episode_num=1",
        "UPDATE episodes SET airdate='2015-01-02' WHERE episode_num=5",
        "UPDATE episodes SET title='Journey (1)' WHERE episode_num=5",
        "UPDATE plex_shows SET episodes=replace(episodes,'Different','Journey Part 1')",
        "UPDATE plex_shows SET episodes=replace(episodes,'Journey (1)','Journey 1')",
        "UPDATE plex_shows SET episodes=replace(episodes,'2015-01-30','2015-01-02')",
    ] {
        let (db, catalog) = numbered_fixture().await;
        db.execute_unprepared(change).await.unwrap();
        initialize(&db).await.unwrap();
        let links = seasons::load_with(&db, Some(&catalog))
            .await
            .unwrap()
            .remove("private")
            .unwrap_or_default();
        assert!(links.reviews.is_empty(), "{change}");
    }
}

#[tokio::test]
async fn numbered_titles_accept_verse_for_samurai_champloo_only() {
    use crate::api::identity::{initialize, seasons};
    use sea_orm::ConnectionTrait;
    let (db, mut catalog) = numbered_fixture().await;
    db.execute_unprepared(
        "
        UPDATE series SET title='Samurai Champloo',slug='samurai-champloo',anidb_id=1543;
        UPDATE plex_shows SET title='Samurai Champloo',slug='samurai-champloo',year=2004;
        UPDATE episodes SET title=replace(title,'Part','Verse') WHERE episode_num=3;
    ",
    )
    .await
    .unwrap();
    catalog.series.insert(1543, 79089);
    let mut spans = catalog.spans.remove(&79076).unwrap();
    spans[0].entry = 1543;
    catalog.spans.insert(79089, spans);
    initialize(&db).await.unwrap();
    let links = seasons::load_with(&db, Some(&catalog))
        .await
        .unwrap()
        .remove("private")
        .unwrap_or_default();
    assert_eq!(links.reviews.len(), 3);
}

async fn ambiguous_guide() -> (sea_orm::DatabaseConnection, Catalog) {
    use sea_orm::ConnectionTrait;
    let (db, mut catalog) = primary_fixture().await;
    db.execute_unprepared(
        r#"
        UPDATE series SET anidb_id=NULL;
        INSERT INTO anidb_titles VALUES(randomblob(16),8550,1,'en','Example','example');
    "#,
    )
    .await
    .unwrap();
    let spans = catalog.spans.get_mut(&79076).unwrap();
    spans.push(Span {
        provider: "anilist".into(),
        entry: 100,
        season: 1,
        first: 1,
        last: 5,
        target: 1,
        exact: false,
    });
    spans.push(Span {
        provider: "anidb".into(),
        entry: 8550,
        season: 0,
        first: 1,
        last: 1,
        target: 1,
        exact: true,
    });
    (db, catalog)
}

async fn try_guide_link(db: &sea_orm::DatabaseConnection, catalog: &Catalog) -> Option<i32> {
    use crate::api::identity::{initialize, store::sql};
    use sea_orm::{ConnectionTrait, EntityTrait, TransactionTrait};
    initialize(db).await.unwrap();
    let tx = db.begin().await.unwrap();
    let shows = entity::plex_show::Entity::find().all(&tx).await.unwrap();
    let proposed = catalog.guide_links(&tx, &shows).await.unwrap();
    if let Some(&(aid, _)) = proposed.get("private") {
        crate::api::identity::confirm_guide_link(&tx, catalog, "private", "example", aid)
            .await
            .unwrap();
    }
    let id = entity::series::Entity::find()
        .one(&tx)
        .await
        .unwrap()
        .unwrap()
        .anidb_id;
    let row = tx
        .query_one_raw(sql(
            "SELECT anidb_series_id FROM source_entry WHERE provider='animefillerlist'",
            [],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get_by_index::<Option<i32>>(0).unwrap(), id);
    tx.commit().await.unwrap();
    id
}

#[tokio::test]
async fn guide_link_uses_regular_order_and_preserves_reviews_for_explicit_approval() {
    use crate::api::identity::seasons;
    let (db, catalog) = ambiguous_guide().await;
    assert_eq!(try_guide_link(&db, &catalog).await, Some(132));
    let links = seasons::load_with(&db, Some(&catalog)).await.unwrap();
    assert_eq!(links["private"].reviews.len(), 3);
    assert!(links["private"].confirmed.is_empty());
    assert_eq!(try_guide_link(&db, &catalog).await, Some(132));
    assert_eq!(
        catalog.audit(&db).await.unwrap()[0].items[0].status,
        "candidate"
    );
}

#[tokio::test]
async fn guide_link_holds_remakes_pins_missing_evidence_and_offset_feeds() {
    use sea_orm::ConnectionTrait;
    for change in [
        "UPDATE plex_shows SET year=2016",
        "UPDATE plex_shows SET pinned=true",
        "UPDATE plex_shows SET discovery=NULL",
        "UPDATE episodes SET title='Unrelated' WHERE episode_num=3",
        "UPDATE episodes SET airdate='2015-01-15' WHERE episode_num=1",
        "DELETE FROM anidb_titles WHERE anime_id=132",
        "INSERT INTO plex_shows(rating_key,machine,section,title,year,poster,slug,pinned,episodes,synced_at,discovery) SELECT 'extra',machine,section,title,year,poster,slug,pinned,episodes,synced_at,discovery FROM plex_shows",
    ] {
        let (db,catalog)=ambiguous_guide().await;
        db.execute_unprepared(change).await.unwrap();
        assert_eq!(try_guide_link(&db,&catalog).await,None,"{change}");
    }
    let (db, mut catalog) = ambiguous_guide().await;
    catalog.spans.get_mut(&79076).unwrap()[0].target = 2;
    assert_eq!(try_guide_link(&db, &catalog).await, None);
    let (db, mut catalog) = ambiguous_guide().await;
    catalog.spans.get_mut(&79076).unwrap().push(Span {
        provider: "anidb".into(),
        entry: 8550,
        season: 1,
        first: 1,
        last: 5,
        target: 1,
        exact: false,
    });
    assert_eq!(try_guide_link(&db, &catalog).await, None);
}

#[tokio::test]
async fn guide_link_rechecks_evidence_and_rolls_back_without_publishing() {
    use crate::api::identity::{confirm_guide_link, initialize};
    use sea_orm::{ConnectionTrait, EntityTrait, TransactionTrait};
    let (db, catalog) = ambiguous_guide().await;
    initialize(&db).await.unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        confirm_guide_link(&tx, &catalog, "private", "example", 8550)
            .await
            .is_err()
    );
    assert!(confirm_guide_link(&tx, &catalog, "private", "other", 132)
        .await
        .is_err());
    confirm_guide_link(&tx, &catalog, "private", "example", 132)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let guide = entity::series::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(guide.anidb_id, None);
    db.execute_unprepared("UPDATE plex_shows SET year=2001")
        .await
        .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(confirm_guide_link(&tx, &catalog, "private", "example", 132)
        .await
        .is_err());
}

async fn variant_fixture(slug: &str) -> (sea_orm::DatabaseConnection, Catalog) {
    use sea_orm::ConnectionTrait;
    let (db, mut catalog) = primary_fixture().await;
    let (title, year, tv, aid, list) = match slug {
        "berserk" => ("Berserk", 1997, 73752, 98, 33),
        "toriko" => ("Toriko", 2011, 247231, 8142, 10033),
        _ => ("Black Clover", 2017, 331753, 12665, 97940),
    };
    db.execute_unprepared(&format!(r#"
        UPDATE series SET title='{title}',slug='{slug}',anidb_id={aid};
        UPDATE plex_shows SET title='{title}',year={year},slug='{slug}';
        UPDATE episodes SET title='Another '||episode_num, airdate=date(replace(airdate,'2015','{year}'),'+1 day');
        UPDATE plex_shows SET episodes=replace(episodes,'2015','{year}');
    "#)).await.unwrap();
    catalog.series.insert(aid, tv);
    let mut spans = catalog.spans.remove(&79076).unwrap();
    spans[0].entry = aid;
    spans[0].last = 170;
    spans.push(Span {
        provider: "anilist".into(),
        entry: list,
        season: 1,
        first: 1,
        last: 170,
        target: 1,
        exact: false,
    });
    catalog.spans.insert(tv, spans);
    (db, catalog)
}

#[tokio::test]
async fn variant_review_needs_both_orders_and_individual_approval() {
    use crate::api::identity::{initialize, reviews, seasons};
    use sea_orm::{EntityTrait, TransactionTrait};
    let (db, mut catalog) = variant_fixture("black-clover").await;
    initialize(&db).await.unwrap();
    let show = entity::plex_show::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let proposals = seasons::load_with(&db, Some(&catalog))
        .await
        .unwrap()
        .remove("private")
        .unwrap_or_default();
    assert_eq!(proposals.reviews.len(), 4);
    assert!(proposals.reviews.iter().all(|r| r.exception && !r.approved));
    let tokens: Vec<_> = proposals.reviews.iter().map(|r| r.token.clone()).collect();
    let tx = db.begin().await.unwrap();
    assert!(
        reviews::apply_with(&tx, &show, &tokens, true, Some(&catalog))
            .await
            .is_err()
    );
    assert!(reviews::apply_with(&tx, &show, &tokens[..1], true, None)
        .await
        .is_err());
    reviews::apply_with(&tx, &show, &tokens[..1], true, Some(&catalog))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        1
    );
    catalog.spans.get_mut(&331753).unwrap()[1].target = 2;
    let tx = db.begin().await.unwrap();
    assert!(
        reviews::apply_with(&tx, &show, &tokens[1..2], true, Some(&catalog))
            .await
            .is_err()
    );
    reviews::apply_with(&tx, &show, &tokens[..1], false, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(seasons::load_with(&db, Some(&catalog))
        .await
        .unwrap()
        .remove("private")
        .unwrap_or_default()
        .reviews
        .is_empty());
}

#[tokio::test]
async fn variant_review_excludes_shared_dates_competing_titles_and_wrong_editions() {
    use crate::api::identity::{initialize, seasons};
    use sea_orm::ConnectionTrait;
    for change in [
        "UPDATE episodes SET airdate='2011-01-02' WHERE episode_num=5",
        "UPDATE episodes SET title='First' WHERE episode_num=5",
        "UPDATE plex_shows SET episodes=replace(episodes,'Different','Another 1')",
        "UPDATE plex_shows SET year=2012",
        "UPDATE episodes SET airdate='2011-01-01' WHERE episode_num=1",
        "UPDATE episodes SET episode_type='unknown' WHERE episode_num=1",
    ] {
        let (db, catalog) = variant_fixture("toriko").await;
        db.execute_unprepared(change).await.unwrap();
        initialize(&db).await.unwrap();
        let links = seasons::load_with(&db, Some(&catalog))
            .await
            .unwrap()
            .remove("private")
            .unwrap_or_default();
        assert!(!links.reviews.iter().any(|r| r.number == 1), "{change}");
    }
}

#[tokio::test]
async fn variant_review_berserk_exception_is_specific_to_edition_dates_and_titles() {
    use crate::api::identity::{initialize, seasons};
    use sea_orm::ConnectionTrait;
    for (change, want) in [
        ("SELECT 1", vec![2, 10]),
        (
            "UPDATE episodes SET airdate='1997-10-16' WHERE episode_num=2",
            vec![10],
        ),
        (
            "UPDATE episodes SET title='Other' WHERE episode_num=10",
            vec![2],
        ),
        ("UPDATE plex_shows SET year=2016", vec![]),
    ] {
        let (db, catalog) = variant_fixture("berserk").await;
        db.execute_unprepared(r#"
        DELETE FROM episodes;
        WITH g(n,t,d) AS (VALUES(2,'Band of the Hawk','1997-10-17'),(10,'Noble Man','1997-12-09'))
        INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,n,'canon',t,d FROM series,g;
        UPDATE plex_shows SET episodes='[{"ratingKey":"b","parentIndex":1,"index":2,"title":"Band of the Hawk","originallyAvailableAt":"1997-10-15"},
        {"ratingKey":"c","parentIndex":1,"index":10,"title":"Nobleman","originallyAvailableAt":"1997-12-10"}]';
        "#).await.unwrap();
        db.execute_unprepared(change).await.unwrap();
        initialize(&db).await.unwrap();
        let links = seasons::load_with(&db, Some(&catalog))
            .await
            .unwrap()
            .remove("private")
            .unwrap_or_default();
        assert_eq!(
            links.reviews.iter().map(|r| r.target).collect::<Vec<_>>(),
            want
        );
        assert!(links.reviews.iter().all(|r| r.exception && !r.approved));
    }
}

#[tokio::test]
async fn local_review_binds_the_checked_episode_and_survives_offline_until_undo() {
    use crate::api::identity::{initialize, review_local, reviews, seasons};
    use sea_orm::{ConnectionTrait, EntityTrait, TransactionTrait};
    let (db, _) = primary_fixture().await;
    db.execute_unprepared("UPDATE series SET anidb_id=NULL")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    let show = entity::plex_show::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let state = crate::AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    let mut pending = review_local(&state, None).await.unwrap();
    assert!(review_local(&state, Some(&pending)).await.is_err());
    for item in &mut pending {
        item.review.approved = true;
    }
    assert_eq!(pending.len(), 3);
    let token = pending[0].review.token.clone();
    let tx = db.begin().await.unwrap();
    assert!(
        reviews::apply_with(&tx, &show, std::slice::from_ref(&token), true, None)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    let mut bad = pending.clone();
    bad[1].review.target = 2;
    assert!(review_local(&state, Some(&bad)).await.is_err());
    assert!(
        review_local(&state, Some(&[pending[0].clone(), pending[0].clone()]))
            .await
            .is_err()
    );
    assert_eq!(review_local(&state, None).await.unwrap().len(), 3);
    db.execute_unprepared("CREATE TRIGGER stop_review BEFORE INSERT ON episode_review WHEN (SELECT COUNT(*) FROM episode_review)>0 BEGIN SELECT RAISE(ABORT,'test rollback'); END;").await.unwrap();
    assert!(review_local(&state, Some(&pending)).await.is_err());
    db.execute_unprepared("DROP TRIGGER stop_review")
        .await
        .unwrap();
    assert_eq!(review_local(&state, None).await.unwrap().len(), 3);
    review_local(&state, Some(&pending)).await.unwrap();
    assert!(review_local(&state, None).await.unwrap().is_empty());
    assert!(review_local(&state, Some(&pending)).await.is_err());
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        3
    );
    let tx = db.begin().await.unwrap();
    reviews::apply_with(&tx, &show, &[token], false, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        2
    );
    db.execute_unprepared("UPDATE episodes SET title='Revised' WHERE episode_num=3")
        .await
        .unwrap();
    assert_eq!(
        seasons::load(&db).await.unwrap()["private"].confirmed.len(),
        1
    );
}

#[tokio::test]
async fn local_review_preserves_provider_evidence_and_marks_only_the_checked_position() {
    use crate::api::identity::{initialize, review_local};
    let (db, catalog) = primary_fixture().await;
    initialize(&db).await.unwrap();
    let state = crate::AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db,
    );
    let before = catalog.audit(&state.db).await.unwrap();
    let mut rows = review_local(&state, None).await.unwrap();
    rows[0].review.approved = true;
    review_local(&state, Some(&rows[..1])).await.unwrap();
    let after = catalog.audit(&state.db).await.unwrap();
    for (a, b) in before[0].items.iter().zip(&after[0].items) {
        if b.number == Some(1) {
            assert_eq!(a.status, "candidate");
            assert_eq!(b.status, "agrees");
            assert_eq!(b.current, Some(1));
        } else {
            assert_eq!(a.status, b.status);
            assert_eq!(a.current, b.current);
        }
        assert_eq!(a.mapped, b.mapped);
        assert_eq!(b.local_reviewed, b.number == Some(1));
    }
}

#[tokio::test]
async fn episode_guid_does_not_prevent_a_later_guide_review_or_undo() {
    use crate::api::identity::{
        confirmed, external, initialize, reviews, seasons, Item, Reference,
    };
    use sea_orm::{EntityTrait, TransactionTrait};
    let (db, catalog) = primary_fixture().await;
    initialize(&db).await.unwrap();
    let show = entity::plex_show::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    items[0].guids = serde_json::from_str(r#"[{"id":"tvdb://45"}]"#).unwrap();
    let mut snapshot = external::Snapshot::default();
    snapshot.observe(&show.rating_key, &items);
    let tx = db.begin().await.unwrap();
    snapshot.apply(&tx).await.unwrap();
    tx.commit().await.unwrap();
    let source = Reference::Plex {
        machine: &show.machine,
        section: &show.section,
        show: &show.rating_key,
        key: &items[0].rating_key,
    };
    let prior = confirmed(&db, source).await.unwrap();
    assert_eq!(prior.len(), 1);
    let links = seasons::load_with(&db, Some(&catalog)).await.unwrap();
    let token = links[&show.rating_key]
        .reviews
        .iter()
        .find(|r| r.target == 1)
        .unwrap()
        .token
        .clone();
    for approve in [true, false] {
        let tx = db.begin().await.unwrap();
        reviews::apply_with(
            &tx,
            &show,
            std::slice::from_ref(&token),
            approve,
            Some(&catalog),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let story = confirmed(&db, source).await.unwrap();
        assert_eq!(story.len(), 1);
        assert_eq!(story != prior, approve);
    }
}
