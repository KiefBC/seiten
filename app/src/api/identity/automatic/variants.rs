//! Only offer individual reviews within verified edition boundaries. A title
//! difference by itself is never an alias or evidence of an episode number.
use super::EpisodeRef;
use crate::api::anidb::normalize_title;
use entity::plex_show;

#[derive(Clone, Copy)]
pub(super) struct Edition {
    pub tv: i32,
    pub list: i32,
}

impl Edition {
    pub fn identify(show: &plex_show::Model, aid: i32) -> Option<Self> {
        let (tv, list) = match (
            show.slug.as_deref()?,
            show.year?,
            aid,
            normalize_title(&show.title).as_str(),
        ) {
            ("toriko", 2011, 8142, "toriko") => (247231, 10033),
            ("black-clover", 2017, 12665, "black clover") => (331753, 97940),
            ("berserk", 1997, 98, "berserk") => (73752, 33),
            _ => return None,
        };
        Some(Self { tv, list })
    }

    // Both public orders must independently agree with these boundaries.
    // Only the six Berserk exceptions can supply a missing local position.
    pub fn target(self, s: i32, n: i32, existing: Option<i32>) -> Option<i32> {
        match (self.tv, s, n) {
            (73752, 1, 2 | 7 | 10 | 16 | 22 | 24) if existing.is_none_or(|t| t == n) => Some(n),
            (331753, 1, 1..=170) if existing == Some(n) => existing,
            // Check the feed's three explicit ranges against the existing
            // guide position, even when the library has gaps.
            (247231, 1, 1..=49) if existing == Some(n) => existing,
            (247231, 2, 1..=49) if existing == Some(49 + n) => existing,
            (247231, 3, 1..=49) if existing == Some(98 + n) => existing,
            _ => None,
        }
    }

    pub fn reference(self, target: i32) -> EpisodeRef {
        (self.list, target)
    }

    pub fn matches(
        self,
        target: i32,
        plex: &str,
        guide: &str,
        date: chrono::NaiveDate,
        delta: i64,
    ) -> bool {
        if self.tv != 73752 {
            return delta == 0 && plex != guide;
        }
        // The 1997 broadcast schedule identifies episode 2 on October 15.
        // The other five guide rows use the previous broadcast day.
        let (day, difference, a, b) = match target {
            2 => ("1997-10-15", -2, "band of the hawk", "band of the hawk"),
            7 => ("1997-11-19", 1, "the sword s owner", "the swords owner"),
            10 => ("1997-12-10", 1, "nobleman", "noble man"),
            16 => ("1998-01-28", 1, "the conqueror", "the conquerer"),
            22 => ("1998-03-11", 1, "infiltration", "inflitration"),
            24 => ("1998-03-25", 1, "the great eclipse", "the eclipse"),
            _ => return false,
        };
        date.to_string() == day && delta == difference && plex == a && guide == b
    }
}
