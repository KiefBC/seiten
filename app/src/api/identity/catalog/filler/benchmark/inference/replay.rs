//! Pinned, local-only source audit. Never fetch missing responses.
use super::*;
use std::path::PathBuf;

#[derive(Default)]
struct Matches {
    strict: BTreeMap<String, Story>,
    other_order: BTreeSet<String>,
}

fn pinned(file: &Path, sha: &str) -> Value {
    let bytes = std::fs::read(file).expect("missing local audit file");
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), sha);
    serde_json::from_slice(&bytes).unwrap()
}

fn series_ids(show: &Item) -> Option<(u64, String)> {
    let ids = ids(show, "show");
    let one = |ns: &str| {
        let mut values = ids.iter().filter(|(kind, _)| kind == ns);
        let (_, value) = values.next()?;
        values.next().is_none().then_some(value.clone())
    };
    Some((one("tvdb")?.parse().ok()?, one("imdb")?))
}

// Expand the publisher's exception list solely to replicate the exploratory
// comparison. Schema 1 provides no affirmative finalized review intervals.
// An Omission must never be interpreted as an explicit label or a Scope.
fn marks(guide: &Value) -> BTreeMap<u64, Mark> {
    let mut result = BTreeMap::new();
    let total = positive(&guide["episodes"]).unwrap();
    for range in guide["ranges"].as_array().unwrap() {
        let start = positive(&range["from"]).unwrap();
        let end = positive(&range["to"]).unwrap();
        assert!(start <= end && end <= total);
        let mark = match range["kind"].as_str().unwrap() {
            "mixed" => Mark::Mixed,
            "filler" => Mark::Filler,
            "recap" => Mark::Recap,
            "novel_adaptation" => Mark::Novel,
            _ => panic!("unsupported guide mark"),
        };
        for n in start..=end {
            assert!(result.insert(n, mark).is_none());
        }
    }
    let default = if guide["partial"] == true {
        Mark::Partial
    } else if guide["canon"].is_object() {
        Mark::Adapted
    } else {
        Mark::Omission
    };
    for n in 1..=total {
        result.entry(n).or_insert(default);
    }
    result
}

fn reconstruct(
    root: &Path,
    input: &Fixture,
    confirmed: &BTreeMap<String, Option<String>>,
) -> Matches {
    let guides = pinned(
        &root.join("mat.json"),
        "683f5a48cff11a63cea1f5827da812d2237dc94dedb7a568e82d5808493530d6",
    );
    let facts = pinned(
        &root.join("facts.json"),
        "b041ed917589f4814b91d3ab146cf40ee9efc13e901cc216f7dcdf9b50971396",
    );
    assert_eq!(guides["schemaVersion"], 1);
    let releases = facts["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| {
            let guide = guides["guides"].get(r["malId"].to_string())?;
            Some((r["tvmazeId"].to_string(), r, marks(guide)))
        })
        .collect::<Vec<_>>();
    // Hash the original 14 embedded responses in lexical show-ID order.
    let mut digest = Sha256::new();
    let mut shows = BTreeMap::new();
    for id in releases.iter().map(|r| &r.0).collect::<BTreeSet<_>>() {
        let bytes = std::fs::read(root.join(format!("series-{id}"))).unwrap();
        digest.update(&bytes);
        let show: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(show["id"].to_string(), *id);
        shows.insert(id.clone(), show);
    }
    assert_eq!(
        format!("{:x}", digest.finalize()),
        "d5d9e6d9b409b021a025173c55242d9012184f11d9e861b4f6a36c6619e51325"
    );
    let local = unique(
        input
            .shows
            .iter()
            .filter_map(|s| Some((series_ids(&s.show)?, s))),
    );
    let remote = unique(shows.iter().filter_map(|(id, s)| {
        let ext = &s["externals"];
        Some((
            (ext["thetvdb"].as_u64()?, ext["imdb"].as_str()?.to_owned()),
            id,
        ))
    }));
    let series = remote
        .iter()
        .filter_map(|(pair, id)| Some((*id.as_ref()?, *local.get(pair)?.as_ref()?)))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(series.len(), 11);
    let mut out = Matches::default();
    let mut seen = BTreeSet::new();
    for (id, release, labels) in releases {
        let Some(sample) = series.get(&id) else {
            continue;
        };
        let items = unique(
            sample
                .items
                .iter()
                .filter(|item| item.parent_index > Some(0))
                .filter_map(|item| {
                    Some((signature(&item.title, item.originally_available_at)?, item))
                }),
        );
        let aired = unique(
            shows[&id]["_embedded"]["episodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["type"] == "regular")
                .filter_map(|e| Some((key(e, "name")?, e))),
        );
        let mapped = unique(
            release["episodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|e| {
                    assert_eq!(e["malId"], release["malId"]);
                    Some((
                        signature(e["title"].as_str()?, e["airDate"].as_str()?.parse().ok())?,
                        e,
                    ))
                }),
        );
        for (sig, record) in mapped {
            let (Some(fact), Some(Some(item)), Some(Some(tv))) =
                (record, items.get(&sig), aired.get(&sig))
            else {
                continue;
            };
            let Some(&mark) = labels.get(&positive(&fact["number"]).unwrap()) else {
                continue;
            };
            let k = &item.rating_key;
            if confirmed[k].is_none()
                || positive(&tv["id"]).unwrap() != positive(&fact["tvmazeEpisodeId"]).unwrap()
            {
                continue;
            }
            assert!(seen.insert(k), "ambiguous release");
            if tv["season"] == item.parent_index.unwrap() && tv["number"] == item.index.unwrap() {
                out.strict.insert(
                    k.clone(),
                    Story {
                        edition: positive(&release["malId"]).unwrap(),
                        id: positive(&tv["id"]).unwrap(),
                        number: positive(&fact["number"]).unwrap().try_into().unwrap(),
                        confirmed: true,
                        regular: true,
                        mark,
                        explicit: None,
                        personal: None,
                        conflict: false,
                    },
                );
            } else {
                out.other_order.insert(k.clone());
            }
        }
    }
    out
}

#[tokio::test]
#[ignore = "requires both the private benchmark and the frozen source audit"]
async fn bounded_inference_replay() {
    let root = PathBuf::from(std::env::var_os("SEITEN_BENCHMARK_DIR").unwrap());
    let archive = PathBuf::from(std::env::var_os("SEITEN_SOURCE_AUDIT_DIR").unwrap());
    let input: Fixture = read(&root, "fixture.json");
    let state = fresh(&input).await;
    let ids = identities(&state).await;
    let matches = reconstruct(&archive, &input, &ids);
    assert_eq!(matches.strict.len(), 403);
    assert_eq!(matches.other_order.len(), 1525);

    // Open comparison sets only after edition/episode selection.
    let sets = &pinned(
        &root.join("experiments.json"),
        "f90d928b18cf42a685dcd5ceaf3f65844cc27075877206d7a544c3de519ce3ff",
    )["sets"];
    let expected: BTreeMap<String, Mark> =
        serde_json::from_value(sets["tracker_strict"].clone()).unwrap();
    assert!(
        matches
            .strict
            .iter()
            .map(|(k, s)| (k, &s.mark))
            .eq(expected.iter()),
        "strict positions or marks changed"
    );
    let labels: BTreeMap<String, EpisodeType> =
        serde_json::from_value(sets["fl_strict"].clone()).unwrap();
    assert!(matches
        .other_order
        .iter()
        .all(|k| sets["fl_held"].get(k).is_some() || labels.contains_key(k)));
    let mut inferred = Vec::new();
    let mut overlaps = 0;
    let mut new_eligible = 0;
    let mut relabels = 0;
    for (key, mut story) in matches.strict {
        story.explicit = labels.get(&key).copied();
        let label = story.explicit.unwrap_or(Unknown);
        // No schema-1 release supplies a finalized review interval.
        // Even if all omissions qualified, none would fill an eligible gap.
        for opt_in in [false, true] {
            assert_eq!(effective(None, story, opt_in), label);
        }
        if label != Unknown {
            overlaps += 1;
        } else {
            assert_eq!(story.mark, Mark::Adapted);
        }
        if story.mark == Mark::Omission {
            inferred.push(key);
            new_eligible += usize::from(!label.collection_eligible(Some(1)));
            relabels += usize::from(label == Mixed);
        }
    }
    let omissions = inferred.len();
    let history: BTreeMap<String, Reference> = read(&root, "reference.json");
    let historical_filler = inferred
        .iter()
        .filter(|k| history[*k].kind == Filler)
        .count();
    assert_eq!(
        (
            overlaps,
            omissions,
            new_eligible,
            historical_filler,
            relabels
        ),
        (379, 303, 0, 3, 2)
    );
    println!("Strict overlaps {overlaps}, omissions {omissions}, additional eligible {new_eligible}, historical Filler {historical_filler}, Mixed at risk {relabels}");
}
