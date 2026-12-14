//! Offline counterfactual only. No runtime flag or provider transport.
use super::*;
use EpisodeType::*;

#[derive(Clone, Copy)]
struct Scope<'a> {
    edition: u64,
    reviewed: &'a [(u32, u32)],
    // Positive (release number, stable episode ID) records, not owned files.
    records: &'a [(u32, u64)],
    revision: Option<&'a str>,
    // The guide revision against which the member list was validated.
    validated_for: &'a str,
    finalized: bool,
    closed_world: bool,
    current: bool,
}

#[derive(Clone, Copy)]
struct Story {
    edition: u64,
    number: u32,
    id: u64,
    confirmed: bool,
    regular: bool,
    mark: Mark,
    conflict: bool,
    explicit: Option<EpisodeType>,
    personal: Option<EpisodeType>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
enum Mark {
    #[serde(rename = "InferredCanon")]
    Omission,
    Filler,
    Mixed,
    Recap,
    Novel,
    Adapted,
    Partial,
}

fn infer(scope: Option<Scope<'_>>, story: Story) -> bool {
    let Some(scope) = scope else { return false };
    if !scope.current
        || !scope.finalized
        || !scope.closed_world
        || scope.revision.is_none_or(|v| v.trim().is_empty())
        || scope.revision != Some(scope.validated_for)
        || scope.edition == 0
        || scope.edition != story.edition
        || !story.confirmed
        || !story.regular
        || story.conflict
        || story.mark != Mark::Omission
        || story.personal.is_some()
        || story.explicit.is_some()
    {
        return false;
    }
    let mut ids = BTreeSet::new();
    let mut records = BTreeMap::new();
    for &(n, id) in scope.records {
        if n == 0 || id == 0 || !ids.insert(id) || records.insert(n, id).is_some() {
            return false;
        }
    }
    // Inclusive, ordered review intervals. A hole in the provider's records
    // invalidates coverage. Gaps in the user's library are irrelevant.
    let mut last = 0;
    let mut member = false;
    for &(start, end) in scope.reviewed {
        if start <= last
            || start > end
            || records.range(start..=end).count() != (end - start + 1) as usize
        {
            return false;
        }
        last = end;
        member |= (start..=end).contains(&story.number);
    }
    member && records.get(&story.number) == Some(&story.id)
}

fn effective(scope: Option<Scope<'_>>, story: Story, opt_in: bool) -> EpisodeType {
    story.personal.unwrap_or(if opt_in && infer(scope, story) {
        Canon
    } else {
        story.explicit.unwrap_or(Unknown)
    })
}

const COMPLETE: Scope = Scope {
    edition: 7,
    reviewed: &[(2, 4)],
    records: &[(2, 80), (3, 83), (4, 92)],
    revision: Some("v1"),
    validated_for: "v1",
    finalized: true,
    closed_world: true,
    current: true,
};
const GAP: Story = Story {
    edition: 7,
    number: 3,
    id: 83,
    confirmed: true,
    regular: true,
    mark: Mark::Omission,
    conflict: false,
    explicit: None,
    personal: None,
};

#[test]
fn only_mapped_members_of_disjoint_complete_ranges_qualify() {
    for (number, id) in COMPLETE.records.iter().copied() {
        assert!(infer(Some(COMPLETE), Story { number, id, ..GAP }));
    }
    for ranges in [
        &[][..],
        &[(2, 2), (4, 4)],
        &[(2, 3), (3, 4)],
        &[(0, 4)],
        &[(4, 2)],
        &[(2, 5)],
    ] {
        assert!(!infer(
            Some(Scope {
                reviewed: ranges,
                ..COMPLETE
            }),
            GAP
        ));
    }
    for records in [
        &[][..],
        &[(2, 80), (4, 92)],
        &[(3, 83), (4, 92)],
        &[(2, 80), (3, 83), (3, 99), (4, 92)],
        &[(2, 80), (3, 83), (4, 83)],
    ] {
        assert!(!infer(
            Some(Scope {
                records,
                ..COMPLETE
            }),
            GAP
        ));
    }
}

#[test]
fn count_or_silence_never_substitutes_for_review() {
    assert!(infer(Some(COMPLETE), GAP));
    assert!(!infer(None, GAP));
    for mark in [
        Mark::Filler,
        Mark::Mixed,
        Mark::Recap,
        Mark::Novel,
        Mark::Adapted,
        Mark::Partial,
    ] {
        assert!(!infer(Some(COMPLETE), Story { mark, ..GAP }));
    }
    for scope in [
        Scope {
            current: false,
            ..COMPLETE
        },
        Scope {
            revision: None,
            ..COMPLETE
        },
        Scope {
            finalized: false,
            ..COMPLETE
        },
        Scope {
            closed_world: false,
            ..COMPLETE
        },
        Scope {
            edition: 8,
            ..COMPLETE
        },
    ] {
        assert!(!infer(Some(scope), GAP));
    }
    for story in [
        Story {
            confirmed: false,
            ..GAP
        },
        Story {
            regular: false,
            ..GAP
        },
        Story {
            conflict: true,
            ..GAP
        },
        Story { id: 80, ..GAP },
        Story { number: 1, ..GAP },
        Story { number: 5, ..GAP },
    ] {
        assert!(!infer(Some(COMPLETE), story));
    }
}

#[test]
fn revised_and_withdrawn_evidence_recompute_only_unedited_gaps() {
    let v1 = Some(COMPLETE);
    let v2 = Some(Scope {
        revision: Some("v2"),
        validated_for: "v2",
        reviewed: &[(2, 2)],
        ..COMPLETE
    });
    assert_eq!(effective(v1, GAP, false), Unknown);
    assert_eq!(effective(v1, GAP, true), Canon);
    assert_eq!(effective(v2, GAP, true), Unknown);
    assert_eq!(effective(None, GAP, true), Unknown);
    for explicit in [Mixed, AnimeCanon, Canon, Filler, Unknown] {
        let known = Story {
            explicit: Some(explicit),
            ..GAP
        };
        assert!(!infer(v1, known));
        assert_eq!(effective(v1, known, true), explicit);
    }
    for label in [Unknown, Filler, AnimeCanon, Mixed, Canon] {
        let edit = Story {
            personal: Some(label),
            ..GAP
        };
        assert!(!infer(v1, edit));
        for scope in [v1, v2, None] {
            assert_eq!(effective(scope, edit, true), label);
        }
        // Undo the edit against today's evidence, never resurrect v1.
        let undo = Story {
            personal: None,
            ..edit
        };
        assert_eq!(effective(v2, undo, true), Unknown);
        assert_eq!(effective(v1, undo, true), Canon);
    }
}

#[test]
fn a_new_guide_requires_revalidation_even_when_the_numbers_match() {
    let changed = Scope {
        revision: Some("v2"),
        ..COMPLETE
    };
    assert!(!infer(Some(changed), GAP));
    assert!(infer(
        Some(Scope {
            validated_for: "v2",
            ..changed
        }),
        GAP
    ));
}

mod replay;
