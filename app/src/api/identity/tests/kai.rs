use super::*;

// S02 is a separate numbering domain. The date and title are independent
// of the season position, and the list may have arbitrary gaps.
async fn fixture(positions: &[(i32, i32)]) -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
        INSERT INTO series(id,slug,title,anidb_id) VALUES(randomblob(16),'dragon-ball-z-kai','Dragon Ball Z Kai',6399);
        WITH g(n) AS (VALUES (99),(101),(102),(104),(105),(106),(107),(109),(110),(112),(114),(119),(128),(139),(164),(165),(166),(167))
        INSERT INTO episodes(id,show_id,episode_num,title,airdate,episode_type)
        SELECT randomblob(16),id,n,'Story '||n,date('2014-01-01','+'||n||' days'),
            CASE WHEN n IN (101,165) THEN 'filler' ELSE 'mixed' END FROM series,g;
    "#).await.unwrap();
    let items = positions.iter().enumerate().map(|(i,(n,target))| serde_json::json!({
        "ratingKey":i.to_string(),"parentIndex":2,"index":n,
        "title":format!("Story {target}"),
        "originallyAvailableAt": chrono::NaiveDate::from_ymd_opt(2014,1,1).unwrap()+chrono::Duration::days(*target as i64)
    })).collect::<Vec<_>>();
    db.execute_unprepared(&format!("INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at)
        VALUES ('show','server','section','Dragon Ball Z Kai',2009,'dragon-ball-z-kai',true,'{}','2026-12-01T00:00:00Z')",serde_json::to_string(&items).unwrap())).await.unwrap();
    initialize(&db).await.unwrap();
    db
}

async fn classified(db: &DatabaseConnection) -> Vec<crate::Episode> {
    let show = plex_show::Entity::find().one(db).await.unwrap().unwrap();
    let items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    let guide = episode::Entity::find()
        .all(db)
        .await
        .unwrap()
        .iter()
        .map(matching::guide_episode)
        .collect::<Vec<_>>();
    seasons::load_with(db, None)
        .await
        .unwrap()
        .remove("show")
        .unwrap_or_default()
        .classify(&items, &guide)
}

#[tokio::test]
async fn conflicting_or_sparse_orders_do_not_assign_international_filler() {
    for positions in [
        &[(3, 101)][..],
        &[(3, 101), (4, 105), (5, 107)],
        &[(3, 104), (3, 104), (4, 105)],
        &[(3, 104), (4, 105), (62, 165)],
    ] {
        let db = fixture(positions).await;
        assert!(classified(&db)
            .await
            .iter()
            .all(|e| e.absolute.is_none() && e.kind == EpisodeType::Unknown));
        assert_eq!(value(&db,"SELECT CAST(count(*) AS TEXT) FROM source_entry e JOIN source_episode s ON e.id=s.entry_id JOIN current_identity i ON i.source_episode_id=s.id JOIN identity_decision d ON d.id=i.decision_id WHERE e.provider='plex' AND d.state='confirmed'").await,"0");
    }
}

#[tokio::test]
async fn both_orders_are_scoped_and_work_with_gaps_out_of_order() {
    for positions in [
        &[
            (61, 167),
            (3, 104),
            (5, 107),
            (6, 109),
            (7, 110),
            (8, 112),
            (9, 114),
            (14, 119),
            (23, 128),
            (34, 139),
            (59, 164),
            (60, 166),
        ][..],
        &[(67, 165), (3, 101), (4, 102), (6, 104), (69, 167)],
    ] {
        let db = fixture(positions).await;
        for (ep, (_, n)) in classified(&db).await.iter().zip(positions) {
            assert_eq!(ep.absolute, Some(*n));
            assert_eq!(
                ep.kind.collection_eligible(ep.season),
                !matches!(*n, 101 | 165)
            );
        }
    }
}

async fn alias_library() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
        INSERT INTO series(id,slug,title,anidb_id) VALUES(randomblob(16),'dragon-ball-z-kai','Dragon Ball Z Kai',6399);
        WITH g(n,t,d) AS (VALUES
          (17,'Dawn of the Fierce Battle! The Star of Hope is Piccolo''s Homeland!','2009-08-02'),
          (66,'The Time for Reunification Has Come! Piccolo''s Unshakable Resolve!','2010-08-01'),
          (87,'Mr. Satan Takes the Stage! The Curtain Rises on the Cell Games!','2010-12-26'),
          (104,'First anchor','2014-04-20'),(105,'Second anchor','2014-04-27'),
          (114,'Terrifying Secret of the Majin; The Mastermind Revealed!','2014-06-01'),
          (153,'Invincible! The Ultimate Warrior Vegito!','2015-03-29'))
        INSERT INTO episodes(id,show_id,episode_num,title,airdate,episode_type)
        SELECT randomblob(16),id,n,t,d,CASE WHEN n<87 THEN 'canon' ELSE 'mixed' END FROM series,g;
        INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at)
        VALUES ('show','server','section','Dragon Ball Z Kai',2009,'dragon-ball-z-kai',false,
          '[{"ratingKey":"a","parentIndex":1,"index":17,"title":"Dawn of a Fierce Battle! The Star of Hope Is Piccolo''s Homeland!","originallyAvailableAt":"2009-08-02"},
            {"ratingKey":"b","parentIndex":1,"index":66,"title":"The Time for Reunification Has Come! Piccolo''s Unshakeable Resolve!","originallyAvailableAt":"2010-08-01"},
            {"ratingKey":"c","parentIndex":1,"index":87,"title":"Hercule Takes the Stage! The Curtain Rises on the Cell Games!","originallyAvailableAt":"2010-12-26"},
            {"ratingKey":"d","parentIndex":2,"index":9,"title":"The Terrifying Secret of the Majin - The Mastermind Revealed!","originallyAvailableAt":"2014-06-01"},
            {"ratingKey":"e","parentIndex":2,"index":48,"title":"Invincible! The Ultimate Warrior Vegetto","originallyAvailableAt":"2015-03-29"},
            {"ratingKey":"f","parentIndex":2,"index":3,"title":"First anchor","originallyAvailableAt":"2014-04-20"},
            {"ratingKey":"g","parentIndex":2,"index":4,"title":"Second anchor","originallyAvailableAt":"2014-04-27"}]',
          '2026-12-01T00:00:00Z');
    "#).await.unwrap();
    initialize(&db).await.unwrap();
    db
}

async fn story(db: &DatabaseConnection, key: &str) -> Vec<Uuid> {
    confirmed(
        db,
        Reference::Plex {
            machine: "server",
            section: "section",
            show: "show",
            key,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn verified_kai_aliases_share_guide_ids_on_replay() {
    let db = alias_library().await;
    let count = "SELECT CAST(count(*) AS TEXT) FROM identity_decision";
    let before = value(&db, count).await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    for _ in 0..2 {
        for (key, number) in [("a", 17), ("b", 66), ("c", 87), ("d", 114), ("e", 153)] {
            let ids = confirmed(
                &db,
                Reference::Guide {
                    slug: "dragon-ball-z-kai",
                    number,
                },
            )
            .await
            .unwrap();
            assert_eq!(ids.len(), 1);
            assert_eq!(story(&db, key).await, ids, "guide {number}");
        }
        let tx = db.begin().await.unwrap();
        write_show(&tx, &show).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(value(&db, count).await, before);
    assert_eq!(
        value(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM identity_decision WHERE reason='kai_title_alias'"
        )
        .await,
        "5"
    );
}

#[tokio::test]
async fn kai_aliases_require_unique_evidence_and_verified_order() {
    let db = alias_library().await;
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    items[0].index = Some(18);
    items[1].title.push_str(" Part Two");
    items[2].originally_available_at = chrono::NaiveDate::from_ymd_opt(2010, 12, 25);
    // Without a second independent anchor the aliases must not bootstrap an order.
    items.pop();
    show.episodes = serde_json::to_string(&items).unwrap();
    let tx = db.begin().await.unwrap();
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    for key in ["a", "b", "c", "d", "e"] {
        assert!(story(&db, key).await.is_empty());
    }
}

#[tokio::test]
async fn kai_aliases_cannot_claim_another_editions_or_a_shared_airdate() {
    let db = alias_library().await;
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    items[1].originally_available_at = items[0].originally_available_at;
    // The same title/date evidence at the international positions rules
    // out both Japanese positions, even though the dates still agree.
    items[5].index = Some(6);
    items[6].index = Some(7);
    show.episodes = serde_json::to_string(&items).unwrap();
    let tx = db.begin().await.unwrap();
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    assert!(story(&db, "a").await.is_empty());
    assert!(story(&db, "d").await.is_empty());
    assert!(story(&db, "e").await.is_empty());
    assert_eq!(story(&db, "c").await.len(), 1);

    db.execute_unprepared(
        "INSERT INTO episodes(id,show_id,episode_num,title,airdate,episode_type)
        SELECT randomblob(16),id,88,'Different episode','2010-12-26','mixed' FROM series",
    )
    .await
    .unwrap();
    let guide = series::Entity::find().one(&db).await.unwrap().unwrap();
    let tx = db.begin().await.unwrap();
    sync_guide(&tx, &guide, HashMap::new()).await.unwrap();
    tx.commit().await.unwrap();
    assert!(story(&db, "c").await.is_empty());
}
