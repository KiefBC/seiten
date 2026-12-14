use super::preview::*;
use super::*;
use crate::{Episode, EpisodeType};
use chrono::NaiveDate;

const NARUTO: Entry = Entry {
    provider: Provider::Tvdb,
    key: "78857",
};
const GUIDE: Entry = Entry {
    provider: Provider::AnimeFillerList,
    key: "naruto",
};

fn aired(entry: Entry, season: i32, number: i32) -> Position {
    Position {
        entry,
        order: Order::Aired(season),
        number,
    }
}

fn absolute(entry: Entry, number: i32) -> Position {
    Position {
        entry,
        order: Order::Absolute,
        number,
    }
}

#[test]
fn naruto_missing_episodes_cannot_shift_the_next_season() {
    let first = aired(NARUTO, 2, 1);
    let target = absolute(GUIDE, 36);
    let rules = [Rule::range(first, 48, target).unwrap()];
    let resolver = Resolver::new(&rules, [target]);
    // The entire first season can be missing, including episodes 9 and 30.
    let results = resolver.resolve(&[first], Provider::AnimeFillerList.into());
    assert_eq!(
        results,
        [Ok(Mapping {
            target,
            evidence: Evidence::Range
        })]
    );
}

#[test]
fn ranges_are_bounded_by_edition_order_and_available_targets() {
    let first = aired(NARUTO, 2, 1);
    let last = aired(NARUTO, 2, 48);
    let target = absolute(GUIDE, 36);
    let rules = [Rule::range(first, 48, target).unwrap()];
    let end = absolute(GUIDE, 83);
    let resolver = Resolver::new(&rules, [target, end]);
    let other = Entry {
        key: "79824",
        ..NARUTO
    };
    let sources = [
        last,
        aired(NARUTO, 2, 49),
        aired(NARUTO, 2, 2),
        aired(other, 2, 1),
        Position {
            order: Order::Scene(2),
            ..first
        },
        absolute(NARUTO, 1),
        aired(NARUTO, 1, 1),
    ];
    let results = resolver.resolve(&sources, Provider::AnimeFillerList.into());
    assert_eq!(results[0].unwrap().target, end);
    assert_eq!(results[2], Err(Hold::MissingTarget));
    for i in [1, 3, 4, 5, 6] {
        assert_eq!(results[i], Err(Hold::NoRule));
    }
    assert!(Rule::range(first, 0, target).is_none());
    assert!(Rule::range(first, 2, absolute(GUIDE, i32::MAX)).is_none());
    assert!(Rule::range(aired(NARUTO, 0, 1), 5, target).is_none());
    assert!(Rule::range(aired(NARUTO, -1, 1), 1, target).is_none());
    assert!(Rule::range(first, 1, absolute(Entry { key: "", ..GUIDE }, 1)).is_none());
}

#[test]
fn conflicting_ranges_and_duplicate_rows_never_pick_a_winner() {
    let source = aired(NARUTO, 2, 1);
    let next = aired(NARUTO, 2, 2);
    let a = absolute(GUIDE, 36);
    let b = absolute(GUIDE, 37);
    let x = Rule::range(source, 2, a).unwrap();
    let y = Rule::range(source, 2, b).unwrap();
    let dest = Provider::AnimeFillerList.into();
    for rules in [[x, y], [y, x]] {
        assert_eq!(
            Resolver::new(&rules, [a, b]).resolve(&[source], dest),
            [Err(Hold::Conflict)]
        );
    }
    assert_eq!(
        Resolver::new(&[x, x], [a, b]).resolve(&[source, source, next], dest),
        [
            Err(Hold::DuplicateSource),
            Err(Hold::DuplicateSource),
            Ok(Mapping {
                target: b,
                evidence: Evidence::Range
            })
        ]
    );
    assert_eq!(
        Resolver::new(&[x], [a, a]).resolve(&[source], dest),
        [Err(Hold::DuplicateTarget)]
    );
    let collision = Rule::range(next, 2, a).unwrap();
    assert_eq!(
        Resolver::new(&[Rule::range(source, 1, a).unwrap(), collision], [a])
            .resolve(&[source, next], dest),
        [Err(Hold::DuplicateTarget); 2]
    );
}

#[test]
fn duplicate_source_reason_does_not_depend_on_input_order() {
    let a = aired(NARUTO, 2, 1);
    let b = aired(NARUTO, 2, 2);
    let target = absolute(GUIDE, 36);
    let rules = [
        Rule::range(a, 1, target).unwrap(),
        Rule::range(b, 2, target).unwrap(),
    ];
    let resolver = Resolver::new(&rules, [target]);
    for batch in [[a, a, b], [b, a, a], [a, b, a]] {
        let result = resolver.resolve(&batch, Provider::AnimeFillerList.into());
        assert_eq!(
            result,
            batch.map(|p| if p == a {
                Err(Hold::DuplicateSource)
            } else {
                Err(Hold::DuplicateTarget)
            })
        );
    }
}

#[test]
fn one_piece_special_is_an_exception_and_later_regular_numbers_stay_aligned() {
    let op = Entry {
        key: "81797",
        ..NARUTO
    };
    let guide = Entry {
        key: "one-piece",
        ..GUIDE
    };
    let regular = |n| aired(op, 16, n);
    let special = aired(op, 0, 39);
    let ep = |n| absolute(guide, n);
    let rules = [
        Rule::range(regular(1), 11, ep(579)).unwrap(),
        Rule::exact(special, ep(590), Evidence::Exception).unwrap(),
        Rule::range(regular(12), 49, ep(591)).unwrap(),
    ];
    let resolver = Resolver::new(&rules, (579..=628).map(ep));
    let dest = Provider::AnimeFillerList.into();
    let result = resolver.resolve(&[regular(11), special, regular(12), regular(49)], dest);
    assert_eq!(
        result
            .iter()
            .map(|r| r.unwrap().target.number)
            .collect::<Vec<_>>(),
        [589, 590, 591, 628]
    );
    assert!(special.special());
    assert_eq!(
        resolver.resolve(&[regular(12)], dest)[0].unwrap().target,
        ep(591)
    );
}

#[test]
fn exact_exceptions_override_ranges_but_disagreement_with_verified_id_is_held() {
    let source = aired(NARUTO, 2, 1);
    let a = absolute(GUIDE, 36);
    let b = absolute(GUIDE, 37);
    let range = Rule::range(source, 48, a).unwrap();
    let exception = Rule::exact(source, b, Evidence::Exception).unwrap();
    let verified = Rule::exact(source, a, Evidence::VerifiedId).unwrap();
    let decide = |rules: &[Rule<'_>]| {
        Resolver::new(rules, [a, b]).resolve(&[source], Provider::AnimeFillerList.into())[0]
            .map(|m| (m.target.number, m.evidence))
    };
    assert_eq!(decide(&[range, exception]), Ok((37, Evidence::Exception)));
    assert_eq!(decide(&[exception, verified, range]), Err(Hold::Conflict));
    assert_eq!(decide(&[range, verified, exception]), Err(Hold::Conflict));
    let confirm = Rule::exact(source, b, Evidence::VerifiedId).unwrap();
    assert_eq!(
        decide(&[exception, confirm]),
        Ok((37, Evidence::VerifiedId))
    );
    assert_eq!(
        decide(&[confirm, exception]),
        Ok((37, Evidence::VerifiedId))
    );
    assert_eq!(
        Resolver::new(&[range, exception], [a])
            .resolve(&[source], Provider::AnimeFillerList.into()),
        [Err(Hold::MissingTarget)]
    );
}

#[test]
fn manual_decisions_narrow_a_pin_and_a_block_prevents_relinking() {
    let source = aired(NARUTO, 2, 1);
    let a = absolute(GUIDE, 36);
    let b = absolute(
        Entry {
            key: "different-guide",
            ..GUIDE
        },
        1,
    );
    let dest = Destination::Pinned(GUIDE);
    let other = Rule::exact(source, b, Evidence::VerifiedId).unwrap();
    let manual = Rule::manual_range(source, 48, a).unwrap();
    let change = Rule::exact(source, b, Evidence::ManualEpisode).unwrap();
    let block = Rule::block(source, Provider::AnimeFillerList).unwrap();
    let decide = |rules: &[Rule<'_>]| {
        Resolver::new(rules, [a, b]).resolve(&[source], dest)[0].map(|m| m.evidence)
    };
    assert_eq!(decide(&[other]), Err(Hold::NoRule));
    assert_eq!(decide(&[other, manual]), Ok(Evidence::ManualRange));
    assert_eq!(
        decide(&[manual, other, change]),
        Ok(Evidence::ManualEpisode)
    );
    assert_eq!(decide(&[block, manual, other]), Err(Hold::Blocked));
    assert_eq!(decide(&[block, change]), Err(Hold::Conflict));
}

#[test]
fn bleach_tracker_parts_reset_independently_of_the_guide() {
    let bleach = Entry {
        key: "74796",
        ..NARUTO
    };
    let guide = Entry {
        key: "bleach-thousand-year-blood-war",
        ..GUIDE
    };
    let s17 = |n| aired(bleach, 17, n);
    let part = |key| Entry {
        provider: Provider::AniList,
        key,
    };
    let mut rules = vec![Rule::range(s17(1), 50, absolute(guide, 1)).unwrap()];
    let mut targets: Vec<_> = (1..=50).map(|n| absolute(guide, n)).collect();
    for (start, end, key) in [
        (1, 13, "116674"),
        (14, 26, "159322"),
        (27, 40, "169755"),
        (41, 50, "185874"),
    ] {
        let entry = part(key);
        rules.push(Rule::range(s17(start), end, absolute(entry, 1)).unwrap());
        targets.extend((1..=end - start + 1).map(|n| absolute(entry, n)));
    }
    let resolver = Resolver::new(&rules, targets);
    let sources = [13, 14, 26, 27, 40, 41].map(s17);
    let result = resolver.resolve(&sources, Provider::AniList.into());
    let expected = [
        ("116674", 13),
        ("159322", 1),
        ("159322", 13),
        ("169755", 1),
        ("169755", 14),
        ("185874", 1),
    ];
    for (decision, (key, n)) in result.iter().zip(expected) {
        assert_eq!(decision.unwrap().target, absolute(part(key), n));
    }
    for (decision, source) in resolver
        .resolve(&sources, Provider::AnimeFillerList.into())
        .iter()
        .zip(sources)
    {
        assert_eq!(decision.unwrap().target, absolute(guide, source.number));
    }
    assert_eq!(
        resolver.resolve(&[absolute(part("159322"), 1)], Provider::Tvdb.into()),
        [Err(Hold::NoRule)]
    );
}

#[test]
fn a_tracker_conflict_cannot_hide_a_known_guide() {
    let source = aired(NARUTO, 2, 1);
    let a = absolute(GUIDE, 36);
    let b = absolute(
        Entry {
            provider: Provider::AniList,
            key: "20",
        },
        36,
    );
    let c = Position { number: 37, ..b };
    let rules = [
        Rule::range(source, 48, a).unwrap(),
        Rule::exact(source, b, Evidence::VerifiedId).unwrap(),
        Rule::exact(source, c, Evidence::Exception).unwrap(),
    ];
    let resolver = Resolver::new(&rules, [a, b, c]);
    assert_eq!(
        resolver.resolve(&[source], Provider::AniList.into()),
        [Err(Hold::Conflict)]
    );
    assert_eq!(
        resolver.resolve(&[source], Provider::AnimeFillerList.into())[0]
            .unwrap()
            .target,
        a
    );
}

fn linked<'a, 'r>(entry: Entry<'a>, rows: &'r [Episode]) -> LinkedGuide<'a, 'r> {
    LinkedGuide {
        entry,
        rows,
        pinned: false,
    }
}

fn row(n: i32, title: &str, day: u32, kind: EpisodeType) -> Episode {
    Episode {
        season: None,
        number: Some(n),
        plex_identified: false,
        classification_source: None,
        label_review: None,
        anidb_hint: None,
        absolute: Some(n),
        title: title.into(),
        airdate: NaiveDate::from_ymd_opt(2014, 7, day),
        kind,
        minutes: None,
        files: vec![],
    }
}

#[test]
fn hunter_x_hunter_preview_requires_the_verified_edition() {
    let hxh = Entry {
        key: "252322",
        ..NARUTO
    };
    let guide = Entry {
        key: "hunter-x-hunter",
        ..GUIDE
    };
    let rows = [row(137, "Debate x Among x Zodiacs", 9, EpisodeType::Canon)];
    let item = Observation {
        key: "final-season",
        season: 3,
        number: 1,
        title: "Debate × Among × Zodiacs",
        airdate: NaiveDate::from_ymd_opt(2014, 7, 8),
    };
    let rules = [Rule::range(aired(hxh, 3, 1), 12, absolute(guide, 137)).unwrap()];
    let check = |entry| compare(entry, &[item], linked(guide, &rows), &[], &rules);
    let current = check(hxh);
    assert_eq!(current[0].key, "final-season");
    assert_eq!(current[0].legacy.number, None);
    assert_eq!(current[0].proposed.number, Some(137));
    assert!(current[0].proposed.eligible);
    assert_eq!(
        check(Entry {
            key: "79076",
            ..NARUTO
        })[0]
            .reason,
        Err(Hold::NoRule)
    );
}

#[test]
fn shippuden_title_and_date_disagreement_requires_stronger_evidence() {
    let show = Entry {
        key: "79824",
        ..NARUTO
    };
    let guide = Entry {
        key: "naruto-shippuden",
        ..GUIDE
    };
    for (s, n, number, other) in [(7, 6, 149, 260), (20, 19, 450, 258)] {
        let rows = [
            row(number, "Guide title", 1, EpisodeType::Filler),
            row(other, "Reused title", 2, EpisodeType::Canon),
        ];
        let item = Observation {
            key: "conflict",
            season: s,
            number: n,
            title: "Reused title",
            airdate: rows[0].airdate,
        };
        let source = aired(show, s, n);
        let target = absolute(guide, number);
        let range = Rule::range(source, n, target).unwrap();
        let verified = Rule::exact(source, target, Evidence::VerifiedId).unwrap();
        let weak = compare(show, &[item], linked(guide, &rows), &[], &[range]);
        assert_eq!(weak[0].legacy.number, None);
        assert_eq!(weak[0].reason, Err(Hold::Conflict));
        assert_eq!(weak[0].proposed.kind, EpisodeType::Unknown);
        let strong = compare(show, &[item], linked(guide, &rows), &[], &[range, verified]);
        assert_eq!(strong[0].reason, Ok(Evidence::VerifiedId));
        assert_eq!(strong[0].proposed.kind, EpisodeType::Filler);
        assert!(!strong[0].proposed.eligible);
    }
}

#[test]
fn preview_compares_both_guides_and_keeps_specials_out_of_exports() {
    let bleach = Entry {
        key: "74796",
        ..NARUTO
    };
    let old = Entry {
        key: "bleach",
        ..GUIDE
    };
    let new = Entry {
        key: "bleach-thousand-year-blood-war",
        ..GUIDE
    };
    let item = Observation {
        key: "part-two",
        season: 17,
        number: 14,
        title: "Part two",
        airdate: None,
    };
    let rules = [Rule::range(aired(bleach, 17, 1), 50, absolute(new, 1)).unwrap()];
    let rows = [row(14, "Part two", 1, EpisodeType::AnimeCanon)];
    let report = compare(
        bleach,
        &[item],
        linked(old, &[row(14, "Original", 2, EpisodeType::Mixed)]),
        &[(new, &rows)],
        &rules,
    );
    assert!(!report[0].legacy.eligible);
    assert_eq!(report[0].proposed.guide, Some(new));
    assert!(report[0].proposed.eligible);

    let op = Entry {
        key: "81797",
        ..NARUTO
    };
    let guide = Entry {
        key: "one-piece",
        ..GUIDE
    };
    let item = Observation {
        key: "special",
        season: 0,
        number: 39,
        ..item
    };
    let exception =
        Rule::exact(aired(op, 0, 39), absolute(guide, 590), Evidence::Exception).unwrap();
    // Even a provider marking this special canon must not export it.
    let result = compare(
        op,
        &[item],
        linked(guide, &[row(590, "Special", 1, EpisodeType::Canon)]),
        &[],
        &[exception],
    );
    assert_eq!(result[0].proposed.number, Some(590));
    assert!(!result[0].proposed.eligible);
}

#[test]
fn naruto_preview_keeps_original_eligibility_after_gaps() {
    let rows = [row(36, "Next season", 1, EpisodeType::Canon)];
    let item = Observation {
        key: "next",
        season: 2,
        number: 1,
        title: "Next season",
        airdate: None,
    };
    let rule = Rule::range(aired(NARUTO, 2, 1), 48, absolute(GUIDE, 36)).unwrap();
    let result = compare(NARUTO, &[item], linked(GUIDE, &rows), &[], &[rule]);
    assert_eq!(result[0].legacy, result[0].proposed);
    assert!(result[0].legacy.eligible);
}

#[test]
fn preview_respects_a_pinned_guide_until_manually_overridden() {
    let other = Entry {
        key: "continuation",
        ..GUIDE
    };
    let link = LinkedGuide {
        entry: GUIDE,
        rows: &[],
        pinned: true,
    };
    let item = Observation {
        key: "continuation",
        season: 2,
        number: 1,
        title: "",
        airdate: None,
    };
    let row = row(1, "New episode", 1, EpisodeType::Canon);
    let source = aired(NARUTO, 2, 1);
    let target = absolute(other, 1);
    let automatic = Rule::range(source, 48, target).unwrap();
    let report = compare(
        NARUTO,
        &[item],
        link,
        &[(other, std::slice::from_ref(&row))],
        &[automatic],
    );
    assert_eq!(report[0].reason, Err(Hold::NoRule));
    let manual = Rule::manual_range(source, 48, target).unwrap();
    let report = compare(
        NARUTO,
        &[item],
        LinkedGuide {
            entry: GUIDE,
            rows: &[],
            pinned: true,
        },
        &[(other, &[row])],
        &[automatic, manual],
    );
    assert_eq!(report[0].proposed.guide, Some(other));
}

#[test]
fn preview_rejects_reused_item_keys_even_at_distinct_positions() {
    let a = Observation {
        key: "same-key",
        season: 2,
        number: 1,
        title: "",
        airdate: None,
    };
    let b = Observation { number: 2, ..a };
    let rows = [
        row(36, "First", 1, EpisodeType::Canon),
        row(37, "Second", 2, EpisodeType::Canon),
    ];
    let rules = [Rule::range(aired(NARUTO, 2, 1), 48, absolute(GUIDE, 36)).unwrap()];
    for report in compare(NARUTO, &[a, b], linked(GUIDE, &rows), &[], &rules) {
        assert_eq!(report.reason, Err(Hold::DuplicateSource));
        assert!(!report.proposed.eligible);
    }
}
