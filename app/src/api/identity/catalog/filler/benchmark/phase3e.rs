//! Paired, gap-only simulations. These projections never enter the decision ledger.
use super::*;
use EpisodeType::*;

#[test]
fn paired_comparison_counts_each_story_once_and_preserves_decisions() {
    let mut paired = Paired::default();
    for (current, order, extra) in [
        (Mixed, None, Some(Filler)),
        (Unknown, Some(Canon), Some(Mixed)),
        (Unknown, Some(Filler), None),
        (Unknown, None, Some(AnimeCanon)),
        (Unknown, None, None),
    ] {
        paired.add(1, Canon, current, order, extra);
    }
    assert_eq!(paired.overlap, 1);
    assert_eq!(paired.differences, 1);
    assert_eq!(paired.order.covered, 3);
    assert_eq!(paired.evidence.covered, 3);
    assert_eq!(paired.combined.covered, 4);
    assert_eq!(paired.combined.eligible, 3);
    assert_eq!(paired.combined.opposite, 1);
    assert_eq!(paired.combined.exact, 1);
}

#[test]
fn simulations_never_fill_specials_or_unresolved_positions() {
    assert_eq!(proposal(false, 1, Some(Mixed)), None);
    assert_eq!(proposal(true, 0, Some(Canon)), None);
    assert_eq!(proposal(true, 1, Some(Unknown)), None);
    assert_eq!(proposal(true, 1, Some(Filler)), Some(Filler));
}

#[derive(Default, Serialize)]
struct Paired {
    order: Score,
    evidence: Score,
    combined: Score,
    overlap: usize,
    differences: usize,
    conflicts: usize,
}

fn proposal(known: bool, season: i32, label: Option<EpisodeType>) -> Option<EpisodeType> {
    label.filter(|kind| known && season > 0 && *kind != Unknown)
}

impl Paired {
    fn add(
        &mut self,
        season: i32,
        before: EpisodeType,
        current: EpisodeType,
        order: Option<EpisodeType>,
        extra: Option<EpisodeType>,
    ) {
        let fill = |value: Option<EpisodeType>| {
            if current == Unknown {
                value.unwrap_or(Unknown)
            } else {
                current
            }
        };
        self.order.add(season, before, fill(order));
        self.evidence.add(season, before, fill(extra));
        // Ordering wins ties only for reproducing the original arithmetic.
        self.combined.add(season, before, fill(order.or(extra)));
        if let (Some(a), Some(b)) = (order, extra) {
            self.overlap += 1;
            self.differences += usize::from(a != b);
            self.conflicts += usize::from(
                a.collection_eligible(Some(season)) != b.collection_eligible(Some(season)),
            );
        }
    }
}

type Outcome = (bool, EpisodeType, EpisodeType, Option<i32>);
type Labels = BTreeMap<String, EpisodeType>;

#[derive(Deserialize)]
pub(super) struct Experiments {
    fl_strict: Labels,
    fl_held: Labels,
    pub(super) fl_two_neighbours: Labels,
    afp_primary: Labels,
}

pub(super) fn experiments(root: &Path) -> Experiments {
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(root.join("run.json")).unwrap()).unwrap();
    let bytes = std::fs::read(root.join("experiments.json")).unwrap();
    assert_eq!(
        manifest["files"]["experiments.json"],
        format!("{:x}", Sha256::digest(&bytes))
    );
    let mut data: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data["experiment_only"], true);
    serde_json::from_value(data["sets"].take()).unwrap()
}

// Read the frozen experimental joins only after the actual application pass.
// The reference is for scoring. It never supplies an identity, order or claim.
pub(super) fn compare(
    mut sets: Experiments,
    reference: &BTreeMap<String, Reference>,
    results: &BTreeMap<&String, Outcome>,
    selected: &Labels,
) {
    let mut paired = Paired::default();
    let mut preview = Paired::default();
    for (&key, &(known, label, candidate, _)) in results {
        let old = &reference[key];
        let eligible_claim = |k| proposal(known, old.season, k);
        assert_eq!(sets.fl_strict.remove(key), eligible_claim(Some(label)));
        let held = sets.fl_held.remove(key);
        assert_eq!(
            held,
            eligible_claim((label == Unknown).then_some(candidate))
        );
        let order = sets.fl_two_neighbours.remove(key);
        let extra = sets.afp_primary.remove(key);
        if order.is_some() {
            assert_eq!(order, held);
        }
        if extra.is_some() {
            assert_eq!(label, Unknown);
        }
        assert_eq!(extra, eligible_claim(extra));
        paired.add(old.season, old.kind, label, order, extra);
        let actual = selected.get(key).copied();
        if actual.is_some() {
            assert_eq!(actual, held);
        }
        preview.add(old.season, old.kind, label, actual, extra);
    }
    assert!(
        sets.fl_strict.is_empty()
            && sets.fl_held.is_empty()
            && sets.fl_two_neighbours.is_empty()
            && sets.afp_primary.is_empty()
    );
    println!(
        "SEITEN_PREVIEW_PAIRED {}",
        serde_json::to_string(&preview).unwrap()
    );
    println!("SEITEN_PAIRED {}", serde_json::to_string(&paired).unwrap());
}

// Exercise the real reviewer entry points on fresh data, independently of
// both the historical scorer and the archived install. No Plex transport.
#[tokio::test]
#[ignore = "requires the frozen inventory and explicit opt-in policy"]
async fn paired_review_rehearsal() {
    assert!(with_auto_policy("complete"));
    let root = std::path::PathBuf::from(std::env::var_os("SEITEN_BENCHMARK_DIR").unwrap());
    let input: Fixture = read(&root, "fixture.json");
    let state = fresh(&input).await;
    let ids = identities(&state).await;
    run(&state, &mut Replay(&input.responses), true)
        .await
        .unwrap();
    let mut observed = Labels::new();
    let mut missing = BTreeMap::new();
    let mut numbers = BTreeMap::new();
    let mut approvals = 0;
    for sample in &input.shows {
        let key = &sample.show.rating_key;
        let original = library::detail(&state, key).await.unwrap();
        let mut first = None;
        for (ep, item) in original.iter().zip(&sample.items) {
            if ids[&item.rating_key].is_none() {
                assert_eq!(ep.kind, Unknown);
                assert!(ep.label_review.as_ref().is_none_or(|r| r.preview.is_none()));
                *missing.entry(sample.show.title.as_str()).or_insert(0) += 1;
            }
            if sample.show.title.eq_ignore_ascii_case("dr. stone")
                && ep.season == Some(3)
                && ep.kind != Unknown
            {
                let preview = ep.label_review.as_ref().unwrap().preview.as_ref().unwrap();
                assert!(preview.aired && preview.alternate.is_none());
                numbers.insert(item.rating_key.clone(), preview.number.unwrap());
            }
        }
        for (index, (ep, item)) in original.iter().zip(&sample.items).enumerate() {
            let Some(review) = ep.label_review.as_ref().filter(|r| r.can_accept()) else {
                continue;
            };
            let proof = review.preview.as_ref().unwrap();
            if proof.aired || proof.strict {
                continue;
            }
            assert!(!proof.addition && !proof.cached);
            assert!(ids[&item.rating_key].is_some() && ep.season.unwrap() > 0);
            assert_eq!((ep.kind, ep.absolute), (Unknown, None));
            let label = proof.proposed.unwrap();
            assert!(observed.insert(item.rating_key.clone(), label).is_none());
            first.get_or_insert((index, review.token.as_deref().unwrap(), label));
        }
        let Some((index, token, label)) = first else {
            continue;
        };
        assert!(library::approve_labels(&state, key, vec![token.into()])
            .await
            .is_err());
        library::set_label(&state, key, token, "Accept")
            .await
            .unwrap();
        assert!(library::set_label(&state, key, token, "Accept")
            .await
            .is_err());
        let accepted = library::detail(&state, key).await.unwrap();
        for (i, (ep, old)) in accepted.iter().zip(&original).enumerate() {
            assert_eq!(ep.absolute, old.absolute);
            assert_eq!(ep.kind, if i == index { label } else { old.kind });
        }
        let undo = accepted[index]
            .label_review
            .as_ref()
            .unwrap()
            .token
            .as_deref()
            .unwrap();
        library::set_label(&state, key, undo, "Withdraw")
            .await
            .unwrap();
        let restored = library::detail(&state, key).await.unwrap();
        assert!(restored
            .iter()
            .map(|e| (e.kind, e.absolute))
            .eq(original.iter().map(|e| (e.kind, e.absolute))));
        approvals += 1;
    }
    assert!(ids == identities(&state).await);
    assert_eq!(
        missing,
        BTreeMap::from([("One Piece", 115), ("Blood of Zeus", 24)])
    );
    let history: BTreeMap<String, Reference> = read(&root, "reference.json");
    assert_eq!(numbers.len(), 18);
    for (id, number) in numbers {
        assert_eq!(history[&id].absolute, Some(number + 1));
    }
    let saved = experiments(&root);
    assert!(
        !observed.is_empty(),
        "no individual alternate-order previews"
    );
    assert!(observed
        .iter()
        .all(|(k, v)| saved.fl_two_neighbours.get(k) == Some(v)));
    let eligible = observed
        .values()
        .filter(|v| v.collection_eligible(Some(1)))
        .count();
    println!("SEITEN_REVIEW previews={} potentially_eligible={eligible} approved_and_withdrawn={approvals}",observed.len());
}
