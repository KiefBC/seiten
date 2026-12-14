use super::*;
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use uuid::Uuid;

async fn value(db: &DatabaseConnection, sql: &str) -> String {
    db.query_one_raw(Statement::from_string(DbBackend::Sqlite, sql))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap()
}

async fn legacy(db: &DatabaseConnection) {
    db.get_schema_registry("entity::*").sync(db).await.unwrap();
    db.execute_unprepared(r#"
        INSERT INTO series(id,slug,title) VALUES(randomblob(16),'example','Example');
        INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,36,'canon','The Return','2024-01-02' FROM series;
        INSERT INTO plex_shows(rating_key,machine,section,title,slug,pinned,episodes,synced_at)
        VALUES ('show','server','section','Example','example',true,
            '[{"ratingKey":"item","parentIndex":2,"index":1,"title":"The Return","originallyAvailableAt":"2024-01-02"}]',
            '2024-02-01T00:00:00Z');
    "#).await.unwrap();
}

#[tokio::test]
async fn upgrade_verifies_a_restorable_backup_and_only_runs_once() {
    let dir = std::env::temp_dir().join(format!("seiten-{}", Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("legacy.sqlite");
    let db = Database::connect(format!("sqlite://{}?mode=rwc", path.display()))
        .await
        .unwrap();
    db.execute_unprepared("PRAGMA journal_mode=WAL")
        .await
        .unwrap();
    legacy(&db).await;
    let original = value(&db, "SELECT hex(id) FROM episodes").await;
    let backup = initialize(&db)
        .await
        .unwrap()
        .expect("upgrade must preserve the original");
    assert!(initialize(&db).await.unwrap().is_none());
    assert_eq!(value(&db, "SELECT hex(id) FROM episodes").await, original);
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM story_episode").await,
        "1"
    );
    let assigned = value(&db, LINKS).await;
    db.close().await.unwrap();
    let reopened = Database::connect(format!("sqlite://{}?mode=rw", path.display()))
        .await
        .unwrap();
    assert!(initialize(&reopened).await.unwrap().is_none());
    assert_eq!(value(&reopened, LINKS).await, assigned);
    reopened.close().await.unwrap();
    let copy = dir.join("restore.sqlite");
    std::fs::copy(&backup, &copy).unwrap();
    let restored = Database::connect(format!("sqlite://{}?mode=rw", copy.display()))
        .await
        .unwrap();
    assert_eq!(
        value(&restored, "SELECT hex(id) FROM episodes").await,
        original
    );
    assert_eq!(
        value(&restored, "SELECT slug FROM plex_shows WHERE pinned").await,
        "example"
    );
    assert_eq!(
        value(
            &restored,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name='story_episode'"
        )
        .await,
        "0"
    );
    restored.close().await.unwrap();
    std::fs::remove_file(copy).unwrap();
    std::fs::remove_file(backup).unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

const LINKS:&str = "SELECT group_concat(story_episode_id, ',') FROM
    (SELECT p.story_episode_id FROM current_identity i JOIN decision_part p ON p.decision_id=i.decision_id
    ORDER BY i.source_episode_id)";

async fn migrated() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    db
}

#[tokio::test]
async fn retry_after_invalid_inventory_rolls_back_the_entire_expansion() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared("UPDATE plex_shows SET episodes='bad'")
        .await
        .unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(value(&db,"SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name IN ('source_entry','story_episode','identity_migration')").await,"0");
    assert_eq!(value(&db, "SELECT title FROM episodes").await, "The Return");
    db.execute_unprepared("UPDATE plex_shows SET episodes='[]'")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM story_episode").await,
        "1"
    );
}

#[tokio::test]
async fn scoped_plex_links_need_independent_evidence_and_preserve_pins() {
    let db = migrated().await;
    let linked = value(&db, LINKS).await;
    let (first, second) = linked.split_once(',').unwrap();
    assert_eq!(first, second);
    assert!(Uuid::parse_str(first).is_ok());
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    write_show(&tx, &show).await.unwrap();
    show.pinned = false;
    show.slug = None;
    write_show(&tx, &show).await.unwrap();
    show.section = "second".into();
    show.slug = Some("example".into());
    show.episodes =
        r#"[{"ratingKey":"item","parentIndex":2,"index":1,"title":"The Return"}]"#.into();
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(value(&db, LINKS).await, linked);
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM identity_decision").await,
        "3"
    );
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM mapping_rule WHERE origin='manual'"
        )
        .await,
        "1"
    );
    assert_eq!(
        value(
            &db,
            "SELECT state FROM identity_decision WHERE reason='missing_date'"
        )
        .await,
        "candidate"
    );
}

#[tokio::test]
async fn replacement_guide_claims_keep_story_ids_and_replays_do_not_grow_history() {
    let db = migrated().await;
    let before = value(&db, LINKS).await;
    let show = series::Entity::find().one(&db).await.unwrap().unwrap();
    let mut ep = episode::Entity::find().one(&db).await.unwrap().unwrap();
    ep.id = Uuid::new_v4();
    ep.episode_type = episode::EpisodeType::Filler;
    for _ in 0..2 {
        let tx = db.begin().await.unwrap();
        write_guide(&tx, &show, vec![ep.clone()], HashMap::new())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(value(&db, LINKS).await, before);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM classification_claim"
        )
        .await,
        "2"
    );
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM identity_decision").await,
        "2"
    );
    assert_eq!(value(&db,"SELECT normalized_label FROM classification_claim c JOIN source_episode s ON s.id=c.source_episode_id AND s.revision_id=c.revision_id").await,"filler");
}

#[tokio::test]
async fn changed_strong_id_stays_in_review_on_repeated_refresh() {
    let db = migrated().await;
    let show = series::Entity::find().one(&db).await.unwrap().unwrap();
    let mut ep = episode::Entity::find().one(&db).await.unwrap().unwrap();
    for id in [1, 2, 2] {
        ep.anidb_id = Some(id);
        let tx = db.begin().await.unwrap();
        write_guide(&tx, &show, vec![ep.clone()], HashMap::new())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(value(&db,"SELECT state FROM identity_decision d JOIN current_identity i ON d.id=i.decision_id JOIN source_episode s ON s.id=i.source_episode_id WHERE s.key_kind='guide_number'").await,"conflict");
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM story_episode").await,
        "1"
    );
}

#[tokio::test]
async fn ambiguous_plex_destinations_and_repeated_guide_numbers_are_held() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared(r#"
        INSERT INTO episodes(id,show_id,episode_num,episode_type,title)
            SELECT randomblob(16),id,37,'canon','Repeat' FROM series;
        INSERT INTO episodes(id,show_id,episode_num,episode_type,title)
            SELECT randomblob(16),id,37,'filler','Repeat' FROM series;
        UPDATE plex_shows SET episodes=json_insert(episodes,'$[#]',json_object(
            'ratingKey','other','parentIndex',2,'index',2,'title','The Return','originallyAvailableAt','2024-01-02'));
    "#).await.unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM episodes").await,
        "3"
    );
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM story_episode").await,
        "1"
    );
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM identity_decision WHERE state='conflict'"
        )
        .await,
        "3"
    );
}

#[tokio::test]
async fn a_missing_guide_can_be_populated_later_without_changing_the_pin() {
    let db = migrated().await;
    let mut linked = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    linked.slug = Some("future".into());
    let tx = db.begin().await.unwrap();
    write_show(&tx, &linked).await.unwrap();
    let mut guide = series::Entity::find().one(&tx).await.unwrap().unwrap();
    guide.slug = "future".into();
    let ep = episode::Entity::find().one(&tx).await.unwrap().unwrap();
    write_guide(&tx, &guide, vec![ep], HashMap::new())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM story_episode").await,
        "2"
    );
}

#[tokio::test]
async fn bulk_import_retains_holes_and_leaves_unlinked_items_unassigned() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared(r#"
        DELETE FROM episodes;
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5947)
        INSERT INTO episodes(id,show_id,episode_num,episode_type,title)
            SELECT randomblob(16),id,i,'canon','Episode '||i FROM n,series WHERE i<>9;
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<8224)
        UPDATE plex_shows SET pinned=0,slug=NULL,episodes=(
            SELECT json_group_array(json_object('ratingKey',cast(i as text),'index',i,'parentIndex',1)) FROM n
        );
    "#).await.unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM story_episode").await,
        "5946"
    );
    assert_eq!(value(&db,"SELECT CAST(count(*) AS TEXT) FROM episode_position WHERE ordering='absolute' AND number=9").await,"0");
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM identity_decision WHERE state='candidate'"
        )
        .await,
        "8224"
    );
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM current_identity").await,
        "14170"
    );
}

#[tokio::test]
async fn publication_and_legacy_snapshot_roll_back_together() {
    let db = migrated().await;
    let before = value(&db, LINKS).await;
    let tx = db.begin().await.unwrap();
    tx.execute_unprepared("DELETE FROM plex_shows")
        .await
        .unwrap();
    let sections = [super::super::plex::Section {
        key: "section".into(),
        title: "Animation".into(),
        kind: "show".into(),
    }];
    sync_library(&tx, "server", &sections).await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(value(&db, LINKS).await, before);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(available AS TEXT) FROM source_episode WHERE source_key='item'"
        )
        .await,
        "1"
    );
    let tx = db.begin().await.unwrap();
    tx.execute_unprepared("DELETE FROM plex_shows")
        .await
        .unwrap();
    sync_library(&tx, "server", &sections).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        value(
            &db,
            "SELECT CAST(available AS TEXT) FROM source_episode WHERE source_key='item'"
        )
        .await,
        "0"
    );
    assert_eq!(value(&db, LINKS).await, before);
}

#[tokio::test]
async fn confirmed_read_is_scoped_and_does_not_expose_retired_or_blocked_links() {
    let db = migrated().await;
    let plex = Reference::Plex {
        machine: "server",
        section: "section",
        show: "show",
        key: "item",
    };
    let guide = Reference::Guide {
        slug: "example",
        number: 36,
    };
    let story = confirmed(&db, guide).await.unwrap();
    assert_eq!(story.len(), 1);
    assert_eq!(confirmed(&db, plex).await.unwrap(), story);
    assert!(confirmed(
        &db,
        Reference::Plex {
            machine: "other",
            section: "section",
            show: "show",
            key: "item"
        }
    )
    .await
    .unwrap()
    .is_empty());
    db.execute_unprepared("UPDATE source_episode SET available=0 WHERE source_key='item'")
        .await
        .unwrap();
    assert!(confirmed(&db, plex).await.unwrap().is_empty());
    db.execute_unprepared("
        INSERT INTO identity_decision(id,source_episode_id,state,origin,reason,revision_id,predecessor)
        SELECT 'manual-block',s.id,'blocked','manual','unlink',s.revision_id,c.decision_id
        FROM source_episode s JOIN current_identity c ON c.source_episode_id=s.id WHERE s.source_key='item';
        UPDATE current_identity SET decision_id='manual-block'
            WHERE source_episode_id=(SELECT id FROM source_episode WHERE source_key='item');
    ").await.unwrap();
    let tx = db.begin().await.unwrap();
    write_show(
        &tx,
        &plex_show::Entity::find().one(&tx).await.unwrap().unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(confirmed(&db, plex).await.unwrap().is_empty());
    assert_eq!(confirmed(&db, guide).await.unwrap(), story);
}

#[tokio::test]
async fn future_schema_and_crossed_pointers_are_rejected() {
    let db = migrated().await;
    let result=db.execute_unprepared("UPDATE current_identity SET decision_id=(SELECT decision_id FROM current_identity LIMIT 1)").await;
    assert!(result.is_err());
    db.execute_unprepared("INSERT INTO identity_migration(version) VALUES(99)")
        .await
        .unwrap();
    assert!(initialize(&db).await.is_err());
}

#[tokio::test]
async fn conflicting_episode_metadata_does_not_reuse_an_established_guide_id() {
    let db = migrated().await;
    let show = series::Entity::find().one(&db).await.unwrap().unwrap();
    let mut ep = episode::Entity::find().one(&db).await.unwrap().unwrap();
    ep.title = Some("Different work".into());
    ep.airdate = None;
    let tx = db.begin().await.unwrap();
    write_guide(&tx, &show, vec![ep], HashMap::new())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(value(&db,"SELECT state FROM current_identity i JOIN identity_decision d ON d.id=i.decision_id JOIN source_episode s ON s.id=i.source_episode_id WHERE s.key_kind='guide_number'").await,"conflict");
}

#[tokio::test]
async fn failed_backup_verification_stops_before_legacy_schema_sync() {
    let dir = std::env::temp_dir().join(format!("seiten backup {}", Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("invalid.sqlite");
    let db = Database::connect(format!("sqlite://{}?mode=rwc", path.display()))
        .await
        .unwrap();
    db.execute_unprepared(
        "
        PRAGMA foreign_keys=OFF;
        CREATE TABLE parent (id INTEGER PRIMARY KEY);
        CREATE TABLE child (id INTEGER REFERENCES parent(id));
        INSERT INTO child VALUES(5);
        PRAGMA foreign_keys=ON;
    ",
    )
    .await
    .unwrap();
    let err = initialize(&db).await.unwrap_err();
    assert!(err.to_string().contains("integrity check"), "{err}");
    assert_eq!(value(&db,"SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name IN ('series','identity_migration')").await,"0");
    assert_eq!(value(&db, "SELECT CAST(id AS TEXT) FROM child").await, "5");
    db.close().await.unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(
        std::fs::read_dir(&dir).unwrap().next().is_none(),
        "failed backup must not appear as a verified snapshot"
    );
    std::fs::remove_dir(dir).unwrap();
}

#[tokio::test]
async fn losing_metadata_temporarily_cannot_silently_reassign_a_plex_key() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared(
        "INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,37,'canon','Another','2024-01-09' FROM series",
    )
    .await
    .unwrap();
    initialize(&db).await.unwrap();
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    for inventory in [
        r#"[{"ratingKey":"item","parentIndex":2,"index":1}]"#,
        r#"[{"ratingKey":"item","parentIndex":2,"index":2,"title":"Another","originallyAvailableAt":"2024-01-09"}]"#,
    ] {
        show.episodes = inventory.into();
        let tx = db.begin().await.unwrap();
        write_show(&tx, &show).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert!(confirmed(
        &db,
        Reference::Plex {
            machine: "server",
            section: "section",
            show: "show",
            key: "item"
        }
    )
    .await
    .unwrap()
    .is_empty());
}

#[tokio::test]
async fn changed_guide_edition_cannot_inherit_an_existing_story() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared("UPDATE series SET anidb_id=123")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    let mut show = series::Entity::find().one(&db).await.unwrap().unwrap();
    show.anidb_id = Some(456);
    let tx = db.begin().await.unwrap();
    sync_guide(&tx, &show, HashMap::new()).await.unwrap();
    tx.commit().await.unwrap();
    assert!(confirmed(
        &db,
        Reference::Guide {
            slug: "example",
            number: 36
        }
    )
    .await
    .unwrap()
    .is_empty());
}

#[tokio::test]
async fn provider_upgrade_preserves_v1_ids_and_backs_up_the_previous_schema() {
    let dir = std::env::temp_dir().join(format!("seiten-{}", Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("v1.sqlite");
    let db = Database::connect(format!("sqlite://{}?mode=rwc", path.display()))
        .await
        .unwrap();
    legacy(&db).await;
    let tx = db.begin().await.unwrap();
    backfill(&db, &tx).await.unwrap();
    tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(1)")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let before = value(&db, LINKS).await;
    let backup = initialize(&db)
        .await
        .unwrap()
        .expect("v1 upgrade needs a backup");
    assert_eq!(value(&db, LINKS).await, before);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(max(version) AS TEXT) FROM identity_migration"
        )
        .await,
        migration::LATEST.to_string()
    );
    assert!(initialize(&db).await.unwrap().is_none());
    let old = Database::connect(format!("sqlite://{}?mode=ro", backup.display()))
        .await
        .unwrap();
    assert_eq!(value(&old, LINKS).await, before);
    assert_eq!(
        value(
            &old,
            "SELECT CAST(max(version) AS TEXT) FROM identity_migration"
        )
        .await,
        "1"
    );
    old.close().await.unwrap();
    db.close().await.unwrap();
    std::fs::remove_file(backup).unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

const MAPPINGS: &str = r#"{"version":1,"rules":[
    {"provider":"tvdb","entry":"74796","order":"aired","season":17,"start":13,"end":15,"kind":"range","guide":"example","target":35},
    {"provider":"anilist","entry":"159322","order":"absolute","start":1,"end":13,"kind":"range","guide":"example","target":36},
    {"provider":"anidb","entry":"17765","order":"absolute","start":1,"kind":"exception","guide":"example","target":36},
    {"provider":"mal","entry":"53998","order":"absolute","start":1,"kind":"manual_episode","guide":"example","target":36}
]}"#;

#[tokio::test]
async fn provider_rules_share_a_story_without_inventing_missing_positions() {
    let db = migrated().await;
    let story = confirmed(
        &db,
        Reference::Guide {
            slug: "example",
            number: 36,
        },
    )
    .await
    .unwrap();
    let count = "SELECT CAST(count(*) AS TEXT) FROM identity_decision";
    providers::replace(&db, MAPPINGS).await.unwrap();
    let external = "SELECT CAST(count(*) AS TEXT) FROM source_episode s JOIN current_identity c ON c.source_episode_id=s.id JOIN decision_part p ON p.decision_id=c.decision_id WHERE s.key_kind='provider_position'";
    assert_eq!(value(&db, external).await, "4");
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM story_episode").await,
        "1"
    );
    let before = value(&db, count).await;
    let mut config: serde_json::Value = serde_json::from_str(MAPPINGS).unwrap();
    config["rules"].as_array_mut().unwrap().reverse();
    providers::replace(&db, &config.to_string()).await.unwrap();
    assert_eq!(value(&db, count).await, before);
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM provider_rule").await,
        "4"
    );
    assert_eq!(
        value(&db, "SELECT story_episode_id FROM decision_part LIMIT 1").await,
        story[0].to_string()
    );
}

const PROVIDER_CONFIRMED:&str="SELECT CAST(count(*) AS TEXT) FROM source_episode s JOIN current_identity c ON c.source_episode_id=s.id JOIN decision_part p ON p.decision_id=c.decision_id WHERE s.available=1 AND s.key_kind='provider_position'";

#[tokio::test]
async fn saved_provider_rules_recheck_guide_evidence_inside_refresh_transaction() {
    let db = migrated().await;
    providers::replace(&db, MAPPINGS).await.unwrap();
    let show = series::Entity::find().one(&db).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    tx.execute_unprepared("INSERT INTO episodes(id,show_id,episode_num,episode_type,title) SELECT randomblob(16),id,37,'canon','Next' FROM series").await.unwrap();
    sync_guide(&tx, &show, HashMap::new()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "6");
    let tx = db.begin().await.unwrap();
    tx.execute_unprepared("UPDATE episodes SET title='Reused',airdate=NULL WHERE episode_num=36")
        .await
        .unwrap();
    sync_guide(&tx, &show, HashMap::new()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "2");
}

#[tokio::test]
async fn snapshot_rejects_malformed_or_unbounded_input_and_rolls_back_failed_publication() {
    let db = migrated().await;
    providers::replace(&db, MAPPINGS).await.unwrap();
    let before = value(&db, LINKS).await;
    for bad in [
        MAPPINGS.replace("aired", "unknown"),
        MAPPINGS.replace("tvdb", "plex"),
        MAPPINGS.replace("\"end\":15", "\"end\":2147483647"),
        MAPPINGS.replace("\"end\":15", "\"end\":100020"),
        MAPPINGS.replace("\"season\":17", "\"season\":0"),
        MAPPINGS.replace("\"version\":1", "\"version\":2"),
        MAPPINGS.replace("\"target\":35", "\"typo\":35"),
    ] {
        assert!(providers::replace(&db, &bad).await.is_err());
    }
    db.execute_unprepared("CREATE TRIGGER fail_publish BEFORE INSERT ON identity_decision BEGIN SELECT RAISE(ABORT,'interrupted import'); END").await.unwrap();
    assert!(
        providers::replace(&db, &MAPPINGS.replace("\"target\":35", "\"target\":45"))
            .await
            .is_err()
    );
    assert_eq!(value(&db, LINKS).await, before);
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "4");
}

#[tokio::test]
async fn manual_block_and_conflicting_tracker_entries_leave_other_providers_alone() {
    let db = migrated().await;
    let mut config: serde_json::Value = serde_json::from_str(MAPPINGS).unwrap();
    let rules = config["rules"].as_array_mut().unwrap();
    rules.push(serde_json::json!({"provider":"tvdb","entry":"74796","order":"aired","season":17,"start":14,"kind":"block"}));
    rules.push(serde_json::json!({"provider":"anilist","entry":"duplicate","order":"absolute","start":1,"kind":"exception","guide":"example","target":36}));
    providers::replace(&db, &config.to_string()).await.unwrap();
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "2");
    assert_eq!(value(&db,"SELECT CAST(count(*) AS TEXT) FROM identity_decision WHERE state='blocked' AND origin='manual'").await,"1");
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM identity_decision WHERE reason='duplicate_target'"
        )
        .await,
        "2"
    );
    providers::replace(&db, MAPPINGS).await.unwrap();
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "4");
    providers::replace(&db, r#"{"version":1,"rules":[]}"#)
        .await
        .unwrap();
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "0");
    assert_eq!(
        value(&db, "SELECT COUNT(*) || '' FROM current_guide").await,
        "1"
    );
}

#[tokio::test]
async fn cross_provider_lookups_are_scoped_by_entry_order_and_active_decision() {
    use crate::api::resolver::{Entry, Order, Position, Provider};
    let db = migrated().await;
    providers::replace(&db, MAPPINGS).await.unwrap();
    let story = confirmed(
        &db,
        Reference::Plex {
            machine: "server",
            section: "section",
            show: "show",
            key: "item",
        },
    )
    .await
    .unwrap();
    let position = Position {
        entry: Entry {
            provider: Provider::Tvdb,
            key: "74796",
        },
        order: Order::Aired(17),
        number: 14,
    };
    let refs = providers::for_story(&db, story[0]).await.unwrap();
    assert_eq!(refs.len(), 4);
    assert!(refs.iter().any(|r| r.position() == position));
    for r in &refs {
        assert_eq!(
            confirmed(&db, Reference::Provider(r.position()))
                .await
                .unwrap(),
            story
        );
    }
    for unmatched in [
        Position {
            entry: Entry {
                key: "different",
                ..position.entry
            },
            ..position
        },
        Position {
            order: Order::Scene(17),
            ..position
        },
        Position {
            order: Order::Aired(1),
            ..position
        },
        Position {
            number: 15,
            ..position
        },
    ] {
        assert!(confirmed(&db, Reference::Provider(unmatched))
            .await
            .unwrap()
            .is_empty());
    }
    providers::replace(&db, r#"{"version":1,"rules":[]}"#)
        .await
        .unwrap();
    assert!(providers::for_story(&db, story[0])
        .await
        .unwrap()
        .is_empty());
    assert!(confirmed(&db, Reference::Provider(position))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn established_story_requires_manual_correction_and_never_merges() {
    use crate::api::resolver::{Entry, Order, Position, Provider};
    let db = migrated().await;
    db.execute_unprepared("INSERT INTO episodes(id,show_id,episode_num,episode_type,title) SELECT randomblob(16),id,37,'canon','Next' FROM series").await.unwrap();
    let tx = db.begin().await.unwrap();
    sync_guide(
        &tx,
        &series::Entity::find().one(&tx).await.unwrap().unwrap(),
        HashMap::new(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let pos = Reference::Provider(Position {
        entry: Entry {
            provider: Provider::AniDb,
            key: "17765",
        },
        order: Order::Absolute,
        number: 1,
    });
    let one = r#"{"version":1,"rules":[{"provider":"anidb","entry":"17765","order":"absolute","start":1,"kind":"exception","guide":"example","target":36}]}"#;
    providers::replace(&db, one).await.unwrap();
    let original = confirmed(&db, pos).await.unwrap();
    assert_eq!(original.len(), 1);
    let changed = one.replace("36", "37");
    for json in [r#"{"version":1,"rules":[]}"#, &changed, &changed] {
        providers::replace(&db, json).await.unwrap();
        assert!(confirmed(&db, pos).await.unwrap().is_empty());
    }
    providers::replace(&db, &changed.replace("exception", "manual_episode"))
        .await
        .unwrap();
    let next = confirmed(
        &db,
        Reference::Guide {
            slug: "example",
            number: 37,
        },
    )
    .await
    .unwrap();
    assert_eq!(confirmed(&db, pos).await.unwrap(), next);
    assert_ne!(original, next);
    assert_eq!(
        value(&db, "SELECT COUNT(*) || '' FROM story_episode").await,
        "2"
    );
}

#[tokio::test]
async fn refreshing_an_unrelated_guide_does_not_republish_provider_positions() {
    let db = migrated().await;
    providers::replace(&db, MAPPINGS).await.unwrap();
    db.execute_unprepared("INSERT INTO series(id,slug,title) VALUES(randomblob(16),'other','Other');
        CREATE TRIGGER unrelated_update BEFORE UPDATE ON source_episode WHEN OLD.key_kind='provider_position'
        BEGIN SELECT RAISE(ABORT,'unrelated provider write'); END").await.unwrap();
    let other = series::Entity::find()
        .filter(series::Column::Slug.eq("other"))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let tx = db.begin().await.unwrap();
    sync_guide(&tx, &other, HashMap::new()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "4");
}

#[tokio::test]
async fn one_piece_split_ranges_and_special_round_trip_through_the_database() {
    use crate::api::resolver::{Entry, Order, Position, Provider};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(
        "INSERT INTO series(id,slug,title) VALUES(randomblob(16),'one-piece','One Piece');
        WITH guide(n) AS (VALUES (589),(590),(591),(628))
        INSERT INTO episodes(id,show_id,episode_num,episode_type,title)
        SELECT randomblob(16),series.id,n,'unknown','Guide ' || n FROM series, guide;",
    )
    .await
    .unwrap();
    initialize(&db).await.unwrap();
    providers::replace(&db,r#"{"version":1,"rules":[
        {"provider":"tvdb","entry":"81797","order":"aired","season":16,"kind":"range","start":1,"end":11,"guide":"one-piece","target":579},
        {"provider":"tvdb","entry":"81797","order":"aired","season":0,"kind":"exception","start":39,"guide":"one-piece","target":590},
        {"provider":"tvdb","entry":"81797","order":"aired","season":16,"kind":"range","start":12,"end":49,"guide":"one-piece","target":591}
    ]}"#).await.unwrap();
    for (season, number, guide) in [(16, 11, 589), (0, 39, 590), (16, 12, 591), (16, 49, 628)] {
        let source = Position {
            entry: Entry {
                provider: Provider::Tvdb,
                key: "81797",
            },
            order: Order::Aired(season),
            number,
        };
        let ids = confirmed(
            &db,
            Reference::Guide {
                slug: "one-piece",
                number: guide,
            },
        )
        .await
        .unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(
            confirmed(&db, Reference::Provider(source)).await.unwrap(),
            ids
        );
        let back = providers::for_story(&db, ids[0]).await.unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].position(), source);
    }
    assert_eq!(value(&db, PROVIDER_CONFIRMED).await, "4");
}

#[tokio::test]
async fn upgrade_from_v2_keeps_provider_decisions_and_adds_season_scope() {
    let db = migrated().await;
    providers::replace(&db, MAPPINGS).await.unwrap();
    let links = value(&db, LINKS).await;
    remove_scanner_tables(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE episode_binding; DROP TABLE IF EXISTS episode_review; DROP TABLE IF EXISTS season_guide; DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>2"),
    )
    .await
    .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        value(
            &db,
            "SELECT CAST(MAX(version) AS TEXT) FROM identity_migration"
        )
        .await,
        migration::LATEST.to_string()
    );
    assert_eq!(value(&db, LINKS).await, links);
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM season_guide").await,
        "0"
    );
}

async fn bleach_db() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
      INSERT INTO series(id,slug,title,anidb_id) VALUES
        (randomblob(16),'bleach','Bleach',2369),
        (randomblob(16),'bleach-thousand-year-blood-war','Bleach TYBW',15449);
      INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,1,'canon','Original','2004-10-05' FROM series WHERE slug='bleach';
      WITH g(n,t,k) AS (VALUES(1,'First','canon'),(13,'Thirteen','filler'),(14,'Next','anime_canon'),
        (26,'Second','mixed'),(27,'Third','canon'),(40,'Forty','canon'),(41,'Fourth','canon'),(50,'End','canon'))
      INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
        SELECT randomblob(16),id,n,k,t,'2023-01-01' FROM series,g WHERE slug!='bleach';
      INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at)
        VALUES ('show','server','section','Bleach',2004,'bleach',true,
        '[{"ratingKey":"original","parentIndex":1,"index":1,"title":"Original","originallyAvailableAt":"2004-10-05"},
          {"ratingKey":"first","parentIndex":17,"index":1,"title":"First"},
          {"ratingKey":"13","parentIndex":17,"index":13,"title":"Thirteen"},
          {"ratingKey":"14","parentIndex":17,"index":14,"title":"Next"},
          {"ratingKey":"26","parentIndex":17,"index":26,"title":"Second"},
          {"ratingKey":"27","parentIndex":17,"index":27,"title":"Third"},
          {"ratingKey":"40","parentIndex":17,"index":40,"title":"Forty","originallyAvailableAt":"2023-01-02"},
          {"ratingKey":"41","parentIndex":17,"index":41,"title":"Fourth"},
          {"ratingKey":"50","parentIndex":17,"index":50,"title":"End"},
          {"ratingKey":"51","parentIndex":17,"index":51,"title":"Original","originallyAvailableAt":"2004-10-05"}]',
        '2026-12-01T00:00:00Z');
    "#).await.unwrap();
    initialize(&db).await.unwrap();
    db
}

const TYBW: &str = "bleach-thousand-year-blood-war";

#[tokio::test]
async fn bleach_season_link_preserves_primary_pin_and_guide_local_episode_identity() {
    let db = bleach_db().await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 17, Some((TYBW, 1))).await.unwrap();
    tx.commit().await.unwrap();
    let original = confirmed(
        &db,
        Reference::Guide {
            slug: "bleach",
            number: 1,
        },
    )
    .await
    .unwrap();
    for (n, key) in [
        (1, "first"),
        (13, "13"),
        (14, "14"),
        (26, "26"),
        (27, "27"),
        (40, "40"),
        (41, "41"),
        (50, "50"),
    ] {
        let expected = confirmed(
            &db,
            Reference::Guide {
                slug: TYBW,
                number: n,
            },
        )
        .await
        .unwrap();
        assert_eq!(expected.len(), 1);
        assert_ne!(expected, original);
        assert_eq!(
            confirmed(
                &db,
                Reference::Plex {
                    machine: "server",
                    section: "section",
                    show: "show",
                    key
                }
            )
            .await
            .unwrap(),
            expected
        );
    }
    assert!(confirmed(
        &db,
        Reference::Plex {
            machine: "server",
            section: "section",
            show: "show",
            key: "51"
        }
    )
    .await
    .unwrap()
    .is_empty());
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 17, Some((TYBW, 1))).await.unwrap();
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM mapping_rule WHERE source_order='plex'"
        )
        .await,
        "1"
    );
    assert_eq!(
        value(&db, "SELECT slug FROM plex_shows WHERE pinned").await,
        "bleach"
    );
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 17, None).await.unwrap();
    tx.commit().await.unwrap();
    assert!(confirmed(
        &db,
        Reference::Plex {
            machine: "server",
            section: "section",
            show: "show",
            key: "14"
        }
    )
    .await
    .unwrap()
    .is_empty());
}

#[tokio::test]
async fn bleach_audit_keeps_tracker_resets_separate_from_guide_numbers() {
    let db = bleach_db().await;
    let fribb=br#"[{"anidb_id":2369,"tvdb_id":74796},{"anidb_id":15449,"tvdb_id":74796},{"anidb_id":17765,"tvdb_id":74796},{"anidb_id":18220,"tvdb_id":74796},{"anidb_id":19079,"tvdb_id":74796}]"#;
    let xml=br#"<anime-list><anime anidbid="2369" tvdbid="74796"/><anime anidbid="15449" tvdbid="74796"/><anime anidbid="17765" tvdbid="74796"/><anime anidbid="18220" tvdbid="74796"/><anime anidbid="19079" tvdbid="74796"/></anime-list>"#;
    let feeds=br#"{"$meta":{"schema_version":"3.0.3","generated_on":"2026-12-13T15:20:06Z"},
    "tvdb_show:74796:s17":{"anidb:15449:R":{"1-13":"1-13"},"anidb:17765:R":{"14-26":"1-13"},"anidb:18220:R":{"27-40":"1-14"},"anidb:19079:R":{"41-50":"1-10"},"anilist:159322":{"14-26":"1-13"}}}"#;
    let catalog = automatic::Catalog::parse(fribb, xml, feeds).unwrap();
    let pinned = catalog.audit(&db).await.unwrap();
    assert_eq!(pinned[0].items[3].status, "other_part");
    db.execute_unprepared("UPDATE plex_shows SET pinned=0")
        .await
        .unwrap();
    let preview = catalog.audit(&db).await.unwrap();
    let item = &preview[0].items[3];
    assert_eq!(item.status, "candidate");
    assert_eq!(item.mapped, Some(14));
    assert_eq!(item.mapped_guide.as_deref(), Some(TYBW));
    assert_eq!(item.anilist, Some((159322, 1)));
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 17, Some((TYBW, 1))).await.unwrap();
    tx.commit().await.unwrap();
    let applied = catalog.audit(&db).await.unwrap();
    for (i, (number, aid, local)) in [
        (1, 15449, 1),
        (13, 15449, 13),
        (14, 17765, 1),
        (26, 17765, 13),
        (27, 18220, 1),
        (40, 18220, 14),
        (41, 19079, 1),
        (50, 19079, 10),
    ]
    .into_iter()
    .enumerate()
    {
        let item = &applied[0].items[i + 1];
        assert_eq!(item.status, "agrees");
        assert_eq!(item.current, Some(number));
        assert_eq!(item.current_guide.as_deref(), Some(TYBW));
        assert_eq!(item.mapped, Some(number));
        assert_eq!(item.anidb, Some((aid, local)));
    }
}

#[tokio::test]
async fn secondary_guide_refresh_keeps_reviewed_provider_links_and_holds_changed_evidence() {
    let db = bleach_db().await;
    let config = MAPPINGS
        .replace("example", TYBW)
        .replace("\"target\":35", "\"target\":13")
        .replace("\"target\":36", "\"target\":14");
    providers::replace(&db, &config).await.unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let guide = series::Entity::find()
        .filter(series::Column::Slug.eq(TYBW))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 17, Some((TYBW, 1))).await.unwrap();
    tx.commit().await.unwrap();
    let plex = || Reference::Plex {
        machine: "server",
        section: "section",
        show: "show",
        key: "14",
    };
    let story = confirmed(&db, plex()).await.unwrap();
    assert_eq!(story.len(), 1);
    assert_eq!(providers::for_story(&db, story[0]).await.unwrap().len(), 4);
    let items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    for (update, kind) in [
        ("episode_type='mixed'", EpisodeType::Mixed),
        (
            "title='Different',airdate='2025-01-01'",
            EpisodeType::Unknown,
        ),
    ] {
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!(
            "UPDATE episodes SET {update} WHERE episode_num=14"
        ))
        .await
        .unwrap();
        sync_guide(&tx, &guide, HashMap::new()).await.unwrap();
        tx.commit().await.unwrap();
        let routes = seasons::load(&db).await.unwrap().remove("show").unwrap();
        assert_eq!(routes.classify(&items, &[])[3].kind, kind);
        if kind == EpisodeType::Mixed {
            assert_eq!(confirmed(&db, plex()).await.unwrap(), story);
            assert_eq!(providers::for_story(&db, story[0]).await.unwrap().len(), 4);
        } else {
            assert!(confirmed(&db, plex()).await.unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn season_offsets_do_not_claim_a_story_twice_or_cross_library_sections() {
    let db = bleach_db().await;
    db.execute_unprepared(r#"UPDATE plex_shows SET episodes=json_insert(episodes,'$[#]',json('{"ratingKey":"extra","parentIndex":18,"index":1,"title":"Next"}'))"#).await.unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 18, Some((TYBW, 14)))
        .await
        .unwrap();
    let routes = seasons::load(&tx).await.unwrap().remove("show").unwrap();
    assert_eq!(
        routes.classify(&items, &[]).last().unwrap().absolute,
        Some(14)
    );
    seasons::set(&tx, &show, 17, Some((TYBW, 1))).await.unwrap();
    let routes = seasons::load(&tx).await.unwrap().remove("show").unwrap();
    let rows = routes.classify(&items, &[]);
    assert_eq!(rows[3].absolute, None);
    assert_eq!(rows.last().unwrap().absolute, None);
    assert_eq!(rows[2].absolute, Some(13));
    tx.execute_unprepared("UPDATE plex_shows SET section='other'")
        .await
        .unwrap();
    assert!(seasons::load(&tx).await.unwrap().is_empty());
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn reviewed_bleach_entries_restart_at_one_without_collapsing_their_identities() {
    use crate::api::resolver::{Entry, Order, Position, Provider};
    let db = bleach_db().await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 17, Some((TYBW, 1))).await.unwrap();
    tx.commit().await.unwrap();
    let parts = [
        ("15449", 1, 13, "first"),
        ("17765", 14, 13, "14"),
        ("18220", 27, 14, "27"),
        ("19079", 41, 10, "41"),
    ];
    let rules: Vec<_> = parts
        .iter()
        .map(|(id, start, length, _)| {
            serde_json::json!({
                "provider":"anidb","entry":id,"order":"absolute","start":1,"end":length,
                "kind":"range","guide":TYBW,"target":start
            })
        })
        .collect();
    let config = serde_json::json!({"version":1,"rules":rules}).to_string();
    providers::replace(&db, &config).await.unwrap();
    let mut unique = std::collections::HashSet::new();
    for (aid, number, _, key) in parts {
        let provider = Reference::Provider(Position {
            entry: Entry {
                provider: Provider::AniDb,
                key: aid,
            },
            order: Order::Absolute,
            number: 1,
        });
        let story = confirmed(&db, provider).await.unwrap();
        assert_eq!(story.len(), 1);
        assert!(unique.insert(story[0]));
        assert_eq!(
            story,
            confirmed(&db, Reference::Guide { slug: TYBW, number })
                .await
                .unwrap()
        );
        assert_eq!(
            story,
            confirmed(
                &db,
                Reference::Plex {
                    machine: "server",
                    section: "section",
                    show: "show",
                    key
                }
            )
            .await
            .unwrap()
        );
    }
}

async fn hunter_db() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
    INSERT INTO series(id,slug,title,anidb_id) VALUES(randomblob(16),'hunter-x-hunter','Hunter × Hunter (2011)',8550);
    WITH g(n,t,d,k) AS (VALUES
     (26,'Then × And × After','2012-04-08','filler'),(27,'Arena','2012-04-15','canon'),
     (108,'Gungi × Of × Komugi','2013-12-11','canon'),(135,'This Day × And × This Moment','2014-06-25','canon'),
     (136,'Homecoming × And × Real Name','2014-07-02','canon'),
     (137,'Debate × Among × Zodiacs','2014-07-09','canon'),
     (142,'Needle × And × Debt','2014-08-13','canon'),(148,'Past × And × Future','2014-09-24','canon'))
    INSERT INTO episodes(id,show_id,episode_num,title,airdate,episode_type)
        SELECT randomblob(16),id,n,t,d,k FROM series,g;
    INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at)
        VALUES ('show','server','section','Hunter x Hunter',2011,'hunter-x-hunter',true,
        '[{"ratingKey":"26","parentIndex":1,"index":26,"title":"Then × And × After","originallyAvailableAt":"2012-04-15"},
          {"ratingKey":"27","parentIndex":1,"index":27,"title":"Arena","originallyAvailableAt":"2012-04-15"},
          {"ratingKey":"108","parentIndex":2,"index":50,"title":"Komugi × And × Gungi","originallyAvailableAt":"2013-12-10"},
          {"ratingKey":"135","parentIndex":2,"index":77,"title":"This Person x And x This Moment","originallyAvailableAt":"2014-06-24"},
          {"ratingKey":"136","parentIndex":2,"index":78,"title":"Homecoming x And x True Name","originallyAvailableAt":"2014-07-01"},
          {"ratingKey":"137","parentIndex":3,"index":1,"title":"Debate x Among x Zodiacs","originallyAvailableAt":"2014-07-08"},
          {"ratingKey":"142","parentIndex":3,"index":6,"title":"Needles x And x Debt","originallyAvailableAt":"2014-08-12"},
          {"ratingKey":"148","parentIndex":3,"index":12,"title":"Past x And x Future","originallyAvailableAt":"2014-09-23"}]',
          '2026-12-01T00:00:00Z');"#).await.unwrap();
    initialize(&db).await.unwrap();
    db
}

#[tokio::test]
async fn hunter_offers_review_without_applying_unconfirmed_matches() {
    let db = hunter_db().await;
    let routes = seasons::load(&db).await.unwrap();
    assert!(
        routes.contains_key("show"),
        "2011 edition has missing positions to review"
    );
}

#[tokio::test]
async fn hunter_approvals_are_scoped_reversible_and_recheck_evidence() {
    let db = hunter_db().await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    let get = || seasons::load(&db);
    let before = get().await.unwrap().remove("show").unwrap();
    assert_eq!(before.reviews.len(), 7);
    let group: Vec<_> = before
        .reviews
        .iter()
        .filter(|r| !r.exception)
        .map(|r| r.token.clone())
        .collect();
    assert_eq!(group.len(), 2);
    let exceptions: Vec<_> = before
        .reviews
        .iter()
        .filter(|r| r.exception)
        .map(|r| r.token.clone())
        .collect();
    assert!(before.reviews.iter().all(|r| !r.approved));
    let tx = db.begin().await.unwrap();
    assert!(reviews::apply(&tx, &show, &exceptions, true).await.is_err());
    reviews::apply(&tx, &show, &group, true).await.unwrap();
    tx.commit().await.unwrap();
    let rows = get()
        .await
        .unwrap()
        .remove("show")
        .unwrap()
        .classify(&items, &[]);
    assert_eq!(rows[5].absolute, Some(137));
    assert_eq!(rows[6].absolute, None);
    assert_eq!(rows[7].absolute, Some(148));
    let tx = db.begin().await.unwrap();
    for token in &exceptions {
        reviews::apply(&tx, &show, std::slice::from_ref(token), true)
            .await
            .unwrap();
    }
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    let linked = get().await.unwrap().remove("show").unwrap();
    assert_eq!(linked.classify(&items, &[])[0].kind, EpisodeType::Filler);
    for r in &linked.reviews {
        assert!(r.approved);
        let id = confirmed(
            &db,
            Reference::Guide {
                slug: "hunter-x-hunter",
                number: r.target,
            },
        )
        .await
        .unwrap();
        assert_eq!(id.len(), 1);
        assert_eq!(
            confirmed(
                &db,
                Reference::Plex {
                    machine: "server",
                    section: "section",
                    show: "show",
                    key: &r.target.to_string()
                }
            )
            .await
            .unwrap(),
            id
        );
    }
    let tx = db.begin().await.unwrap();
    reviews::apply(&tx, &show, &exceptions[..1], false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(!get().await.unwrap()["show"].reviews[0].approved);
    let tx = db.begin().await.unwrap();
    tx.execute_unprepared("UPDATE episodes SET episode_type='mixed' WHERE episode_num=142")
        .await
        .unwrap();
    let guide = series::Entity::find().one(&tx).await.unwrap().unwrap();
    sync_guide(&tx, &guide, HashMap::new()).await.unwrap();
    assert!(reviews::apply(&tx, &show, &exceptions[4..], true)
        .await
        .is_err());
    tx.commit().await.unwrap();
    let rows = get()
        .await
        .unwrap()
        .remove("show")
        .unwrap()
        .classify(&items, &[]);
    assert_eq!(rows[6].absolute, None);
    assert_eq!(rows[7].absolute, Some(148));
}

#[tokio::test]
async fn hunter_edition_and_duplicate_position_guards() {
    let db = hunter_db().await;
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    show.year = Some(1999);
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
    show.year = Some(2011);
    items[5].index = Some(6);
    assert!(!reviews::plan(&db, &show, &items)
        .await
        .unwrap()
        .iter()
        .any(|p| p.review.target == 142));
    items[5].index = Some(1);
    show.section = "other".into();
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
    show.section = "section".into();
    db.execute_unprepared("UPDATE series SET anidb_id=1")
        .await
        .unwrap();
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
}

#[tokio::test]
async fn hunter_v3_upgrade_keeps_saved_seasons() {
    let db = bleach_db().await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    seasons::set(&tx, &show, 17, Some((TYBW, 1))).await.unwrap();
    tx.commit().await.unwrap();
    let rule = value(&db, "SELECT rule_id FROM season_guide").await;
    remove_scanner_tables(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE episode_binding; DROP TABLE episode_review; DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>=4"),
    )
    .await
    .unwrap();
    assert_eq!(seasons::load(&db).await.unwrap()["show"].guides.len(), 1);
    initialize(&db).await.unwrap();
    assert_eq!(value(&db, "SELECT rule_id FROM season_guide").await, rule);
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
}

#[tokio::test]
async fn hunter_audit_distinguishes_reviewed_exceptions_from_feed_agreement() {
    let db = hunter_db().await;
    let catalog = automatic::Catalog::parse(
        br#"[{"anidb_id":8550,"tvdb_id":252322}]"#,
        br#"<anime-list><anime anidbid="8550" tvdbid="252322"/></anime-list>"#,
        br#"{"$meta":{"schema_version":"3.0.3","generated_on":"2026-12-13T15:20:06Z"},
        "tvdb_show:252322:s3":{"anidb:8550:R":{"1-12":"137-148"}}}"#,
    )
    .unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let rows = catalog.audit(&db).await.unwrap();
    assert_eq!(rows[0].items[6].status, "review_exception");
    assert_eq!(rows[0].items[6].mapped, None);
    let token = seasons::load(&db).await.unwrap()["show"]
        .reviews
        .iter()
        .find(|r| r.target == 142)
        .unwrap()
        .token
        .clone();
    let tx = db.begin().await.unwrap();
    reviews::apply(&tx, &show, &[token], true).await.unwrap();
    tx.commit().await.unwrap();
    let after = catalog.audit(&db).await.unwrap();
    assert_eq!(after[0].items[6].current, Some(142));
    assert_eq!(after[0].items[6].status, "reviewed");
}

#[tokio::test]
async fn hunter_unrelated_titles_never_become_exceptions() {
    let db = hunter_db().await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    items[6].title = "Unrelated episode".into();
    assert!(!reviews::plan(&db, &show, &items)
        .await
        .unwrap()
        .iter()
        .any(|p| p.review.target == 142));
}

async fn shippuden_db() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
    INSERT INTO series(id,slug,title,anidb_id) VALUES(randomblob(16),'naruto-shippuden','Naruto Shippuden',4880);
    WITH g(n,t,d,k) AS (VALUES
     (2,'Early','2007-02-15','mixed'),(198,'Later','2011-02-10','canon'),
     (149,'Separation','2010-02-25','filler'),(258,'Rivals','2012-04-12','filler'),
     (260,'Parting','2012-04-26','filler'),(450,'Rival','2016-02-25','filler'))
    INSERT INTO episodes(id,show_id,episode_num,title,airdate,episode_type)
        SELECT randomblob(16),id,n,t,d,k FROM series,g;
    INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at)
        VALUES ('show','server','section','Naruto Shippūden',2007,'naruto-shippuden',true,
        '[{"ratingKey":"early","parentIndex":1,"index":2,"title":"Early","originallyAvailableAt":"2007-02-15"},
          {"ratingKey":"a","parentIndex":7,"index":6,"title":"Parting","originallyAvailableAt":"2010-02-25"},
          {"ratingKey":"later","parentIndex":10,"index":2,"title":"Later","originallyAvailableAt":"2011-02-10"},
          {"ratingKey":"b","parentIndex":12,"index":16,"title":"Rivals","originallyAvailableAt":"2012-04-12"},
          {"ratingKey":"c","parentIndex":12,"index":18,"title":"Parting","originallyAvailableAt":"2012-04-26"},
          {"ratingKey":"d","parentIndex":20,"index":19,"title":"Rivals","originallyAvailableAt":"2016-02-25"}]',
          '2026-12-01T00:00:00Z');"#).await.unwrap();
    initialize(&db).await.unwrap();
    db
}

fn shippuden_catalog() -> automatic::Catalog {
    automatic::Catalog::parse(
        br#"[{"anidb_id":4880,"tvdb_id":79824}]"#,
        br#"<anime-list><anime anidbid="4880" tvdbid="79824"><mapping-list>
        <mapping anidbseason="1" tvdbseason="1" start="1" end="32" offset="0"/>
        </mapping-list></anime></anime-list>"#,
        br#"{"$meta":{"schema_version":"3.0.3","generated_on":"2026-12-13T15:20:06Z"},
        "tvdb_show:79824:s1":{"anidb:4880:R":{"2-9":"198-205"},"anilist:1735":{"1-32":"1-32"},"mal:1735":{"1-32":"1-32"}},
        "tvdb_show:79824:s7":{"anidb:4880:R":{"1-8":"144-151"}},
        "tvdb_show:79824:s10":{"anidb:4880:R":{"1-25":"197-221"}},
        "tvdb_show:79824:s12":{"anidb:4880:R":{"1-33":"243-275"}},
        "tvdb_show:79824:s20":{"anidb:4880:R":{"1-19":"432-450"}}}"#
    ).unwrap()
}

#[tokio::test]
async fn shippuden_review_keeps_same_named_episodes_distinct() {
    let db = shippuden_db().await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let catalog = shippuden_catalog();
    let before = catalog.audit(&db).await.unwrap();
    let rows = &before[0].items;
    assert_eq!(
        (rows[1].status, rows[5].status),
        ("review_exception", "review_exception")
    );
    assert_eq!((rows[1].current, rows[5].current), (None, None));
    let links = seasons::load(&db).await.unwrap().remove("show").unwrap();
    assert_eq!(
        links.reviews.iter().map(|r| r.target).collect::<Vec<_>>(),
        [149, 450]
    );
    assert!(links
        .reviews
        .iter()
        .all(|r| r.exception && !r.approved && r.kind == EpisodeType::Filler));
    let tokens: Vec<_> = links.reviews.iter().map(|r| r.token.clone()).collect();
    let tx = db.begin().await.unwrap();
    assert!(reviews::apply(&tx, &show, &tokens, true).await.is_err());
    reviews::apply(&tx, &show, &tokens[..1], true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let partial = catalog.audit(&db).await.unwrap();
    assert_eq!(
        (partial[0].items[1].current, partial[0].items[5].current),
        (Some(149), None)
    );
    let tx = db.begin().await.unwrap();
    reviews::apply(&tx, &show, &tokens[1..], true)
        .await
        .unwrap();
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    let after = catalog.audit(&db).await.unwrap();
    let rows = &after[0].items;
    assert_eq!((rows[1].status, rows[5].status), ("reviewed", "reviewed"));
    assert_eq!(
        rows.iter().filter_map(|r| r.current).collect::<Vec<_>>(),
        [2, 149, 198, 258, 260, 450]
    );
    for (key, n) in [("a", 149), ("b", 258), ("c", 260), ("d", 450)] {
        let story = confirmed(
            &db,
            Reference::Guide {
                slug: "naruto-shippuden",
                number: n,
            },
        )
        .await
        .unwrap();
        assert_eq!(story.len(), 1);
        assert_eq!(
            confirmed(
                &db,
                Reference::Plex {
                    machine: "server",
                    section: "section",
                    show: "show",
                    key
                }
            )
            .await
            .unwrap(),
            story
        );
    }
    let tx = db.begin().await.unwrap();
    reviews::apply(&tx, &show, &tokens[..1], false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let undone = catalog.audit(&db).await.unwrap();
    assert_eq!(
        (undone[0].items[1].current, undone[0].items[5].current),
        (None, Some(450))
    );
}

#[tokio::test]
async fn shippuden_feed_disputes_expose_competing_positions_without_picking_a_winner() {
    let db = shippuden_db().await;
    db.execute_unprepared("PRAGMA query_only=ON").await.unwrap();
    let audit = shippuden_catalog().audit(&db).await.unwrap();
    let early = &audit[0].items[0];
    assert_eq!(early.status, "feed_conflict");
    assert_eq!(
        (early.current, early.mapped, early.anidb),
        (Some(2), None, None)
    );
    assert_eq!(
        (early.anilist, early.mal),
        (Some((1735, 2)), Some((1735, 2)))
    );
    let json = serde_json::to_value(early).unwrap();
    assert_eq!(
        json["anidb_conflicts"],
        serde_json::json!([
            {"entry":4880,"episode":2},{"entry":4880,"episode":198,"also_matched_at":[10,2]}
        ])
    );
    assert_eq!(audit[0].items[2].status, "agrees");
    assert_eq!(audit[0].items[2].current, Some(198));
}

#[tokio::test]
async fn shippuden_exceptions_are_narrow_and_expire_on_changed_evidence() {
    let db = shippuden_db().await;
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    let proposals = reviews::plan(&db, &show, &items).await.unwrap();
    assert_eq!(proposals.len(), 2);
    show.year = Some(2002);
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
    show.year = Some(2007);
    show.title = "Naruto".into();
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
    show.title = "Naruto Shippūden".into();
    items[1].originally_available_at = None;
    items[5].title = "Rivalry".into();
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
    let tx = db.begin().await.unwrap();
    let token = proposals[0].review.token.clone();
    reviews::apply(&tx, &show, std::slice::from_ref(&token), true)
        .await
        .unwrap();
    tx.execute_unprepared("UPDATE episodes SET episode_type='canon' WHERE episode_num=149")
        .await
        .unwrap();
    let guide = series::Entity::find().one(&tx).await.unwrap().unwrap();
    sync_guide(&tx, &guide, HashMap::new()).await.unwrap();
    assert!(reviews::apply(&tx, &show, &[token], true).await.is_err());
    tx.commit().await.unwrap();
    let rows = shippuden_catalog().audit(&db).await.unwrap();
    assert_eq!(rows[0].items[1].current, None);
    assert_eq!(rows[0].items[5].status, "review_exception");
}

mod kai;
mod one_piece;

#[tokio::test]
async fn episode_guid_upgrade_keeps_existing_links() {
    let db = migrated().await;
    let before = value(&db, LINKS).await;
    remove_scanner_tables(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE IF EXISTS episode_binding; DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>4"),
    )
    .await
    .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(before, value(&db, LINKS).await);
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM episode_binding").await,
        "0"
    );
}

#[tokio::test]
async fn episode_guid_is_scoped_stable_and_independent_of_guide_order() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared("UPDATE plex_shows SET slug=NULL,pinned=0")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let source = Reference::Plex {
        machine: "server",
        section: "section",
        show: "show",
        key: "item",
    };
    let apply = async |guids: &str, duplicate: bool| {
        let mut page = serde_json::from_str::<Vec<Item>>(&show.episodes).unwrap();
        page[0].guids = serde_json::from_str(guids).unwrap();
        let mut evidence = external::Snapshot::default();
        evidence.observe("show", &page);
        if duplicate {
            evidence.observe("other", &page);
        }
        let tx = db.begin().await.unwrap();
        evidence.apply(&tx).await.unwrap();
        tx.commit().await.unwrap();
        confirmed(&db, source).await.unwrap()
    };
    let ids = r#"[{"id":"tvdb://1234"},{"id":"tmdb://2345"}]"#;
    assert!(apply(ids, true).await.is_empty());
    assert!(apply(r#"[{"id":"tvdb://0"}]"#, false).await.is_empty());
    assert!(
        apply(r#"[{"id":"tvdb://1234"},{"id":"tvdb://5678"}]"#, false)
            .await
            .is_empty()
    );
    let story = apply(ids, false).await;
    assert_eq!(story.len(), 1);
    assert_eq!(apply(ids, false).await, story);
    assert!(apply("[]", false).await.is_empty());
    assert_eq!(apply(ids, false).await, story);
    assert!(apply(ids, true).await.is_empty());
    assert!(apply(r#"[{"id":"tvdb://1235"}]"#, false).await.is_empty());
    assert!(
        apply(r#"[{"id":"tvdb://1234"},{"id":"tmdb://2346"}]"#, false)
            .await
            .is_empty()
    );
    assert_eq!(apply(r#"[{"id":"tvdb://1234"}]"#, false).await, story);
    let tx = db.begin().await.unwrap();
    let mut linked = show.clone();
    linked.slug = Some("example".into());
    write_show(&tx, &linked).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        confirmed(&db, source).await.unwrap(),
        confirmed(
            &db,
            Reference::Guide {
                slug: "example",
                number: 36
            }
        )
        .await
        .unwrap()
    );
}

#[tokio::test]
async fn special_guid_preserves_regular_v5_bindings_and_does_not_create_guide_positions() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared(r#"UPDATE plex_shows SET slug=NULL,pinned=0,episodes='[
        {"ratingKey":"regular","parentIndex":1,"index":1,"title":"First","originallyAvailableAt":"2024-01-02"},
        {"ratingKey":"extra","parentIndex":0,"index":1,"title":"Extra","originallyAvailableAt":"2024-01-02"}
    ]'"#).await.unwrap();
    initialize(&db).await.unwrap();
    remove_scanner_tables(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE episode_binding; DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>5"),
    )
    .await
    .unwrap();
    db.execute_unprepared(migration::EPISODE_BINDINGS)
        .await
        .unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let reference = |key| Reference::Plex {
        machine: "server",
        section: "section",
        show: "show",
        key,
    };
    let observe = async |guids: &str| {
        let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
        items[0].guids =
            serde_json::from_str(r#"[{"id":"tvdb://3001"},{"id":"tmdb://4001"}]"#).unwrap();
        items[1].guids = serde_json::from_str(guids).unwrap();
        let mut evidence = external::Snapshot::default();
        evidence.observe("show", &items);
        let tx = db.begin().await.unwrap();
        evidence.apply(&tx).await.unwrap();
        tx.commit().await.unwrap();
        confirmed(&db, reference("extra")).await.unwrap()
    };
    assert!(observe("[]").await.is_empty());
    let regular = confirmed(&db, reference("regular")).await.unwrap();
    assert_eq!(regular.len(), 1);
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(
        value(
            &db,
            "SELECT tvdb||':'||tmdb||':'||season||':'||number||':'||active FROM episode_binding"
        )
        .await,
        "3001:4001:1:1:1"
    );
    assert!(observe(r#"[{"id":"tvdb://3001"}]"#).await.is_empty());
    let ids = r#"[{"id":"tvdb://3002"}]"#;
    let extra = observe(ids).await;
    assert_eq!(extra.len(), 1);
    assert_ne!(extra, regular);
    assert_eq!(observe(ids).await, extra);
    assert!(observe("[]").await.is_empty());
    assert!(observe(r#"[{"id":"tvdb://3003"}]"#).await.is_empty());
    assert_eq!(observe(ids).await, extra);
    assert_eq!(confirmed(&db, reference("regular")).await.unwrap(), regular);
    let state = crate::AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    let episodes = crate::api::library::detail(&state, "show").await.unwrap();
    let special = episodes.iter().find(|e| e.season == Some(0)).unwrap();
    assert!(special.plex_identified);
    assert_eq!(
        (special.absolute, special.kind),
        (None, EpisodeType::Unknown)
    );
    assert!(!special.kind.collection_eligible(special.season));
    assert!(initialize(&db).await.unwrap().is_none());
}

#[tokio::test]
async fn scanner_upgrade_keeps_v6_bindings_in_place_and_rolls_back_conflicts() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    let links = value(&db, LINKS).await;
    remove_scanner_tables(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"
        DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>6;
        CREATE INDEX preserve_v6 ON episode_binding(season);
        CREATE TABLE media_job (unexpected TEXT);
    "),
    )
    .await
    .unwrap();
    assert!(
        initialize(&db).await.is_err(),
        "an incompatible queue must abort the migration"
    );
    assert_eq!(migration::check_version(&db).await.unwrap(), 6);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name='media_root'"
        )
        .await,
        "0"
    );
    db.execute_unprepared("DROP TABLE media_job").await.unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(value(&db, "SELECT group_concat(version, ',') FROM (SELECT version FROM identity_migration ORDER BY version)").await, "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18");
    assert_eq!(
        value(
            &db,
            "SELECT name FROM sqlite_master WHERE name='preserve_v6'"
        )
        .await,
        "preserve_v6"
    );
    assert_eq!(value(&db, LINKS).await, links);
    assert!(initialize(&db).await.unwrap().is_none());
    migration::check_integrity(&db).await.unwrap();
}

async fn remove_scanner_tables(db: &DatabaseConnection) {
    super::drop_evidence(db).await;
    db.execute_unprepared(
        "
        DROP TABLE hash_job; DROP TABLE observation_content; DROP TABLE media_digest; DROP TABLE media_content;
        DROP TABLE media_stream;
        DROP TABLE media_probe;
        DROP TABLE sidecar_link;
        DROP TABLE scan_stage;
        DROP TABLE media_job;
        DROP TABLE file_observation;
        DROP TABLE media_location;
        DROP TABLE scan_run;
        DROP TABLE media_root;
    ",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn probe_upgrade_preserves_v7_and_rolls_back_partial_schema() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    let links = value(&db, LINKS).await;
    super::drop_evidence(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE hash_job; DROP TABLE observation_content; DROP TABLE media_digest; DROP TABLE media_content;
        DROP TABLE IF EXISTS media_stream;
        DROP TABLE IF EXISTS media_probe; DROP TABLE IF EXISTS sidecar_link;
        DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>7;
        INSERT INTO media_root(id,config_digest) VALUES('local','original');
        CREATE TABLE media_stream (unexpected TEXT);"),
    )
    .await
    .unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(migration::check_version(&db).await.unwrap(), 7);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name='media_probe'"
        )
        .await,
        "0"
    );
    db.execute_unprepared("DROP TABLE media_stream")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(
        value(&db, "SELECT config_digest FROM media_root").await,
        "original"
    );
    assert_eq!(value(&db, LINKS).await, links);
    migration::check_integrity(&db).await.unwrap();
}

#[tokio::test]
async fn content_upgrade_is_atomic_and_preserves_v8() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    let links = value(&db, LINKS).await;
    super::drop_evidence(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE IF EXISTS hash_job; DROP TABLE IF EXISTS observation_content;
        DROP TABLE IF EXISTS media_digest; DROP TABLE IF EXISTS media_content;
        DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>8;
        INSERT INTO media_root(id,config_digest) VALUES('keep','original');
        CREATE TABLE hash_job(unexpected TEXT);"),
    )
    .await
    .unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(migration::check_version(&db).await.unwrap(), 8);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name='media_content'"
        )
        .await,
        "0"
    );
    db.execute_unprepared("DROP TABLE hash_job").await.unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(
        value(&db, "SELECT config_digest FROM media_root").await,
        "original"
    );
    assert_eq!(value(&db, LINKS).await, links);
    assert!(initialize(&db).await.unwrap().is_none());
    migration::check_integrity(&db).await.unwrap();
}

#[tokio::test]
async fn evidence_upgrade_rolls_back_and_preserves_v9() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    let links = value(&db, LINKS).await;
    super::drop_evidence(&db).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>9;
        INSERT INTO media_content VALUES('keep',42,'blake3','example');
        CREATE TABLE media_claim(unexpected TEXT);"),
    )
    .await
    .unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(migration::check_version(&db).await.unwrap(), 9);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name='media_source_ref'"
        )
        .await,
        "0"
    );
    db.execute_unprepared("DROP TABLE media_claim")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(value(&db, "SELECT id FROM media_content").await, "keep");
    assert_eq!(value(&db, LINKS).await, links);
    assert!(initialize(&db).await.unwrap().is_none());
    migration::check_integrity(&db).await.unwrap();
}

#[tokio::test]
async fn notification_upgrade_rolls_back_and_preserves_v10() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    let links = value(&db, LINKS).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE episode_label; DROP TABLE unlisted_review; DROP TABLE unlisted_candidate; DROP TABLE unlisted_comparison;
        DROP TABLE media_change; DROP TABLE media_target_run; DROP TABLE media_delivery;
      DROP TABLE IF EXISTS media_signal; DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>10;
      INSERT INTO media_audit VALUES('snapshot','config',12,0,1);
      CREATE TABLE media_signal(unexpected TEXT);"),
    )
    .await
    .unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(migration::check_version(&db).await.unwrap(), 10);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name='media_change'"
        )
        .await,
        "0"
    );
    db.execute_unprepared("DROP TABLE media_signal")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(
        value(&db, "SELECT revision FROM media_audit").await,
        "snapshot"
    );
    assert_eq!(value(&db, LINKS).await, links);
    assert!(initialize(&db).await.unwrap().is_none());
    migration::check_integrity(&db).await.unwrap();
}

#[tokio::test]
async fn unlisted_upgrade_rolls_back_and_preserves_v11() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    let links = value(&db, LINKS).await;
    db.execute_unprepared(
        concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE episode_label; DROP TABLE IF EXISTS unlisted_review;
        DROP TABLE IF EXISTS unlisted_candidate; DROP TABLE IF EXISTS unlisted_comparison;
        DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>11;
        INSERT INTO media_audit VALUES('snapshot','config',12,0,1);
        CREATE TABLE unlisted_review(unexpected TEXT);"),
    )
    .await
    .unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(migration::check_version(&db).await.unwrap(), 11);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name LIKE 'unlisted_%'"
        )
        .await,
        "1"
    );
    db.execute_unprepared("DROP TABLE unlisted_review")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(
        value(&db, "SELECT revision FROM media_audit").await,
        "snapshot"
    );
    assert_eq!(value(&db, LINKS).await, links);
    assert!(initialize(&db).await.unwrap().is_none());
    migration::check_integrity(&db).await.unwrap();
}

#[tokio::test]
async fn supplemental_classification_requires_current_exact_evidence_and_never_infers_order() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared("UPDATE plex_shows SET slug=NULL,pinned=0,title='Chained Soldier',year=2024,episodes=replace(episodes,'2024-01-02','2026-01-08')").await.unwrap();
    initialize(&db).await.unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    let classify = async |page: &[Item]| {
        seasons::for_show(&db, "show")
            .await
            .unwrap()
            .classify(page, &[])[0]
            .clone()
    };
    assert_eq!(classify(&items).await.kind, EpisodeType::Unknown);
    items[0].guids = serde_json::from_str(r#"[{"id":"tvdb://10398389"}]"#).unwrap();
    let mut evidence = external::Snapshot::default();
    evidence.observe("show", &items);
    let tx = db.begin().await.unwrap();
    evidence.apply(&tx).await.unwrap();
    tx.commit().await.unwrap();
    // A new installation must never apply a bundled editorial range.
    assert_eq!(classify(&items).await.kind, EpisodeType::Unknown);
    upgrade_snapshot(&db).await;
    assert!(archive::unlinked(&db, "server")
        .await
        .unwrap()
        .contains("show"));
    assert!(archive::unlinked(&db, "other").await.unwrap().is_empty());
    assert_eq!(
        value(&db, "SELECT effective FROM legacy_episode").await,
        "Canon"
    );
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM legacy_record").await,
        "1919"
    );
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM legacy_record WHERE conflict IS NOT NULL"
        )
        .await,
        "5"
    );
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM legacy_record WHERE filename IS NOT NULL"
        )
        .await,
        "24"
    );
    assert_eq!(value(&db, "SELECT CAST(count(*) AS TEXT) FROM legacy_record WHERE citation LIKE '%fillercharts.com%'").await, "275");
    let routes = seasons::for_show(&db, "show").await.unwrap();
    assert!(routes.evidence_current(&items));
    let mut extra: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    extra[0].rating_key = "other".into();
    extra[0].guids = serde_json::from_str(r#"[{"id":"tvdb://10398389"}]"#).unwrap();
    items.extend(extra);
    assert!(!routes.evidence_current(&items));
    assert!(routes
        .classify(&items, &[])
        .iter()
        .all(|e| e.kind == EpisodeType::Unknown));
    items.pop();
    let ep = classify(&items).await;
    assert_eq!(ep.kind, EpisodeType::Canon);
    assert_eq!(ep.absolute, None);
    assert_eq!(
        seasons::load(&db).await.unwrap()["show"].classify(&items, &[])[0].kind,
        ep.kind
    );
    for (s, n) in [(0, 1), (1, 1), (2, 2)] {
        items[0].parent_index = Some(s);
        items[0].index = Some(n);
        assert_eq!(classify(&items).await.kind, EpisodeType::Unknown);
    }
    items[0].index = Some(1);
    for sql in [
        "UPDATE plex_shows SET pinned=1",
        "UPDATE plex_shows SET pinned=0,slug='example'",
        "UPDATE plex_shows SET slug=NULL,year=2025",
        "UPDATE plex_shows SET year=2024; UPDATE episode_binding SET active=0",
    ] {
        db.execute_unprepared(sql).await.unwrap();
        assert_eq!(classify(&items).await.kind, EpisodeType::Unknown);
    }
}

#[tokio::test]
async fn classification_upgrade_rolls_back_and_preserves_v12() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    initialize(&db).await.unwrap();
    let links = value(&db, LINKS).await;
    db.execute_unprepared(concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE IF EXISTS episode_label; DROP TABLE IF EXISTS legacy_episode; DROP TABLE IF EXISTS legacy_record; DELETE FROM identity_migration WHERE version>12; CREATE TABLE episode_label (bad TEXT)")).await.unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(migration::check_version(&db).await.unwrap(), 12);
    db.execute_unprepared("DROP TABLE episode_label")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert_eq!(value(&db, LINKS).await, links);
    assert!(initialize(&db).await.unwrap().is_none());
    migration::check_integrity(&db).await.unwrap();
}

#[tokio::test]
async fn label_review_rejects_stale_requests_and_fails_closed_when_evidence_changes() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared("UPDATE plex_shows SET slug=NULL,pinned=0")
        .await
        .unwrap();
    initialize(&db).await.unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    let classify = async |items: &[Item]| {
        seasons::for_show(&db, "show")
            .await
            .unwrap()
            .classify(items, &[])
            .remove(0)
    };
    assert!(classify(&items).await.label_review.is_none());
    items[0].guids = serde_json::from_str(r#"[{"id":"tvdb://321"}]"#).unwrap();
    let mut evidence = external::Snapshot::default();
    evidence.observe("show", &items);
    let tx = db.begin().await.unwrap();
    evidence.apply(&tx).await.unwrap();
    tx.commit().await.unwrap();
    let before = value(&db, LINKS).await;
    let save = async |items: &[Item], token: &str, label: &str| {
        let tx = db.begin().await.unwrap();
        let routes = seasons::for_show(&tx, "show").await.unwrap();
        let episodes = routes.classify(items, &[]);
        let result = labels::save(&tx, &routes, items, &episodes, token, label).await;
        tx.commit().await.unwrap();
        result
    };
    let first = classify(&items).await.label_review.unwrap().token.unwrap();
    assert!(save(&items, &first, "Bogus").await.is_err());
    save(&items, &first, "Mixed").await.unwrap();
    assert!(save(&items, &first, "Filler").await.is_err());
    let ep = classify(&items).await;
    assert_eq!(ep.kind, EpisodeType::Mixed);
    assert!(ep.kind.collection_eligible(ep.season));
    assert_eq!(ep.absolute, None);
    let prev = ep.label_review.unwrap().token.unwrap();
    upgrade_snapshot(&db).await;
    assert_eq!(
        value(&db, "SELECT effective FROM legacy_episode LIMIT 1").await,
        "Mixed"
    );
    assert_eq!(
        classify(&items).await.label_review.unwrap().token.unwrap(),
        prev
    );
    items[0].title = "Replaced".into();
    assert!(save(&items, &prev, "Canon").await.is_err());
    // A valid v13 label now follows the confirmed UUID across title edits.
    assert_eq!(classify(&items).await.kind, EpisodeType::Mixed);
    // Model an installation whose saved decision had already gone stale before migration.
    db.execute_unprepared("DELETE FROM label_action")
        .await
        .unwrap();
    let changed = classify(&items).await;
    assert_eq!(changed.kind, EpisodeType::Unknown);
    let review = changed.label_review.unwrap();
    assert!(review.stale && review.pending());
    // A prior installation can contain a stale decision. Preserve its history
    // and effective Unknown even though the old label still says Mixed.
    db.execute_raw(store::sql(
        "UPDATE plex_shows SET episodes=?",
        [serde_json::to_string(&items).unwrap().into()],
    ))
    .await
    .unwrap();
    upgrade_snapshot(&db).await;
    assert_eq!(
        value(&db, "SELECT effective FROM legacy_episode").await,
        "Unknown"
    );
    assert_eq!(
        value(
            &db,
            "SELECT json_extract(evidence,'$.manual') FROM legacy_episode"
        )
        .await,
        "Mixed"
    );
    assert!(classify(&items).await.label_review.unwrap().stale);
    save(&items, &review.token.unwrap(), "Filler")
        .await
        .unwrap();
    let ep = classify(&items).await;
    assert_eq!(ep.kind, EpisodeType::Filler);
    assert!(!ep.kind.collection_eligible(ep.season));
    save(&items, &ep.label_review.unwrap().token.unwrap(), "Reset")
        .await
        .unwrap();
    upgrade_snapshot(&db).await;
    let reset = classify(&items).await;
    assert_eq!(reset.kind, EpisodeType::Unknown);
    assert!(reset.label_review.unwrap().manual.is_none());
    assert_eq!(value(&db, LINKS).await, before);
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM episode_label").await,
        "3"
    );
}

#[tokio::test]
async fn reviewed_filename_binding_requires_corroboration_and_survives_only_unchanged_syncs() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    legacy(&db).await;
    db.execute_unprepared(
        r#"UPDATE plex_shows SET title='Blood of Zeus',year=2020,slug=NULL,pinned=0,
        episodes='[{"ratingKey":"item","parentIndex":1,"index":1,"title":"Episode 1"}]'"#,
    )
    .await
    .unwrap();
    initialize(&db).await.unwrap();
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut page = serde_json::from_str::<Vec<Item>>(&show.episodes).unwrap();
    let evidence = async |page: &[Item]| {
        let mut evidence = external::Snapshot::default();
        evidence.observe("show", page);
        let tx = db.begin().await.unwrap();
        evidence.apply(&tx).await.unwrap();
        tx.commit().await.unwrap();
        confirmed(
            &db,
            Reference::Plex {
                machine: "server",
                section: "section",
                show: "show",
                key: "item",
            },
        )
        .await
        .unwrap()
    };
    assert!(evidence(&page).await.is_empty());
    page[0].media = serde_json::json!([{"Part":[{"file":"/fixture/Blood of Zeus (2020) {tvdb-361140}/Season 01/Blood of Zeus (2020) - S01E01 - 001 - A Call to Arms [HD].mkv"}]}]);
    file_titles::verify(
        &db,
        ["server", "section", "show"],
        &show.title,
        show.year,
        &mut page,
    )
    .await
    .unwrap();
    assert_eq!(page[0].reviewed_tvdb, None);
    // Recreate an already approved v13 story. The filename alone cannot bind it.
    db.execute_unprepared("UPDATE identity_decision SET state='confirmed',reason='reviewed_file_title'
      WHERE source_episode_id=(SELECT id FROM source_episode WHERE source_key='item');
      INSERT INTO episode_binding SELECT id,(SELECT id FROM story_episode LIMIT 1),'11595214',NULL,1,1,1 FROM source_episode WHERE source_key='item';
      INSERT INTO decision_part SELECT c.decision_id,1,b.story_episode_id FROM current_identity c JOIN episode_binding b USING(source_episode_id);
      UPDATE current_identity SET last_confirmed_id=decision_id WHERE source_episode_id IN (SELECT source_episode_id FROM episode_binding)").await.unwrap();
    upgrade_snapshot(&db).await;
    assert_eq!(
        value(
            &db,
            "SELECT CAST(json_extract(evidence,'$.file_title') AS TEXT) FROM legacy_episode"
        )
        .await,
        "1"
    );
    file_titles::verify(
        &db,
        ["server", "other", "show"],
        &show.title,
        show.year,
        &mut page,
    )
    .await
    .unwrap();
    assert_eq!(page[0].reviewed_tvdb, None);
    file_titles::verify(
        &db,
        ["server", "section", "show"],
        &show.title,
        show.year,
        &mut page,
    )
    .await
    .unwrap();
    page[0].prepare_media();
    let story = evidence(&page).await;
    assert_eq!(story.len(), 1);
    assert_eq!(evidence(&page).await, story);
    let links = seasons::for_show(&db, "show").await.unwrap();
    let ep = &links.classify(&page, &[])[0];
    assert_eq!(ep.kind, EpisodeType::AnimeCanon);
    assert_eq!(ep.absolute, None);
    assert!(links.evidence_current(&page));
    assert!(ep.label_review.as_ref().unwrap().file_title_identified);
    assert!(!ep.plex_identified);
    assert!(!serde_json::to_string(&page).unwrap().contains("fixture"));
    page[0].media = serde_json::json!([{"Part":[{"file":"/fixture/Blood of Zeus (2020) {tvdb-361140}/Season 01/Blood of Zeus (2020) - S01E01 - 001 - The Raid [HD].mkv"}]}]);
    file_titles::verify(
        &db,
        ["server", "section", "show"],
        &show.title,
        show.year,
        &mut page,
    )
    .await
    .unwrap();
    page[0].prepare_media();
    assert!(!links.evidence_current(&page));
    assert!(evidence(&page).await.is_empty());
    assert_eq!(
        seasons::for_show(&db, "show")
            .await
            .unwrap()
            .classify(&page, &[])[0]
            .kind,
        EpisodeType::Unknown
    );
}

#[tokio::test]
async fn offline_archive_is_empty_on_fresh_install_and_versions_the_upgrade() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    initialize(&db).await.unwrap();
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        entity::identity::LATEST
    );
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM legacy_episode").await,
        "0"
    );
    assert_eq!(
        value(&db, "SELECT CAST(count(*) AS TEXT) FROM legacy_record").await,
        "0"
    );
}

async fn upgrade_snapshot(db: &DatabaseConnection) {
    db.execute_unprepared(concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE legacy_episode; DROP TABLE legacy_record; DELETE FROM identity_migration WHERE version>=14")).await.unwrap();
    let before = value(db, LINKS).await;
    initialize(db).await.unwrap();
    assert!(initialize(db).await.unwrap().is_none());
    assert_eq!(value(db, LINKS).await, before);
}
#[tokio::test]
async fn failed_archive_leaves_v13_retryable() {
    let db = migrated().await;
    db.execute_unprepared(concat!(include_str!("../identity/tests/drop_catalog.sql"),"DROP TABLE legacy_episode; DROP TABLE legacy_record; DELETE FROM identity_migration WHERE version>=14; UPDATE plex_shows SET episodes='invalid'")).await.unwrap();
    assert!(initialize(&db).await.is_err());
    assert_eq!(migration::check_version(&db).await.unwrap(), 13);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name LIKE 'legacy_%'"
        )
        .await,
        "0"
    );
}
