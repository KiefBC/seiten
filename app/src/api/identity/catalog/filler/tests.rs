use super::*;
use crate::EpisodeType::*;
use sea_orm::Database;
use serde_json::json;

#[test]
fn explicit_only_never_guesses_from_silence_or_viewing_advice() {
    assert_eq!(Claim::read(Some("canon")), Claim::Explicit(Canon));
    assert_eq!(
        Claim::read(Some("anime-canon")),
        Claim::Explicit(AnimeCanon)
    );
    assert_eq!(Claim::read(Some("mixed")), Claim::Explicit(Mixed));
    assert_eq!(Claim::read(Some("filler")), Claim::Explicit(Filler));
    assert_eq!(Claim::read(Some("unknown")), Claim::Unknown);
    assert_eq!(Claim::read(None), Claim::Untagged);
    assert_eq!(Claim::read(Some("not-filler")), Claim::Negative);
    for raw in ["skip", "recap", "false", "flashback"] {
        assert_eq!(Claim::read(Some(raw)), Claim::Unsupported);
    }
    for claim in [
        Claim::Absent,
        Claim::Untagged,
        Claim::Unknown,
        Claim::Negative,
        Claim::Unsupported,
        Claim::Partial,
        Claim::Conflict,
    ] {
        assert_eq!(claim.proposal(), None);
    }
    assert_eq!(impact(Canon, Mixed), "Same collection eligibility");
    assert_eq!(impact(Filler, Canon), "Conflicting classification");
}
pub(super) fn show() -> Value {
    json!({"show":"sample","episodeCount":2,"ids":{"tvdb":10,"tmdb":20,"tvmaze":30},
    "lastChecked":"2025-10-02","status":"finished","counts":{"canon":1,"mixed":1,"unknown":0,"anime-canon":0,"filler":0}})
}
fn page(n: u64) -> Value {
    let mut v = show();
    v["matchedCount"] = json!(2);
    v["licence"] = json!({"url":LICENSE});
    v["sources"] = json!([{"url":"https://en.wikipedia.org/wiki/Example"}]);
    v["episodes"] = json!([{"n":n,"tvmazeId":n+30,"title":format!("Show {n}"),"airdate":"2024-01-02","type":if n==1{"canon"}else{"mixed"}}]);
    v
}
#[test]
fn partial_or_inconsistent_pages_never_form_a_complete_edition() {
    let mut pages = Pages::new(&show()).unwrap();
    assert!(pages.push(&page(1)).is_ok());
    assert!(!pages.complete());
    assert!(pages.push(&page(2)).is_ok());
    assert!(pages.complete());
    for (k, val) in [
        ("matchedCount", json!(1)),
        ("show", json!("other")),
        ("sources", json!([])),
        ("licence", json!({})),
        ("episodes", json!([])),
        ("episodes", page(1)["episodes"].clone()),
    ] {
        let mut pages = Pages::new(&show()).unwrap();
        pages.push(&page(1)).unwrap();
        let mut bad = page(2);
        bad[k] = val;
        assert!(pages.push(&bad).is_err());
    }
}
#[tokio::test]
async fn classification_upgrade_rolls_back_without_altering_v15() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    assert_eq!(
        entity::identity::check_version(&db).await.unwrap(),
        entity::identity::LATEST
    );
    db.execute_unprepared(include_str!("../../tests/drop_evidence.sql"))
        .await
        .unwrap();
    db.execute_unprepared(
        "DELETE FROM identity_migration WHERE version>=16; CREATE TABLE label_notice(bad TEXT)",
    )
    .await
    .unwrap();
    assert!(crate::api::identity::initialize(&db).await.is_err());
    assert_eq!(entity::identity::check_version(&db).await.unwrap(), 15);
    db.execute_unprepared("DROP TABLE label_notice")
        .await
        .unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    entity::identity::check_integrity(&db).await.unwrap();
}

struct Fixture {
    changed: bool,
    offline: bool,
}
impl Transport for Fixture {
    async fn get(&mut self, p: Provider, path: &str) -> Result<Value> {
        if self.offline {
            return Err(Failure::Offline);
        }
        match (p, path) {
            (Provider::FillerLists, "/shows") => {
                Ok(json!({"count":1,"licence":{"url":LICENSE},"shows":[show()]}))
            }
            (Provider::FillerLists, "/shows/sample?limit=500&offset=0") => {
                let mut a = page(1);
                let mut b = page(2);
                if self.changed {
                    a["episodes"][0]["type"] = json!("mixed");
                    b["episodes"][0]["type"] = json!("canon");
                }
                a["episodes"]
                    .as_array_mut()
                    .unwrap()
                    .push(b["episodes"][0].clone());
                Ok(a)
            }
            (Provider::Maze, "/shows/30/episodes") => Ok(
                json!([{"id":31,"name":"Show 1","season":2,"number":1,"airdate":"2024-01-02","type":"regular"},{"id":32,"name":"Show 2","season":2,"number":2,"airdate":"2024-01-02","type":"regular"}]),
            ),
            _ => panic!("unexpected provider path"),
        }
    }
}

#[tokio::test]
async fn proposal_dismissal_restore_correction_refresh_reset_and_undo_are_independent() {
    use crate::api::{identity, library};
    use sea_orm::TransactionTrait;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    identity::initialize(&db).await.unwrap();
    let state = crate::AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    let show:Item=serde_json::from_value(json!({"ratingKey":"7","title":"Unseen","year":2024,"Guid":[{"id":"tvdb://10"},{"id":"tmdb://20"}]})).unwrap();
    let items:Vec<Item>=serde_json::from_value(json!([{"ratingKey":"8","title":"Show 1","parentIndex":2,"index":1,"originallyAvailableAt":"2024-01-02","Guid":[{"id":"tvdb://51"}]}])).unwrap();
    let tx = db.begin().await.unwrap();
    tx.execute_raw(sql("INSERT INTO plex_shows(rating_key,machine,section,title,year,pinned,episodes,synced_at) VALUES ('7','server','a','Unseen',2024,0,?,'2026-01-01T00:00:00Z')",[serde_json::to_string(&items).unwrap().into()])).await.unwrap();
    identity::sync_library(&tx, "server", &[]).await.unwrap();
    let mut ids = identity::external::Snapshot::default();
    ids.observe("7", &items);
    ids.apply(&tx).await.unwrap();
    Capture::new("a", &show, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let refresh = async |changed, offline| {
        db.execute_unprepared("UPDATE classification_head SET checked_at=0")
            .await
            .unwrap();
        run(&state, &mut Fixture { changed, offline }, true)
            .await
            .unwrap();
    };
    let get = async || library::detail(&state, "7").await.unwrap().remove(0);
    let review = async || get().await.label_review.unwrap();
    let change = async |choice: &str| {
        library::set_label(&state, "7", &review().await.token.unwrap(), choice)
            .await
            .unwrap()
    };
    refresh(false, false).await;
    let first = review().await;
    assert_eq!(get().await.kind, Unknown);
    assert!(first.preview.unwrap().addition);
    change("Dismiss").await;
    refresh(false, false).await;
    assert!(review().await.dismissed);
    assert!(
        library::set_label(&state, "7", &first.token.unwrap(), "Filler")
            .await
            .is_err()
    );
    change("Restore").await;
    assert!(!review().await.dismissed);
    change("Dismiss").await;
    refresh(true, false).await;
    assert!(!review().await.dismissed);
    change("Unknown").await;
    assert!(!review().await.preview.unwrap().addition);
    change("Filler").await;
    refresh(false, false).await;
    assert_eq!(get().await.kind, Filler);
    refresh(false, true).await;
    assert_eq!(get().await.kind, Filler);
    assert!(review().await.preview.unwrap().cached);
    change("Reset").await;
    assert!(review().await.manual.is_none());
    change("Undo").await;
    assert_eq!(get().await.kind, Filler);
    db.execute_unprepared(
        "UPDATE plex_shows SET episodes=json_set(episodes,'$[0].title','Translated')",
    )
    .await
    .unwrap();
    assert_eq!(get().await.kind, Filler);
    // Confirm a different source with the same story. No key or file equality is involved.
    db.execute_unprepared(
        "UPDATE source_episode SET available=0 WHERE source_key='8';
         INSERT INTO source_episode(id,entry_id,key_kind,source_key,revision_id,title,airdate)
         SELECT 'new',entry_id,key_kind,'9',revision_id,'Translated',airdate FROM source_episode WHERE source_key='8';
         INSERT INTO episode_position VALUES('new','plex','regular','2',1);
         INSERT INTO identity_decision(id,source_episode_id,state,origin,reason,revision_id)
         SELECT 'new-decision','new','confirmed','manual','episode_review',revision_id FROM source_episode WHERE id='new';
         INSERT INTO decision_part SELECT DISTINCT 'new-decision',1,story_episode_id FROM episode_label;
         INSERT INTO current_identity VALUES('new','new-decision','new-decision');
         UPDATE plex_shows SET episodes=json_set(episodes,'$[0].ratingKey','9')"
    ).await.unwrap();
    assert_eq!(get().await.kind, Filler);
    assert!(!review().await.stale);
    // When the same key is reassigned, its old edit must never apply to a different story.
    change("Mixed").await;
    db.execute_unprepared(
        "INSERT INTO story_episode(id,story_series_id) SELECT 'other',story_series_id FROM story_episode LIMIT 1;
         INSERT INTO identity_decision(id,source_episode_id,state,origin,reason,revision_id)
         SELECT 'changed','new','confirmed','manual','episode_review',revision_id FROM source_episode WHERE id='new';
         INSERT INTO decision_part VALUES('changed',1,'other');
         UPDATE current_identity SET decision_id='changed',last_confirmed_id='changed' WHERE source_episode_id='new'"
    ).await.unwrap();
    assert_eq!(get().await.kind, Unknown);
    assert!(review().await.stale);
}

#[test]
fn distinguish_held_order_and_membership_changes_from_granularity() {
    let proof = Proof {
        source: "s".into(),
        scope: Some("version".into()),
        slug: Some("example".into()),
        checked: Some("2026-01-01".into()),
        status: "complete".into(),
        number: Some(5),
        last: Some(12),
        maze: Some("900".into()),
        raw: Some("canon".into()),
        aired: Some(true),
        year: None,
        tvdb: None,
        tmdb: None,
        maze_season: None,
        maze_number: None,
        previous_number: None,
        next_number: None,
        fresh: true,
    };
    let mut ep: Episode = serde_json::from_value(
        json!({"title":"Test","kind":"Mixed","season":1,"number":5,"absolute":5}),
    )
    .unwrap();
    let review: LabelReview =
        serde_json::from_value(json!({"automatic":"Mixed","stale":false})).unwrap();
    assert!(!proof.preview(&ep, &review).discrepancy);
    ep.kind = Filler;
    assert!(proof.preview(&ep, &review).discrepancy);
    ep.kind = Unknown;
    ep.absolute = Some(6);
    let held = proof.preview(&ep, &review);
    assert!(held.discrepancy && !held.addition);
    ep.absolute = None;
    assert!(proof.preview(&ep, &review).addition);
    ep.season = Some(0);
    assert!(!proof.preview(&ep, &review).addition);
}

#[tokio::test]
async fn approvals_are_atomic_scoped_reversible_and_preserve_user_labels() {
    use crate::api::{identity, library};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    identity::initialize(&db).await.unwrap();
    let state = AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db.clone(),
    );
    let show:Item=serde_json::from_value(json!({"ratingKey":"7","title":"Unseen","year":2024,"Guid":[{"id":"tvdb://10"},{"id":"tmdb://20"}]})).unwrap();
    let items:Vec<Item>=(1..=2).map(|n|serde_json::from_value(json!({"ratingKey":format!("1{n}"),"title":format!("Show {n}"),"parentIndex":2,"index":n,"originallyAvailableAt":"2024-01-02","Guid":[{"id":format!("tvdb://5{n}")}]})).unwrap()).collect();
    let tx = db.begin().await.unwrap();
    tx.execute_raw(sql("INSERT INTO plex_shows(rating_key,machine,section,title,year,pinned,episodes,synced_at) VALUES ('7','server','a','Unseen',2024,0,?,'2026-01-01T00:00:00Z')",[serde_json::to_string(&items).unwrap().into()])).await.unwrap();
    identity::sync_library(&tx, "server", &[]).await.unwrap();
    let mut ids = identity::external::Snapshot::default();
    ids.observe("7", &items);
    ids.apply(&tx).await.unwrap();
    Capture::new("a", &show, &items)
        .save(&tx, "server")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let refresh = async |changed| {
        db.execute_unprepared("UPDATE classification_head SET checked_at=0")
            .await
            .unwrap();
        run(
            &state,
            &mut Fixture {
                changed,
                offline: false,
            },
            true,
        )
        .await
        .unwrap();
    };
    let rows = async || library::detail(&state, "7").await.unwrap();
    let tokens = async || {
        rows()
            .await
            .into_iter()
            .map(|e| e.label_review.unwrap().token.unwrap())
            .collect::<Vec<_>>()
    };
    let save = async |v: &str| {
        library::set_label(&state, "7", &tokens().await[0], v)
            .await
            .unwrap()
    };
    refresh(false).await;
    let tx = db.begin().await.unwrap();
    let head: String = tx
        .query_one_raw(sql("SELECT snapshot_id FROM provider_head", []))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap();
    auto_classify(&tx, &head).await.unwrap();
    auto_classify(&tx, &head).await.unwrap();
    assert_eq!(
        tx.query_one_raw(sql(
            "SELECT count(*) FROM classification_decision WHERE action='automatic'",
            []
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index::<i32>(0)
        .unwrap(),
        2
    );
    tx.rollback().await.unwrap();
    let first = tokens().await;
    assert!(library::approve_labels(&state, "7", vec![]).await.is_err());
    assert!(
        library::approve_labels(&state, "7", vec![first[0].clone(); 2])
            .await
            .is_err()
    );
    let busy = state.library_gate.lock().await;
    assert!(library::approve_labels(&state, "7", first.clone())
        .await
        .is_err());
    drop(busy);
    db.execute_unprepared("CREATE TRIGGER interrupted BEFORE INSERT ON classification_decision WHEN (SELECT count(*) FROM classification_decision)=1 BEGIN SELECT RAISE(ABORT,'interrupted'); END").await.unwrap();
    assert!(library::approve_labels(&state, "7", first.clone())
        .await
        .is_err());
    assert!(rows().await.iter().all(|e| e.kind == Unknown));
    db.execute_unprepared("DROP TRIGGER interrupted")
        .await
        .unwrap();
    refresh(true).await;
    assert!(library::approve_labels(&state, "7", first).await.is_err());
    let fresh = tokens().await;
    library::approve_labels(&state, "7", fresh.clone())
        .await
        .unwrap();
    assert!(library::approve_labels(&state, "7", fresh).await.is_err());
    assert_eq!(
        rows().await.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [Mixed, Canon]
    );
    refresh(false).await;
    assert_eq!(rows().await[0].kind, Mixed);
    save("Filler").await;
    assert!(
        library::set_label(&state, "7", &tokens().await[0], "Accept")
            .await
            .is_err()
    );
    save("Reset").await;
    assert_eq!(rows().await[0].kind, Mixed);
    save("Withdraw").await;
    assert_eq!(rows().await[0].kind, Unknown);
    save("Accept").await;
    assert_eq!(rows().await[0].kind, Canon);
    let tx = db.begin().await.unwrap();
    let head: String = tx
        .query_one_raw(sql("SELECT snapshot_id FROM provider_head", []))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap();
    auto_classify(&tx, &head).await.unwrap();
    assert_eq!(
        tx.query_one_raw(sql("SELECT count(*) FROM classification_decision", []))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index::<i32>(0)
            .unwrap(),
        4
    );
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn review_upgrade_rolls_back_and_retries_without_losing_v16() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    db.execute_unprepared("DROP TABLE classification_order_link; DROP TABLE standard_edition; DROP TABLE classification_decision; DROP TABLE provider_review_event;
        DELETE FROM identity_migration WHERE version>=17; CREATE TABLE classification_decision(bad TEXT)").await.unwrap();
    assert!(crate::api::identity::initialize(&db).await.is_err());
    assert_eq!(entity::identity::check_version(&db).await.unwrap(), 16);
    assert!(db
        .query_one_raw(sql(
            "SELECT 1 FROM sqlite_master WHERE name='provider_review_event'",
            []
        ))
        .await
        .unwrap()
        .is_none());
    db.execute_unprepared("DROP TABLE classification_decision")
        .await
        .unwrap();
    crate::api::identity::initialize(&db).await.unwrap();
    assert_eq!(
        entity::identity::check_version(&db).await.unwrap(),
        entity::identity::LATEST
    );
}
