//! Separate from fresh scoring. SQLite only ever opens a private, disposable copy.
use super::*;
use entity::{identity as migration, plex_show};
use sea_orm::{Database, DatabaseConnection, EntityTrait};
use std::{fs, path::PathBuf};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        // Includes SQLite sidecars and the automatic pre-migration backup.
        fs::remove_dir_all(&self.0).unwrap();
    }
}

async fn rows(db: &DatabaseConnection, query: &str) -> Vec<String> {
    db.query_all_raw(sql(query, []))
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.try_get_by_index::<String>(0).unwrap())
        .collect::<Vec<_>>()
}

async fn ledger(db: &DatabaseConnection) -> (Vec<String>, Vec<String>) {
    let stories = rows(db,
        "SELECT json_array(s.id,i.decision_id,i.last_confirmed_id,d.reason,p.story_episode_id,
                          b.tvdb,b.tmdb,b.active,b.season,b.number)
        FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
        JOIN current_identity i ON i.source_episode_id=s.id
        JOIN identity_decision d ON d.id=i.decision_id
        JOIN decision_part p ON p.decision_id=d.id
        LEFT JOIN episode_binding b ON b.source_episode_id=s.id AND b.story_episode_id=p.story_episode_id
        WHERE e.provider='plex' AND s.available=1 AND d.state='confirmed'
        ORDER BY s.id,p.sequence",
    )
    .await;
    let reviews = rows(
        db,
        "SELECT json_array(entry_id,source_episode_id,rule_id,evidence)
        FROM episode_review ORDER BY source_episode_id",
    )
    .await;
    assert_eq!((stories.len(), reviews.len()), (8410, 1382));
    (stories, reviews)
}

// Restore only the public identifier observations that v13 didn't store.
// Require exactly the same edition and episodes before translating fixture keys.
async fn observe(state: &AppState, shows: &mut [Sample]) -> BTreeMap<String, String> {
    let mut fixture_keys = BTreeMap::new();
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await.unwrap();
    let mut saved = BTreeMap::new();
    for row in plex_show::Entity::find().all(&tx).await.unwrap() {
        assert!(saved.insert((row.title.clone(), row.year), row).is_none());
    }
    for Sample { show, items } in shows {
        let row = saved
            .remove(&(show.title.clone(), show.year))
            .expect("different edition");
        let local: Vec<Item> = serde_json::from_str(&row.episodes).unwrap();
        assert_eq!(items.len(), local.len());
        let mut keys = BTreeMap::new();
        for item in local {
            assert!(keys.insert((item.parent_index, item.index), item).is_none());
        }
        let key = std::mem::replace(&mut show.rating_key, row.rating_key);
        assert!(fixture_keys.insert(show.rating_key.clone(), key).is_none());
        for item in items.iter_mut() {
            let old = keys
                .remove(&(item.parent_index, item.index))
                .expect("different position");
            assert!(
                old.title == item.title
                    && old.originally_available_at == item.originally_available_at
            );
            item.rating_key = old.rating_key;
        }
        Capture::new(&row.section, show, items)
            .save(&tx, &row.machine)
            .await
            .unwrap();
    }
    assert!(saved.is_empty());
    tx.commit().await.unwrap();
    fixture_keys
}

async fn verify_library(
    state: &AppState,
    root: &Path,
    shows: &[Sample],
    fixture_keys: &BTreeMap<String, String>,
) -> (usize, usize) {
    let reference: BTreeMap<String, Reference> = read(root, "reference.json");
    let mut expected = BTreeMap::new();
    for r in reference.into_values() {
        assert!(expected
            .insert((r.show, r.season, r.number), (r.kind, r.absolute))
            .is_none());
    }
    let (mut reviewed, mut eligible, mut unknown) = (0, 0, 0);
    let (mut pending, mut additions) = (0, 0);
    let mut order_differences = BTreeSet::new();
    for Sample { show, .. } in shows {
        let key = &fixture_keys[&show.rating_key];
        for ep in library::detail(state, &show.rating_key).await.unwrap() {
            let position = (key.clone(), ep.season.unwrap(), ep.number.unwrap());
            assert_eq!(expected.remove(&position), Some((ep.kind, ep.absolute)));
            eligible += usize::from(ep.kind.collection_eligible(ep.season));
            unknown += usize::from(ep.season != Some(0) && ep.kind == EpisodeType::Unknown);
            if let Some(review) = ep.label_review.as_ref().filter(|r| r.alternate_pending()) {
                let proposal = review.preview.as_ref().unwrap();
                assert!(!proposal.addition && !proposal.discrepancy);
                assert_eq!((ep.kind, ep.absolute), (EpisodeType::Unknown, None));
                assert_eq!(proposal.slug.as_deref(), Some("one-piece"));
                pending += 1;
                additions += usize::from(proposal.proposed.unwrap().collection_eligible(ep.season));
            }
            if let Some(p) = ep.label_review.as_ref().and_then(|r| r.preview.as_ref()) {
                if let Some(absolute) = ep.absolute.filter(|_| p.aired && p.number != ep.absolute) {
                    assert_eq!(p.slug.as_deref(), Some("dr-stone"));
                    assert_eq!(ep.season, Some(3));
                    assert_eq!(p.number.unwrap() + 1, absolute);
                    assert_eq!(p.proposed, Some(ep.kind));
                    assert!(p.alternate.is_none() && p.discrepancy && !p.supported);
                    order_differences.insert(ep.number.unwrap());
                }
            }
            if show.title == "Blood of Zeus" && show.year == Some(2020) {
                assert_eq!(ep.kind, EpisodeType::AnimeCanon);
                assert!(ep.label_review.is_some_and(|r| r.file_title_identified));
                reviewed += 1;
            }
        }
    }
    assert!(expected.is_empty());
    assert_eq!(
        order_differences,
        (1..=22).filter(|n| ![8, 12, 13, 15].contains(n)).collect()
    );
    assert_eq!((pending, additions), (8, 8));
    assert_eq!((reviewed, eligible, unknown), (24, 6656, 909));
    (pending, additions)
}

#[tokio::test]
#[ignore = "requires the private frozen v13 backup and provider responses"]
async fn frozen_upgrade_preserves_reviewed_stories_and_collection_membership() {
    assert!(
        !with_auto_policy("complete"),
        "run the upgrade with automatic policy off"
    );
    let root = PathBuf::from(std::env::var_os("SEITEN_BENCHMARK_DIR").unwrap());
    let dir = std::env::temp_dir().join(format!("seiten-upgrade-{}", Uuid::new_v4()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir).unwrap();
    let scratch = Scratch(dir);
    let copy = scratch.0.join("copy.sqlite");
    let name = "reference-v13.sqlite";
    fs::copy(root.join(name), &copy).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["files"][name],
        format!("{:x}", Sha256::digest(fs::read(&copy).unwrap()))
    );
    let url = url::Url::from_file_path(&copy).unwrap();
    let db = Database::connect(format!("sqlite://{}?mode=rw", url.path()))
        .await
        .unwrap();
    migration::check_integrity(&db).await.unwrap();
    assert_eq!(migration::check_version(&db).await.unwrap(), 13);
    let before = ledger(&db).await;
    let backup = identity::initialize(&db)
        .await
        .unwrap()
        .expect("missing backup");
    assert!(backup.starts_with(scratch.0.canonicalize().unwrap()));
    assert_eq!(
        migration::check_version(&db).await.unwrap(),
        migration::LATEST
    );
    assert!(identity::initialize(&db).await.unwrap().is_none());
    assert!(ledger(&db).await == before);
    let state = AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db,
    );
    let mut input: Fixture = read(&root, "fixture.json");
    let fixture_keys = observe(&state, &mut input.shows).await;
    let mut previous = None;
    for _ in 0..2 {
        {
            let _writer = state.writer.lock().await;
            state
                .db
                .execute_unprepared("UPDATE classification_head SET checked_at=0")
                .await
                .unwrap();
        }
        run(&state, &mut Replay(&input.responses), true)
            .await
            .unwrap();
        assert!(ledger(&state.db).await == before);
        migration::check_integrity(&state.db).await.unwrap();
        let counts = verify_library(&state, &root, &input.shows, &fixture_keys).await;
        assert!(
            rows(&state.db, "SELECT action FROM classification_decision")
                .await
                .is_empty()
        );
        let links = rows(
            &state.db,
            "SELECT json_array(l.scope_id,l.source_episode_id,l.preceding,l.following,l.guard)
             FROM classification_order_link l JOIN classification_head h ON l.scope_id=h.scope_id
             WHERE h.status='complete' ORDER BY l.scope_id,l.source_episode_id",
        )
        .await;
        assert!(!links.is_empty());
        if let Some((first, prior_counts)) = previous {
            assert!(links == first);
            assert_eq!(counts, prior_counts);
            println!(
                "SEITEN_UPGRADE order_links={} pending={} possible_additions={}",
                links.len(),
                counts.0,
                counts.1
            );
        }
        previous = Some((links, counts));
    }
    state.db.close().await.unwrap();
}
