//! One Piece (1999), TVDB aired order 81797. The guide includes a
//! crossover in regular numbering where Plex uses a special.
use super::{normalize_title, Item};
use crate::{Episode, EpisodeType};
use chrono::NaiveDate;
use entity::plex_show;

pub(super) const SLUG: &str = "one-piece";
pub(super) const AID: i32 = 69;
pub(super) const TVDB: i32 = 81797;

pub(super) fn edition(show: &plex_show::Model) -> bool {
    show.slug.as_deref() == Some(SLUG)
        && show.year == Some(1999)
        && matches!(
            normalize_title(&show.title).as_str(),
            "one piece" | "one piece 1999"
        )
}

// These are guide positions, not AniDB, AniList or MAL episode numbers.
// The earlier crossover at S15E26 stays in the regular sequence.
pub(super) fn position(season: i32, n: i32) -> Option<i32> {
    match (season, n) {
        (15, 1..=62) => Some(516 + n),
        (16, 1..=11) => Some(578 + n),
        (0, 39) => Some(590),
        (16, 12..=49) => Some(579 + n),
        _ => None,
    }
}

pub(super) fn allows(season: i32, n: i32, target: i32) -> bool {
    if matches!(season, 15 | 16) || (517..=628).contains(&target) {
        position(season, n) == Some(target)
    } else {
        true
    }
}

// An offset inferred from one side of the break cannot be used as
// evidence on the other side. Never fill a gap with the preceding item.
pub(super) fn guard(items: &[Item], guide: &[Episode], rows: &mut [Episode]) {
    for (item, row) in items.iter().zip(rows) {
        let (Some(s), Some(n), Some(target)) = (row.season, row.number, row.absolute) else {
            continue;
        };
        let supported = if s == 16 {
            guide
                .iter()
                .find(|e| e.absolute == Some(target))
                .is_some_and(|ep| match item.originally_available_at.zip(ep.airdate) {
                    Some((a, b)) => a == b,
                    None => {
                        !item.title.is_empty()
                            && normalize_title(&item.title) == normalize_title(&ep.title)
                    }
                })
        } else {
            true
        };
        if !allows(s, n, target) || !supported {
            row.absolute = None;
            row.kind = EpisodeType::Unknown;
        }
    }
}

pub(super) fn review_position(season: i32, n: i32) -> Option<i32> {
    match (season, n) {
        (10, 8) => Some(203),
        (13, 91) => Some(472),
        (15, 20) | (16, 7) | (0, 39) => position(season, n),
        (17, 27) => Some(655),
        (17, 62) => Some(690),
        _ => None,
    }
}

// Only offer these observed pairs for individual review. In particular,
// neither a week of date tolerance nor a title alias applies show-wide.
pub(super) fn evidence(
    target: i32,
    title: &str,
    name: &str,
    date: NaiveDate,
    guide_date: NaiveDate,
    kind: EpisodeType,
) -> bool {
    use EpisodeType::{Canon, Filler, Mixed};
    let (plex, guide, label, source_title, guide_title) = match target {
        203 => (
            "2004-09-19",
            "2004-09-26",
            Filler,
            "the pirate ship disappears fortress battle round 2",
            None,
        ),
        472 => (
            "2010-10-17",
            "2010-10-24",
            Canon,
            "akainus plot whitebeard entrapped",
            None,
        ),
        536 => (
            "2012-02-13",
            "2012-02-19",
            Canon,
            "the ryugu palace fight zoro vs hordy",
            Some("the battle in the ryugu palace zoro vs hordy"),
        ),
        585 => (
            "2013-02-24",
            "2013-02-17",
            Canon,
            "the warlord trafalgar law",
            None,
        ),
        590 => (
            "2013-04-07",
            "2013-04-07",
            Filler,
            "historys strongest collaboration vs glutton of the sea ii",
            Some("historys strongest collaboration vs glutton of the sea"),
        ),
        655 => (
            "2014-08-03",
            "2014-08-02",
            Canon,
            "the great clash sanji vs doflamingo",
            Some("a big clash sanji vs doflamingo"),
        ),
        690 => (
            "2015-04-26",
            "2015-04-11",
            Mixed,
            "a united front luffys breakthrough towards victory",
            Some("a united front luffys breakthrough to the victory"),
        ),
        _ => return false,
    };
    date.to_string() == plex
        && guide_date.to_string() == guide
        && kind == label
        && title == source_title
        && name == guide_title.unwrap_or(source_title)
}
