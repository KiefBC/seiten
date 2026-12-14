use super::super::super::compare::Episode as LocalEpisode;
use super::*;

#[tokio::test]
async fn alternate_order_requires_individual_review_and_current_neighbours() {
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    identity::initialize(&db).await.unwrap();
    let state = AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    import(&state, &[alternate_sample()]).await;
    let responses = alternate_fixture();
    let refresh = async |responses: &BTreeMap<String, Value>| {
        db.execute_unprepared("UPDATE classification_head SET checked_at=0")
            .await
            .unwrap();
        run(&state, &mut Replay(responses), true).await.unwrap();
    };
    let get = async || library::detail(&state, "7").await.unwrap().remove(1);
    let review = async || get().await.label_review.unwrap();
    let token = async || review().await.token.unwrap();
    let change = async |action: &str| {
        library::set_label(&state, "7", &token().await, action)
            .await
            .unwrap()
    };
    let original = identities(&state).await;
    refresh(&responses).await;
    assert_eq!(get().await.kind, EpisodeType::Unknown);
    assert_eq!(get().await.absolute, None);
    assert!(
        review().await.can_accept(),
        "two direct neighbours should allow individual review"
    );
    assert!(!review().await.preview.unwrap().addition);
    assert!(library::approve_labels(&state, "7", vec![token().await])
        .await
        .is_err());
    change("Dismiss").await;
    refresh(&responses).await;
    assert!(review().await.dismissed);
    change("Restore").await;
    let old = token().await;
    let mut partial = responses.clone();
    partial.insert("/shows/30/episodes".into(), serde_json::json!([]));
    refresh(&partial).await;
    assert!(review().await.preview.unwrap().cached);
    assert!(!review().await.can_accept());
    assert!(library::set_label(&state, "7", &old, "Accept")
        .await
        .is_err());
    refresh(&responses).await;
    change("Filler").await;
    refresh(&responses).await;
    assert_eq!(get().await.kind, EpisodeType::Filler);
    assert!(!review().await.can_accept());
    change("Undo").await;
    change("Accept").await;
    assert_eq!(get().await.kind, EpisodeType::Mixed);
    assert_eq!(get().await.absolute, None);
    change("Withdraw").await;
    assert_eq!(get().await.kind, EpisodeType::Unknown);
    assert!(original == identities(&state).await);
    let old = token().await;
    db.execute_unprepared("UPDATE source_episode SET available=0 WHERE source_key='11'")
        .await
        .unwrap();
    assert!(library::set_label(&state, "7", &old, "Accept")
        .await
        .is_err());
}

fn alternate_sample() -> Sample {
    let show = serde_json::from_value(serde_json::json!({
        "ratingKey":"7","title":"Unseen","year":2024,
        "Guid":[{"id":"tvdb://10"},{"id":"tmdb://20"}]
    }))
    .unwrap();
    let items = (1..=3)
        .map(|n| {
            serde_json::from_value(serde_json::json!({
                "ratingKey":format!("1{n}"),"title":format!("Voyage {n}"),"parentIndex":2,"index":n,
                "originallyAvailableAt":format!("2024-01-0{n}"),"Guid":[{"id":format!("tvdb://5{n}")}]
            })).unwrap()
        })
        .collect();
    Sample { show, items }
}

fn alternate_fixture() -> BTreeMap<String, Value> {
    use serde_json::json;
    let mut show = super::super::tests::show();
    show["episodeCount"] = json!(3);
    show["counts"]["canon"] = json!(2);
    let index = json!({"count":1,"licence":{"url":LICENSE},"shows":[show]});
    let mut page = show;
    page["licence"] = json!({"url":LICENSE});
    page["sources"] = json!([{"url":"https://example.org"}]);
    page["matchedCount"] = json!(3);
    page["episodes"] = json!((1..=3)
        .map(|n| json!({
            "n":n,"tvmazeId":30+n,"title":format!("Voyage {n}"),
            "airdate":format!("2024-01-0{n}"),"type":if n==2{"mixed"}else{"canon"}
        }))
        .collect::<Vec<_>>());
    let maze = json!((1..=3)
        .map(|n| json!({
            "id":30+n,"name":format!("Voyage {n}"),"airdate":format!("2024-01-0{n}"),
            "season":1,"number":n+10,"type":"regular"
        }))
        .collect::<Vec<_>>());
    BTreeMap::from([
        ("/shows".into(), index),
        ("/shows/sample?limit=500&offset=0".into(), page),
        ("/shows/30/episodes".into(), maze),
    ])
}

fn trio() -> Series {
    let mut s = Series {
        standard: true,
        year: Some(2024),
        ..Default::default()
    };
    s.ids
        .extend([("tvdb".into(), "10".into()), ("tmdb".into(), "20".into())]);
    for n in 1..=3 {
        s.items.insert(
            n.to_string(),
            LocalEpisode {
                title: format!("Voyage {n}"),
                position: Some((2, n)),
                date: format!("2024-01-0{n}").parse().ok(),
                story: Some(n.to_string()),
                confirmed_regular: true,
                ..Default::default()
            },
        );
    }
    s
}

#[tokio::test]
async fn order_needs_three_unambiguous_stories_on_the_same_edition() {
    let fixture = alternate_fixture();
    let find = async |s: &Series, data: &BTreeMap<String, Value>| {
        fetch(&mut Replay(data), s, &data["/shows"]["shows"][0], true).await
    };
    let mut data = find(&trio(), &fixture).await.unwrap();
    assert_eq!(data.links.len(), 1);
    let link = &data.links[0];
    assert_eq!((&*link.source, link.maze), ("2", (1, 12)));
    let mut revised = trio();
    revised.items.get_mut("1").unwrap().decision = "different".into();
    assert!(order::select(&revised, &data.evidence).is_empty());
    let last = data.evidence.iter_mut().find(|e| e.source == "3").unwrap();
    last.absolute = 4;
    assert!(order::select(&trio(), &data.evidence).is_empty());
    for change in [
        |s: &mut Series| {
            s.standard = false;
        },
        |s: &mut Series| {
            s.items.remove("1");
        },
        |s: &mut Series| {
            s.items.remove("3");
        },
        |s: &mut Series| {
            s.items.get_mut("1").unwrap().position = Some((1, 1));
        },
        |s: &mut Series| {
            s.items.get_mut("3").unwrap().position = Some((0, 3));
        },
        |s: &mut Series| {
            s.items.get_mut("2").unwrap().confirmed_regular = false;
        },
        |s: &mut Series| {
            s.items.get_mut("2").unwrap().blocked = true;
        },
        |s: &mut Series| {
            s.items.get_mut("3").unwrap().story = Some("1".into());
        },
        |s: &mut Series| {
            s.items
                .get_mut("3")
                .unwrap()
                .selected
                .insert("tvmaze".into(), "999".into());
        },
        |s: &mut Series| {
            s.items.insert(
                "4".into(),
                LocalEpisode {
                    position: Some((2, 3)),
                    ..Default::default()
                },
            );
        },
        |s: &mut Series| {
            s.items.insert(
                "4".into(),
                LocalEpisode {
                    title: "Voyage 2!".into(),
                    date: "2024-01-02".parse().ok(),
                    ..Default::default()
                },
            );
        },
    ] {
        let mut s = trio();
        change(&mut s);
        assert!(find(&s, &fixture).await.unwrap().links.is_empty());
    }
    for (namespace, id) in [("tvdb", "11"), ("tmdb", "99"), ("tvmaze", "999")] {
        let mut other_edition = trio();
        other_edition.selected.insert(namespace.into(), id.into());
        assert!(matches!(
            find(&other_edition, &fixture).await,
            Err(Failure::Conflict)
        ));
    }
    let mut remake = trio();
    remake.year = Some(2000);
    assert!(matches!(
        find(&remake, &fixture).await,
        Err(Failure::Conflict)
    ));
    let path = "/shows/30/episodes";
    let page = "/shows/sample?limit=500&offset=0";
    for title in ["", "Episode 1", "Untitled", "TBA", "01"] {
        let mut copy = fixture.clone();
        copy.get_mut(path).unwrap()[0]["name"] = title.into();
        copy.get_mut(page).unwrap()["episodes"][0]["title"] = title.into();
        let mut s = trio();
        s.items.get_mut("1").unwrap().title = title.into();
        assert!(find(&s, &copy).await.unwrap().links.is_empty());
    }
    let mut copy = fixture.clone();
    copy.get_mut(path).unwrap()[0]["type"] = "special".into();
    assert!(matches!(find(&trio(), &copy).await, Err(Failure::Partial)));
    let mut copy = fixture.clone();
    copy.get_mut(path).unwrap()[0]["airdate"] = "2024-01-02".into();
    assert!(find(&trio(), &copy).await.unwrap().links.is_empty());
    copy.get_mut(path).unwrap()[0]["name"] = "Voyage 2".into();
    assert!(find(&trio(), &copy).await.unwrap().links.is_empty());
    let mut copy = fixture.clone();
    copy.get_mut(page).unwrap()["episodes"][0]["airdate"] = "2024-01-02".into();
    copy.get_mut(page).unwrap()["episodes"][0]["title"] = "Voyage 2".into();
    assert!(find(&trio(), &copy).await.unwrap().links.is_empty());
    // Same-day broadcasts are distinct when all three sources distinguish the titles.
    let mut same_day = trio();
    same_day.items.get_mut("1").unwrap().date = "2024-01-02".parse().ok();
    let mut copy = fixture.clone();
    copy.get_mut(page).unwrap()["episodes"][0]["airdate"] = "2024-01-02".into();
    copy.get_mut(path).unwrap()[0]["airdate"] = "2024-01-02".into();
    assert_eq!(find(&same_day, &copy).await.unwrap().links.len(), 1);
}

#[tokio::test]
async fn stale_or_weaker_refresh_cannot_replace_complete_alternate_evidence() {
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    identity::initialize(&db).await.unwrap();
    let state = AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    import(&state, &[alternate_sample()]).await;
    let mut fixture = alternate_fixture();
    let refresh = async |fixture: &BTreeMap<String, Value>, with_maze| {
        db.execute_unprepared("UPDATE classification_head SET checked_at=0")
            .await
            .unwrap();
        run(&state, &mut Replay(fixture), with_maze).await.unwrap();
        library::detail(&state, "7")
            .await
            .unwrap()
            .remove(1)
            .label_review
            .unwrap()
    };
    let first = refresh(&fixture, true).await;
    assert!(first.alternate_pending());
    let mut incomplete = fixture.clone();
    incomplete.get_mut("/shows/30/episodes").unwrap()[1]["name"] = Value::Null;
    let partial = refresh(&incomplete, true).await.preview.unwrap();
    assert!(partial.cached && partial.alternate.is_some());
    let cached = refresh(&fixture, false).await.preview.unwrap();
    assert!(cached.cached && cached.alternate.is_some());
    fixture.get_mut("/shows").unwrap()["shows"][0]["lastChecked"] = "2024-01-01".into();
    fixture.get_mut("/shows/sample?limit=500&offset=0").unwrap()["lastChecked"] =
        "2024-01-01".into();
    let stale = refresh(&fixture, true).await;
    assert!(!stale.can_accept());
    assert_eq!(
        stale.preview.unwrap().checked,
        first.preview.unwrap().checked
    );
}
