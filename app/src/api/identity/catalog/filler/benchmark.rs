//! Offline benchmark. Only the scorer sees the reference decisions.
mod frozen_upgrade;
mod inference;
mod order_tests;
mod phase3e;
use super::*;

#[test]
fn comparison_separates_missing_coverage_from_opposite_decisions() {
    use EpisodeType::*;
    let mut score = Score::default();
    for (season, before, after) in [
        (0, Canon, Canon),
        (1, Filler, Canon),
        (1, Canon, Unknown),
        (1, Unknown, Mixed),
        (1, Mixed, Filler),
        (1, AnimeCanon, Canon),
        (1, Canon, Canon),
        (1, Unknown, Unknown),
    ] {
        score.add(season, before, after);
    }
    assert_eq!((score.regular, score.specials), (7, 1));
    assert_eq!((score.covered, score.eligible), (5, 4));
    assert_eq!(
        (score.comparable, score.exact, score.same_membership),
        (4, 1, 2)
    );
    assert_eq!((score.gained, score.lost, score.opposite), (2, 2, 2));
}

#[test]
fn mismatched_inventory_or_positions_abort_instead_of_shifting_the_comparison() {
    let r = Reference {
        show: "1".into(),
        season: 2,
        number: 3,
        kind: EpisodeType::Mixed,
        absolute: None,
    };
    assert!(r.matches("1", Some(2), Some(3)));
    assert!(!r.matches("1", Some(2), Some(4)));
    assert!(!r.matches("1", Some(1), Some(3)));
    assert!(!r.matches("2", Some(2), Some(3)));
}

use crate::api::{identity, library};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Default, Serialize)]
struct Score {
    regular: usize,
    specials: usize,
    covered: usize,
    eligible: usize,
    comparable: usize,
    exact: usize,
    same_membership: usize,
    gained: usize,
    lost: usize,
    opposite: usize,
}

impl Score {
    fn add(&mut self, season: i32, before: EpisodeType, after: EpisodeType) {
        if season == 0 {
            self.specials += 1;
            return;
        }
        assert!(season > 0);
        let was = before.collection_eligible(Some(season));
        let now = after.collection_eligible(Some(season));
        self.regular += 1;
        self.covered += usize::from(after != EpisodeType::Unknown);
        self.eligible += usize::from(now);
        self.gained += usize::from(!was && now);
        self.lost += usize::from(was && !now);
        if before != EpisodeType::Unknown && after != EpisodeType::Unknown {
            self.comparable += 1;
            self.exact += usize::from(before == after);
            self.same_membership += usize::from(was == now);
            self.opposite += usize::from(was != now);
        }
    }
}

#[derive(Deserialize)]
struct Reference {
    show: String,
    season: i32,
    number: i32,
    kind: EpisodeType,
    absolute: Option<i32>,
}
impl Reference {
    fn matches(&self, show: &str, season: Option<i32>, number: Option<i32>) -> bool {
        self.show == show && Some(self.season) == season && Some(self.number) == number
    }
}

#[derive(Deserialize)]
struct Sample {
    show: Item,
    items: Vec<Item>,
}
#[derive(Deserialize)]
struct Fixture {
    shows: Vec<Sample>,
    responses: BTreeMap<String, Value>,
}

struct Replay<'a>(&'a BTreeMap<String, Value>);
impl Transport for Replay<'_> {
    async fn get(&mut self, provider: Provider, path: &str) -> Result<Value> {
        assert!(
            match provider {
                Provider::FillerLists => path == "/shows" || path.contains("?limit=500&offset="),
                Provider::Maze => path.ends_with("/episodes"),
                _ => false,
            },
            "unexpected provider request"
        );
        Ok(self.0.get(path).expect("missing frozen response").clone())
    }
}

fn read<T: serde::de::DeserializeOwned>(root: &Path, file: &str) -> T {
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap();
    let bytes = std::fs::read(root.join(file)).unwrap();
    assert_eq!(
        manifest["files"][file],
        format!("{:x}", Sha256::digest(&bytes)),
        "benchmark input changed"
    );
    serde_json::from_slice(&bytes).unwrap()
}

// Replay the inventory boundary used by Plex sync. A fresh run has no
// guides, label decisions, mapping cache or private connection settings.
async fn import(state: &AppState, shows: &[Sample]) {
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await.unwrap();
    let mut ids = identity::external::Snapshot::default();
    let mut keys = BTreeSet::new();
    for Sample { show, items } in shows {
        for item in items {
            assert!(keys.insert(&item.rating_key), "duplicate local item");
        }
        let episodes = serde_json::to_string(items).unwrap();
        tx.execute_raw(sql("INSERT INTO plex_shows(rating_key,machine,section,title,year,pinned,episodes,synced_at)
             VALUES (?,'fixture','1',?,?,0,?,'2026-01-01T00:00:00Z')",
             [show.rating_key.as_str().into(),show.title.as_str().into(),show.year.into(),episodes.into()])).await.unwrap();
        ids.observe(&show.rating_key, items);
    }
    identity::sync_library(&tx, "fixture", &[]).await.unwrap();
    ids.apply(&tx).await.unwrap();
    for sample in shows {
        Capture::new("1", &sample.show, &sample.items)
            .save(&tx, "fixture")
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

async fn identities(state: &AppState) -> BTreeMap<String, Option<String>> {
    let rows = state
        .db
        .query_all_raw(sql(
            "SELECT s.source_key, CASE WHEN d.state='confirmed' THEN p.story_episode_id END
           FROM source_entry e JOIN source_episode s ON s.entry_id=e.id AND s.available=1
           JOIN current_identity i ON i.source_episode_id=s.id
           JOIN identity_decision d ON d.id=i.decision_id
           LEFT JOIN decision_part p ON p.decision_id=d.id
           WHERE e.provider='plex'",
            [],
        ))
        .await
        .unwrap();
    let mut result = BTreeMap::new();
    for row in rows {
        assert!(
            result
                .insert(
                    row.try_get_by_index(0).unwrap(),
                    row.try_get_by_index(1).unwrap()
                )
                .is_none(),
            "duplicate story or multi-part episode"
        );
    }
    result
}

#[derive(Default, Serialize)]
struct NumberComparison {
    same: usize,
    different: usize,
    missing: usize,
}

#[derive(Default, Serialize)]
struct Report {
    shows: usize,
    identified: usize,
    missing_identity: usize,
    reference: Score,
    fresh: Score,
    // Diagnostics only. Neither experiment changes the episode decisions.
    all_explicit_candidates: Score,
    experiment: Score,
    alternate: Score,
    simulated: Score,
    alternate_digest: String,
    alternate_by_series: BTreeMap<String, usize>,
    experiment_differences: Option<usize>,
    preview_differences: Option<usize>,
    // Compatibility with the original paired benchmark output.
    saved_set_differences: Option<usize>,
    #[serde(skip)]
    selected: BTreeMap<String, EpisodeType>,
    applied_numbers: NumberComparison,
    withheld_numbers: NumberComparison,
    labels: BTreeMap<String, usize>,
    transitions: BTreeMap<String, usize>,
    result_digest: String,
}

// Rebuild the original numerical-placeholder experiment independently of
// the stricter review queue. This test-only run never publishes its results.
async fn experiment(state: &AppState, input: &Fixture) -> BTreeMap<String, EpisodeType> {
    let catalog = index(&input.responses["/shows"]).unwrap();
    let mut selected = BTreeMap::new();
    let snapshots = state
        .db
        .query_all_raw(sql(
            "SELECT snapshot_id FROM classification_head WHERE status='complete'",
            [],
        ))
        .await
        .unwrap();
    for row in snapshots {
        let id: String = row.try_get_by_index(0).unwrap();
        let series = Series::read(&state.db, &id).await.unwrap().unwrap();
        let [tv, tm] = ["tvdb", "tmdb"].map(|ns| series.unique(ns).unwrap().unwrap().to_owned());
        let show = &catalog[&(tv, tm)];
        let data = fetch(&mut Replay(&input.responses), &series, show, true)
            .await
            .unwrap();
        let links = order::with_titles(&series, &data.evidence, |title| {
            !title
                .strip_prefix("episode")
                .is_some_and(|n| n.chars().all(char::is_numeric))
        });
        let keys=state.db.query_all_raw(sql(
            "SELECT s.id,s.source_key FROM provider_head h JOIN source_episode s ON s.entry_id=h.entry_id WHERE h.snapshot_id=?",
            [id.into()])).await.unwrap().into_iter().map(|r|
            (r.try_get_by_index::<String>(0).unwrap(),r.try_get_by_index::<String>(1).unwrap())
        ).collect::<BTreeMap<_,_>>();
        let labels = data
            .evidence
            .iter()
            .map(|x| (&x.source, Claim::read(x.raw.as_deref()).proposal()))
            .collect::<BTreeMap<_, _>>();
        for link in links {
            assert!(selected
                .insert(keys[&link.source].clone(), labels[&link.source].unwrap())
                .is_none());
        }
    }
    selected
}

fn differences(
    saved: &BTreeMap<String, EpisodeType>,
    selected: &BTreeMap<String, EpisodeType>,
) -> usize {
    saved
        .keys()
        .chain(selected.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|k| saved.get(*k) != selected.get(*k))
        .count()
}

async fn evaluate(
    state: &AppState,
    shows: &[Sample],
    experiment: &BTreeMap<String, EpisodeType>,
    root: &Path,
) -> Report {
    let reference: BTreeMap<String, Reference> = read(root, "reference.json");
    let ids = identities(state).await;
    let distinct = ids.values().flatten().collect::<BTreeSet<_>>();
    assert_eq!(
        ids.values().flatten().count(),
        distinct.len(),
        "multiple items on one story"
    );
    let mut report = Report {
        shows: shows.len(),
        identified: distinct.len(),
        missing_identity: ids.len() - distinct.len(),
        ..Default::default()
    };
    let mut results = BTreeMap::new();
    let mut alternate_positions = BTreeMap::new();
    for sample in shows {
        let show = &sample.show.rating_key;
        let episodes = library::detail(state, show).await.unwrap();
        assert_eq!(episodes.len(), sample.items.len());
        for (episode, item) in episodes.into_iter().zip(&sample.items) {
            let key = &item.rating_key;
            let old = reference.get(key).expect("unmatched local item");
            assert!(
                old.matches(show, episode.season, episode.number)
                    && old.matches(show, item.parent_index, item.index),
                "inventory position changed"
            );
            let known = ids[key].is_some();
            let proposed = episode
                .label_review
                .as_ref()
                .and_then(|r| r.preview.as_ref())
                .filter(|p| !p.cached && p.proposed.is_some());
            let label = episode.kind;
            assert!(
                label == EpisodeType::Unknown || (known && old.season > 0),
                "classified an unresolved or special episode"
            );
            report.reference.add(old.season, old.kind, old.kind);
            report.fresh.add(old.season, old.kind, label);
            let candidate = proposed.and_then(|p| p.proposed).unwrap_or(label);
            report
                .all_explicit_candidates
                .add(old.season, old.kind, candidate);
            if let Some(k) = experiment.get(key) {
                assert!(label == EpisodeType::Unknown && known && *k == candidate);
                report.experiment.add(old.season, old.kind, candidate);
            }
            let alternate = episode
                .label_review
                .as_ref()
                .is_some_and(LabelReview::alternate_pending);
            if alternate {
                let p = proposed.unwrap();
                assert!(
                    known && label == EpisodeType::Unknown && !p.aired && !p.addition && !p.strict
                );
                report.alternate.add(old.season, old.kind, candidate);
                *report
                    .alternate_by_series
                    .entry(p.slug.clone().unwrap())
                    .or_default() += 1;
                report.selected.insert(key.clone(), candidate);
                alternate_positions.insert(
                    key.clone(),
                    (candidate, p.number, p.maze.clone(), p.alternate.clone()),
                );
            }
            report.simulated.add(
                old.season,
                old.kind,
                if alternate { candidate } else { label },
            );
            if let Some(p) = proposed {
                let counts = if label == EpisodeType::Unknown {
                    &mut report.withheld_numbers
                } else {
                    &mut report.applied_numbers
                };
                match (old.absolute, p.number) {
                    (Some(a), Some(b)) if a == b => counts.same += 1,
                    (Some(_), Some(_)) => counts.different += 1,
                    _ => counts.missing += 1,
                }
            }
            if old.season > 0 {
                *report.labels.entry(label.label().into()).or_default() += 1;
                *report
                    .transitions
                    .entry(format!("{} to {}", old.kind.label(), label.label()))
                    .or_default() += 1;
            }
            results.insert(
                key,
                (known, label, candidate, proposed.and_then(|p| p.number)),
            );
        }
    }
    assert_eq!(
        results.len(),
        reference.len(),
        "some reference episodes disappeared"
    );
    assert_eq!(results.len(), ids.len());
    // Optional research sets never enter the matcher or the state database.
    if root.join("experiments.json").exists() {
        let sets = phase3e::experiments(root);
        let saved = &sets.fl_two_neighbours;
        report.experiment_differences = Some(differences(saved, experiment));
        report.preview_differences = Some(differences(saved, &report.selected));
        // Paired projections assume the historical strict policy was applied.
        if with_auto_policy("complete") {
            assert_eq!(
                report.experiment_differences,
                Some(0),
                "historical experiment no longer reproduces"
            );
            phase3e::compare(sets, &reference, &results, &report.selected);
            report.saved_set_differences = report.preview_differences;
        }
    }
    report.result_digest = fingerprint(&results);
    report.alternate_digest = fingerprint(&alternate_positions);
    report
}

#[tokio::test]
#[ignore = "requires a private frozen classification fixture"]
async fn classification_benchmark() {
    assert!(
        with_auto_policy("complete"),
        "use just benchmark-classification"
    );
    replay().await;
}

#[tokio::test]
#[ignore = "requires a private frozen classification fixture"]
async fn frozen_preview_without_automatic_labels() {
    assert!(!with_auto_policy("complete"));
    replay().await;
}

async fn fresh(input: &Fixture) -> AppState {
    assert!(!input.shows.is_empty());
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    identity::initialize(&db).await.unwrap();
    let state = AppState::new(
        leptos::prelude::get_configuration(None)
            .unwrap()
            .leptos_options,
        db,
    );
    import(&state, &input.shows).await;
    state
}

async fn replay() {
    let root = std::path::PathBuf::from(
        std::env::var_os("SEITEN_BENCHMARK_DIR").expect("set SEITEN_BENCHMARK_DIR"),
    );
    let input: Fixture = read(&root, "fixture.json");
    let state = fresh(&input).await;
    let ids = identities(&state).await;
    let mut previous = None;
    for _ in 0..2 {
        run(&state, &mut Replay(&input.responses), true)
            .await
            .unwrap();
        assert!(
            identities(&state).await == ids,
            "classification changed identity"
        );
        let experiment = experiment(&state, &input).await;
        let result = evaluate(&state, &input.shows, &experiment, &root).await;
        if !with_auto_policy("complete") {
            assert_eq!((result.fresh.covered, result.fresh.eligible), (0, 0));
            assert!(state
                .db
                .query_one_raw(sql("SELECT 1 FROM classification_decision LIMIT 1", []))
                .await
                .unwrap()
                .is_none());
        }
        let json = serde_json::to_string(&result).unwrap();
        if let Some(first) = previous {
            assert_eq!(first, json, "same evidence produced a different result");
            println!("SEITEN_BENCHMARK {json}");
            return;
        }
        previous = Some(json);
        let _writer = state.writer.lock().await;
        state
            .db
            .execute_unprepared("UPDATE classification_head SET checked_at=0")
            .await
            .unwrap();
    }
}
