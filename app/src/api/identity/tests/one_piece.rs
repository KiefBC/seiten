use super::*;

async fn fixture() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.get_schema_registry("entity::*").sync(&db).await.unwrap();
    db.execute_unprepared(r#"
    INSERT INTO series(id,slug,title,anidb_id) VALUES(randomblob(16),'one-piece','One Piece',69);
    WITH g(n,t,d,k) AS (VALUES
      (202,'Previous','2004-09-19','filler'),
      (203,'The Pirate Ship Disappears! Fortress Battle, Round #2!','2004-09-26','filler'),
      (471,'Before','2010-10-17','canon'),
      (472,'Akainu''s Plot! Whitebeard Entrapped!','2010-10-24','canon'),
      (536,'The Battle in the Ryugu Palace! Zoro vs. Hordy!','2012-02-19','canon'),
      (542,'Regular crossover','2012-04-08','filler'),
      (579,'Start','2013-01-06','canon'),
      (585,'The Warlord! Trafalgar Law!','2013-02-17','canon'),
      (589,'Before crossover','2013-03-31','canon'),
      (590,'History''s Strongest Collaboration vs. Glutton of the Sea','2013-04-07','filler'),
      (591,'After crossover','2013-04-14','canon'),
      (628,'End','2014-01-12','mixed'),
      (629,'Next','2014-01-19','canon'),
      (655,'A Big Clash! Sanji vs. Doflamingo','2014-08-02','canon'),
      (690,'A United Front! Luffy''s Breakthrough to the Victory!','2015-04-11','mixed'))
    INSERT INTO episodes(id,show_id,episode_num,title,airdate,episode_type)
        SELECT randomblob(16),id,n,t,d,k FROM series,g;
    INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at)
        VALUES ('show','server','section','One Piece',1999,'one-piece',true,
        '[{"ratingKey":"special","parentIndex":0,"index":39,"title":"History''s Strongest Collaboration vs. Glutton of the Sea (II)","originallyAvailableAt":"2013-04-07"},
          {"ratingKey":"203","parentIndex":10,"index":8,"title":"The Pirate Ship Disappears! Fortress Battle, Round #2!","originallyAvailableAt":"2004-09-19"},
          {"ratingKey":"472","parentIndex":13,"index":91,"title":"Akainu''s Plot! Whitebeard Entrapped!","originallyAvailableAt":"2010-10-17"},
          {"ratingKey":"536","parentIndex":15,"index":20,"title":"The Ryugu Palace Fight! Zoro vs. Hordy!","originallyAvailableAt":"2012-02-13"},
          {"ratingKey":"542","parentIndex":15,"index":26,"title":"Regular crossover","originallyAvailableAt":"2012-04-08"},
          {"ratingKey":"579","parentIndex":16,"index":1,"title":"Start","originallyAvailableAt":"2013-01-06"},
          {"ratingKey":"585","parentIndex":16,"index":7,"title":"The Warlord! Trafalgar Law","originallyAvailableAt":"2013-02-24"},
          {"ratingKey":"589","parentIndex":16,"index":11,"title":"Before crossover","originallyAvailableAt":"2013-03-31"},
          {"ratingKey":"591","parentIndex":16,"index":12,"title":"After crossover","originallyAvailableAt":"2013-04-14"},
          {"ratingKey":"628","parentIndex":16,"index":49,"title":"End","originallyAvailableAt":"2014-01-12"},
          {"ratingKey":"629","parentIndex":17,"index":1,"title":"Next","originallyAvailableAt":"2014-01-19"},
          {"ratingKey":"655","parentIndex":17,"index":27,"title":"The Great Clash! Sanji vs. Doflamingo!","originallyAvailableAt":"2014-08-03"},
          {"ratingKey":"690","parentIndex":17,"index":62,"title":"A United Front - Luffy''s Breakthrough Towards Victory!","originallyAvailableAt":"2015-04-26"},
          {"ratingKey":"new","parentIndex":23,"index":14,"title":"Beyond the guide"}]',
          '2026-12-01T00:00:00Z');"#).await.unwrap();
    initialize(&db).await.unwrap();
    db
}

fn catalog() -> automatic::Catalog {
    automatic::Catalog::parse(
        br#"[{"anidb_id":69,"tvdb_id":81797}]"#,
        br#"<anime-list><anime anidbid="69" tvdbid="81797"><mapping-list>
        <mapping anidbseason="1" tvdbseason="16" start="579" end="628" offset="-578"/>
        </mapping-list></anime></anime-list>"#,
        br#"{"$meta":{"schema_version":"3.0.3","generated_on":"2026-12-13T15:20:06Z"},
        "tvdb_show:81797:s10":{"anidb:69:R":{"8":"203"}},
        "tvdb_show:81797:s13":{"anidb:69:R":{"91":"472"}},
        "tvdb_show:81797:s15":{"anidb:69:R":{"1-62":"517-578"},"anilist:21":{"26-62":"543-579"}},
        "tvdb_show:81797:s16":{"anidb:69:R":{"1-49":"579-627"},"anilist:21":{"1-49":"580-628"},"mal:21":{"1-49":"580-628"}},
        "tvdb_show:81797:s17":{"anidb:69:R":{"1-118":"629-746"}}}"#
    ).unwrap()
}

#[tokio::test]
async fn audit_splits_around_the_special_without_overwriting_provider_numbers() {
    let db = fixture().await;
    db.execute_unprepared("PRAGMA query_only=ON").await.unwrap();
    let report = catalog().audit(&db).await.unwrap();
    let rows = &report[0].items;
    for (idx, n) in [(4, 542), (5, 579), (7, 589), (8, 591), (9, 628), (10, 629)] {
        assert_eq!((rows[idx].current, rows[idx].mapped), (Some(n), Some(n)));
    }
    assert_eq!(rows[7].anilist, Some((21, 590)));
    assert_eq!(rows[8].anidb, Some((69, 590)));
    assert_eq!(rows[8].anilist, Some((21, 591)));
    assert_eq!(rows[8].date_delta_days, Some(0));
    assert_eq!(rows[8].status, "guide_agrees");
    assert_eq!(rows[13].current, None);
    assert_eq!(rows[13].mapped, None);
}

#[tokio::test]
async fn individual_reviews_include_the_special_and_recheck_its_identity() {
    let db = fixture().await;
    let show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let links = seasons::load(&db)
        .await
        .unwrap()
        .remove("show")
        .unwrap_or_default();
    assert_eq!(
        links.reviews.iter().map(|r| r.target).collect::<Vec<_>>(),
        [203, 472, 536, 585, 590, 655, 690]
    );
    assert!(links.reviews.iter().all(|r| r.exception && !r.approved));
    let tokens: Vec<_> = links.reviews.iter().map(|r| r.token.clone()).collect();
    let before = catalog().audit(&db).await.unwrap();
    for i in [0, 1, 2, 3, 6, 11, 12] {
        assert_eq!(before[0].items[i].status, "review_exception");
        assert_eq!(before[0].items[i].current, None);
    }
    let tx = db.begin().await.unwrap();
    assert!(reviews::apply(&tx, &show, &tokens, true).await.is_err());
    for token in &tokens {
        reviews::apply(&tx, &show, std::slice::from_ref(token), true)
            .await
            .unwrap();
    }
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    let after = catalog().audit(&db).await.unwrap();
    let rows = &after[0].items;
    for (idx, n) in [
        (0, 590),
        (1, 203),
        (2, 472),
        (3, 536),
        (6, 585),
        (11, 655),
        (12, 690),
    ] {
        assert_eq!((rows[idx].current, rows[idx].status), (Some(n), "reviewed"));
    }
    assert_eq!(rows[0].current_kind, EpisodeType::Filler);
    assert_eq!(rows[12].current_kind, EpisodeType::Mixed);
    let special = Reference::Plex {
        machine: "server",
        section: "section",
        show: "show",
        key: "special",
    };
    let ids = confirmed(
        &db,
        Reference::Guide {
            slug: "one-piece",
            number: 590,
        },
    )
    .await
    .unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(confirmed(&db, special).await.unwrap(), ids);
    assert_eq!(
        value(
            &db,
            "SELECT source_kind FROM mapping_rule WHERE source_order='plex' AND source_season='0'"
        )
        .await,
        "special"
    );
    let tx = db.begin().await.unwrap();
    reviews::apply(&tx, &show, &tokens[4..5], false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let undone = catalog().audit(&db).await.unwrap();
    assert_eq!(undone[0].items[0].current, None);
    assert_eq!(undone[0].items[8].current, Some(591));
}

#[tokio::test]
async fn sparse_inventory_cannot_shift_into_the_crossover_or_past_the_end() {
    let db = fixture().await;
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    items.retain(|i| i.parent_index == Some(16) && matches!(i.index, Some(11 | 12 | 49)));
    // Only the pre-crossover anchor is present. Do not infer E12 from E11.
    for item in &mut items[1..] {
        item.title.clear();
        item.originally_available_at = None;
    }
    let links = seasons::load(&db)
        .await
        .unwrap()
        .remove("show")
        .unwrap_or_default();
    let guide: Vec<_> = episode::Entity::find()
        .all(&db)
        .await
        .unwrap()
        .iter()
        .map(matching::guide_episode)
        .collect();
    let rows = links.classify(&items, &guide);
    assert_eq!(rows[0].absolute, Some(589));
    assert_eq!(rows[1].absolute, None);
    items[1].title = "After crossover".into();
    items[1].originally_available_at = chrono::NaiveDate::from_ymd_opt(2013, 4, 14);
    items[2].index = Some(50);
    items[2].title = "Next".into();
    items[2].originally_available_at = chrono::NaiveDate::from_ymd_opt(2014, 1, 19);
    let rows = links.classify(&items[1..], &guide);
    assert_eq!(rows[0].absolute, Some(591));
    assert_eq!(rows[1].absolute, None);
    show.episodes = serde_json::to_string(&items).unwrap();
    let tx = db.begin().await.unwrap();
    write_show(&tx, &show).await.unwrap();
    tx.commit().await.unwrap();
    assert!(confirmed(
        &db,
        Reference::Plex {
            machine: "server",
            section: "section",
            show: "show",
            key: "628"
        }
    )
    .await
    .unwrap()
    .is_empty());
}

#[tokio::test]
async fn special_review_requires_the_exact_edition_position_and_filler_claim() {
    let db = fixture().await;
    let mut show = plex_show::Entity::find().one(&db).await.unwrap().unwrap();
    let mut items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
    items.truncate(1);
    assert_eq!(reviews::plan(&db, &show, &items).await.unwrap().len(), 1);
    show.year = Some(2023);
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
    show.year = Some(1999);
    items[0].index = Some(63);
    assert!(reviews::plan(&db, &show, &items).await.unwrap().is_empty());
    items[0].index = Some(39);
    let token = reviews::plan(&db, &show, &items)
        .await
        .unwrap()
        .remove(0)
        .review
        .token;
    let tx = db.begin().await.unwrap();
    reviews::apply(&tx, &show, &[token], true).await.unwrap();
    tx.execute_unprepared("UPDATE episodes SET episode_type='canon' WHERE episode_num=590")
        .await
        .unwrap();
    let guide = series::Entity::find().one(&tx).await.unwrap().unwrap();
    sync_guide(&tx, &guide, HashMap::new()).await.unwrap();
    tx.commit().await.unwrap();
    let after = catalog().audit(&db).await.unwrap();
    assert_eq!(after[0].items[0].current, None);
    assert_eq!(after[0].items[0].status, "special");
    assert_eq!(after[0].items[0].current_kind, EpisodeType::Unknown);
}
