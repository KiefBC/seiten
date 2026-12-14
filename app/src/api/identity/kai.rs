//! Dragon Ball Z Kai (2009). S02 restarts numbering at The Final Chapters.
//! Identify the metadata order, never a file's video cut or language.
use super::{counts, episode, matching, normalize_title, plex_show, series, store::Anchor, Item};
use crate::{Episode, EpisodeType};
use chrono::NaiveDate;
use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter};
use std::collections::HashMap;

pub(super) const SLUG: &str = "dragon-ball-z-kai";
const AID: i32 = 6399;

pub(super) fn edition(show: &plex_show::Model) -> bool {
    show.slug.as_deref() == Some(SLUG)
        && show.year == Some(2009)
        && matches!(
            normalize_title(&show.title).as_str(),
            "dragon ball z kai" | "dragon ball kai" | "dragon ball z kai 2009"
        )
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Order {
    Japanese,
    International,
    Unconfirmed,
}

impl Order {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Japanese => "Season 2 · Japanese broadcast order",
            Self::International => "Season 2 · International order",
            Self::Unconfirmed => "Season 2 · Episode order unconfirmed",
        }
    }

    // The guide follows the international order. These are bounded
    // correspondences, not a single offset across the different edits.
    fn position(self, n: i32) -> Option<i32> {
        match (self, n) {
            (_, 1..=2) | (Self::International, 3..=69) => Some(n + 98),
            (Self::Japanese, 3..=4) => Some(n + 101),
            (Self::Japanese, 5) => Some(107),
            (Self::Japanese, 6..=7) => Some(n + 103),
            (Self::Japanese, 8) => Some(112),
            (Self::Japanese, 9..=59) => Some(n + 105),
            (Self::Japanese, 60..=61) => Some(n + 106),
            _ => None,
        }
    }

    pub(super) fn allows(self, season: i32, n: i32, target: i32) -> bool {
        season != 2 || self.position(n) == Some(target)
    }

    pub(super) fn infer(items: &[Item], guide: &[Episode]) -> Self {
        let positions = counts(items.iter().map(|i| (i.parent_index, i.index)));
        let keys = counts(items.iter().map(|i| &i.rating_key));
        let mut votes = [0, 0];
        for item in items {
            let (Some(2), Some(n), Some(date)) =
                (item.parent_index, item.index, item.originally_available_at)
            else {
                continue;
            };
            if n <= 2 || positions[&(Some(2), Some(n))] != 1 || keys[&item.rating_key] != 1 {
                continue;
            }
            let name = normalize_title(&item.title);
            if name.is_empty() {
                continue;
            }
            let mut matches = guide
                .iter()
                .filter(|e| e.airdate == Some(date) && normalize_title(&e.title) == name);
            let Some(target) = matches.next().and_then(|e| e.absolute) else {
                continue;
            };
            if matches.next().is_some() {
                continue;
            }
            if Self::Japanese.position(n) == Some(target) {
                votes[0] += 1;
            } else if Self::International.position(n) == Some(target) {
                votes[1] += 1;
            } else {
                return Self::Unconfirmed;
            }
        }
        match votes {
            [n, 0] if n >= 2 => Self::Japanese,
            [0, n] if n >= 2 => Self::International,
            _ => Self::Unconfirmed,
        }
    }

    pub(super) fn guard(self, items: &[Item], guide: &[Episode], rows: &mut [Episode]) {
        // Matching may have used an inferred offset. Require independent
        // evidence for each item even after the season order is established.
        let mut index = matching::Index::default();
        for ep in guide {
            if let Some(n) = ep.absolute {
                index.add_episode(n, ep);
            }
        }
        for (item, row) in items.iter().zip(rows) {
            let (Some(2), Some(n), Some(target)) = (row.season, row.number, row.absolute) else {
                continue;
            };
            if !self.allows(2, n, target) || index.anchor(item) != Ok(Some(target)) {
                row.absolute = None;
                row.kind = EpisodeType::Unknown;
            }
        }
    }
}

// Verified alternate English titles. Never use these pairs to infer the
// order itself or apply these substitutions to another episode.
pub(super) fn title_alias<'a>(
    order: Option<Order>,
    season: i32,
    number: i32,
    title: &str,
    date: NaiveDate,
    anchors: &'a HashMap<(String, NaiveDate), Option<Anchor>>,
) -> Option<&'a Anchor> {
    let (target, airdate, plex, guide) = match (season, number) {
        (1, 17) => (
            17,
            (2009, 8, 2),
            "dawn of a fierce battle the star of hope is piccolos homeland",
            "dawn of the fierce battle the star of hope is piccolos homeland",
        ),
        (1, 66) => (
            66,
            (2010, 8, 1),
            "the time for reunification has come piccolos unshakeable resolve",
            "the time for reunification has come piccolos unshakable resolve",
        ),
        (1, 87) => (
            87,
            (2010, 12, 26),
            "hercule takes the stage the curtain rises on the cell games",
            "mr satan takes the stage the curtain rises on the cell games",
        ),
        (2, 9) => (
            114,
            (2014, 6, 1),
            "the terrifying secret of the majin the mastermind revealed",
            "terrifying secret of the majin the mastermind revealed",
        ),
        (2, 48) => (
            153,
            (2015, 3, 29),
            "invincible the ultimate warrior vegetto",
            "invincible the ultimate warrior vegito",
        ),
        _ => return None,
    };
    let (year, month, day) = airdate;
    if title != plex
        || date != NaiveDate::from_ymd_opt(year, month, day)?
        || (season == 2 && order?.position(number) != Some(target))
    {
        return None;
    }
    let mut matches = anchors.iter().filter(|((_, d), _)| *d == date);
    let ((name, _), anchor) = matches.next()?;
    let anchor = anchor.as_ref()?;
    (matches.next().is_none()
        && name == guide
        && anchor.aid == Some(AID)
        && anchor.number == target)
        .then_some(anchor)
}

pub(super) async fn detect(
    db: &impl ConnectionTrait,
    show: &plex_show::Model,
    items: &[Item],
) -> Result<Option<Order>, DbErr> {
    if !edition(show) || !items.iter().any(|i| i.parent_index == Some(2)) {
        return Ok(None);
    }
    let Some(guide) = series::Entity::find()
        .filter(series::Column::Slug.eq(SLUG))
        .one(db)
        .await?
    else {
        return Ok(None);
    };
    if guide.anidb_id != Some(AID) {
        return Ok(Some(Order::Unconfirmed));
    }
    let rows = episode::Entity::find()
        .filter(episode::Column::ShowId.eq(guide.id))
        .all(db)
        .await?;
    let guide = rows.iter().map(matching::guide_episode).collect::<Vec<_>>();
    Ok(Some(Order::infer(items, &guide)))
}
