//! Only propose individually corroborated title pairs. The offset checks for
//! consistency within a part. It never supplies a number for an unmatched row.
use super::{audit::Reviewed, Catalog};
use crate::api::{anidb::normalize_title, plex::Item, resolver::counts};
use crate::{Episode, EpisodeType};
use entity::plex_show;
use sea_orm::{ConnectionTrait, DbErr};
use std::collections::{HashMap, HashSet};

pub(in crate::api::identity) fn jojo(show: &plex_show::Model) -> bool {
    show.slug.as_deref() == Some("jojos-bizarre-adventure-tv")
        && show.year == Some(2012)
        && matches!(
            normalize_title(&show.title).as_str(),
            "jojos bizarre adventure" | "jojos bizarre adventure 2012"
        )
}

// The guide combines parts. A change of AniDB entry restarts the episode
// count, even within S02. Stone Ocean's batch dates need separate evidence.
fn jojo_part(s: i32, n: i32) -> Option<(i32, i32, i32)> {
    match (s, n) {
        (2, 1..=24) => Some((10206, n, n + 26)),
        (2, 25..=48) => Some((10835, n - 24, n + 26)),
        (3, 1..=39) => Some((11734, n, n + 74)),
        (4, 1..=39) => Some((14173, n, n + 113)),
        _ => None,
    }
}

pub(in crate::api::identity) struct ShiftEvidence<'a> {
    pub show: &'a plex_show::Model,
    pub items: &'a [Item],
    pub guide: &'a [Episode],
    pub aid: Option<i32>,
    pub skipped: &'a HashSet<i32>,
}

// Only interpret an explicit trailing "(N)" in a Plex title. A bare number
// can be part of a name, and no suffix can establish an episode position.
fn numbered_part(title: &str, guide: &str, verse: bool) -> bool {
    let Some((base, number)) = title
        .trim_end()
        .strip_suffix(')')
        .and_then(|t| t.rsplit_once(" ("))
    else {
        return false;
    };
    if number.is_empty()
        || number.len() > 2
        || number.starts_with('0')
        || !number.bytes().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    let base = normalize_title(base);
    !base.is_empty()
        && (guide == format!("{base} part {number}")
            || (verse && guide == format!("{base} verse {number}")))
}

#[derive(Clone, Copy)]
pub(in crate::api::identity) struct PrimaryTarget {
    pub number: i32,
    pub individual: bool,
}

impl ShiftEvidence<'_> {
    // A classified row can still lack a persistent identity. Verify its
    // existing guide position independently, never extrapolate from an offset.
    // Offline callers may only revalidate a previously saved review.
    pub async fn primary_targets(
        &self,
        db: &impl ConnectionTrait,
        catalog: Option<&Catalog>,
        baseline: &[Episode],
        eligible: impl Fn(&Item, i32) -> bool,
    ) -> Result<HashMap<(i32, i32), PrimaryTarget>, DbErr> {
        let mut result = HashMap::new();
        let Some(aid) = self.aid else {
            return Ok(result);
        };
        let provider = match catalog {
            Some(c) => {
                let Some(&tv) = c.series.get(&aid) else {
                    return Ok(result);
                };
                Some((c, tv))
            }
            None => None,
        };
        let edition = super::variants::Edition::identify(self.show, aid);
        let verse = aid == 1543
            && self.show.slug.as_deref() == Some("samurai-champloo")
            && self.show.year == Some(2004);
        let by_number: HashMap<_, _> = self
            .guide
            .iter()
            .filter_map(|e| Some((e.absolute?, e)))
            .collect();
        let targets = counts(baseline.iter().filter_map(|e| e.absolute));
        let guide_dates = counts(self.guide.iter().filter_map(|e| e.airdate));
        let guide_names = counts(self.guide.iter().map(|e| normalize_title(&e.title)));
        let dates = counts(self.items.iter().filter_map(|i| i.originally_available_at));
        let names = counts(self.items.iter().map(|i| normalize_title(&i.title)));
        let public: Vec<_> = self
            .items
            .iter()
            .map(|i| {
                let (c, tv) = provider?;
                c.lookup(tv, i.parent_index?, i.index?, "anidb")
                    .ok()
                    .flatten()
            })
            .collect();
        let claims = counts(public.iter().flatten().copied());
        let list_positions: Vec<_> = self
            .items
            .iter()
            .map(|i| {
                let (c, tv) = provider?;
                if edition?.tv != tv {
                    return None;
                }
                c.lookup(tv, i.parent_index?, i.index?, "anilist")
                    .ok()
                    .flatten()
            })
            .collect();
        let list_claims = counts(list_positions.iter().flatten().copied());
        let mut groups = HashMap::<_, Vec<_>>::new();
        let mut reviewed = None;
        for (index, (item, old)) in self.items.iter().zip(baseline).enumerate() {
            let (Some(s), Some(n), Some(day)) =
                (item.parent_index, item.index, item.originally_available_at)
            else {
                continue;
            };
            let variant = edition.and_then(|e| e.target(s, n, old.absolute));
            let Some(target) = old.absolute.or(variant) else {
                continue;
            };
            if s <= 0
                || n <= 0
                || self.skipped.contains(&s)
                || (old.absolute.is_some() && old.kind == EpisodeType::Unknown)
                || targets.get(&target).copied().unwrap_or(0) != usize::from(old.absolute.is_some())
                || !eligible(item, target)
            {
                continue;
            }
            let Some(ep) = by_number.get(&target) else {
                continue;
            };
            let Some(guide_day) = ep.airdate else {
                continue;
            };
            let delta = (day - guide_day).num_days();
            if dates[&day] != 1
                || guide_dates[&guide_day] != 1
                || (delta != 0 && guide_dates.contains_key(&day))
            {
                continue;
            }
            let title = normalize_title(&item.title);
            let name = normalize_title(&ep.title);
            if title.is_empty()
                || name.is_empty()
                || names[&title] != 1
                || guide_names[&name] != 1
                || (title != name
                    && (names.contains_key(&name) || guide_names.contains_key(&title)))
            {
                continue;
            }
            let individual = if old.absolute.is_some()
                && ((delta.abs() == 1 && title == name)
                    || (delta == 0 && numbered_part(&item.title, &name, verse)))
            {
                false
            } else {
                let Some(e) = edition.filter(|e| {
                    variant == Some(target) && e.matches(target, &title, &name, day, delta)
                }) else {
                    continue;
                };
                let expected = e.reference(target);
                if provider.is_some()
                    && (list_positions[index] != Some(expected)
                        || list_claims.get(&expected) != Some(&1))
                {
                    continue;
                }
                true
            };
            if let Some((_, tv)) = provider {
                if public[index] != Some((aid, target)) || claims[&(aid, target)] != 1 {
                    continue;
                }
                if reviewed.is_none() {
                    reviewed = Some(Reviewed::load(db).await?);
                }
                if reviewed.as_ref().is_some_and(|known| {
                    known.contains("tvdb", tv, format!("aired/{s}/{n}"))
                        || known.contains("anidb", aid, format!("absolute/none/{target}"))
                        || (individual
                            && edition.is_some_and(|e| {
                                known.contains("anilist", e.list, format!("absolute/none/{target}"))
                            }))
                }) {
                    continue;
                }
            }
            let proposal = PrimaryTarget {
                number: target,
                individual,
            };
            if individual {
                result.insert((s, n), proposal);
            } else {
                groups
                    .entry((s, target - n, delta))
                    .or_default()
                    .push(((s, n), proposal));
            }
        }
        for group in groups.into_values().filter(|g| g.len() >= 3) {
            result.extend(group);
        }
        Ok(result)
    }

    pub async fn targets(
        &self,
        db: &impl ConnectionTrait,
        catalog: Option<&Catalog>,
    ) -> Result<HashMap<(i32, i32), i32>, DbErr> {
        let is_jojo = jojo(self.show);
        let mut result = HashMap::new();
        let tv = if is_jojo {
            Some(262954)
        } else {
            self.aid.and_then(|id| catalog?.series.get(&id).copied())
        };
        if let Some(c) = catalog {
            if tv.is_none() || (is_jojo && c.discovery_tv(self.show) != tv) {
                return Ok(result);
            }
        }
        let titles = counts(self.guide.iter().map(|e| normalize_title(&e.title)));
        let by_name: HashMap<_, _> = self
            .guide
            .iter()
            .map(|e| (normalize_title(&e.title), e))
            .collect();
        let dates = counts(self.guide.iter().filter_map(|e| e.airdate));
        let names = counts(self.items.iter().map(|i| normalize_title(&i.title)));
        let keys = counts(self.items.iter().map(|i| &i.rating_key));
        let positions = counts(self.items.iter().map(|i| (i.parent_index, i.index)));
        let mut seasons = HashMap::<_, Vec<_>>::new();
        for item in self.items {
            if let Some(s) = item
                .parent_index
                .filter(|s| *s > 0 && !self.skipped.contains(s))
            {
                seasons.entry(s).or_default().push(item);
            }
        }
        let reviewed = Reviewed::load(db).await?;
        'season: for (s, items) in seasons {
            let mut offset = None;
            let mut provider_part = None;
            let mut shift = None;
            let mut pairs = vec![];
            for item in items {
                let Some(n) = item.index.filter(|n| *n > 0) else {
                    continue 'season;
                };
                if item.rating_key.is_empty()
                    || keys[&item.rating_key] != 1
                    || positions[&(Some(s), Some(n))] != 1
                {
                    continue 'season;
                }
                let part = jojo_part(s, n).filter(|_| is_jojo);
                if is_jojo && part.is_none() {
                    continue 'season;
                }
                if let (Some(c), Some(tv)) = (catalog, tv) {
                    let Ok(Some((entry, number))) = c.lookup(tv, s, n, "anidb") else {
                        continue 'season;
                    };
                    if c.series.get(&entry) != Some(&tv)
                        || number <= 0
                        || reviewed.contains("tvdb", tv, format!("aired/{s}/{n}"))
                        || reviewed.contains("anidb", entry, format!("absolute/none/{number}"))
                    {
                        continue 'season;
                    }
                    if let Some((id, episode, _)) = part {
                        if (entry, number) != (id, episode) {
                            continue 'season;
                        }
                    } else {
                        let rule = (entry, number - n);
                        if self.aid == Some(entry)
                            || provider_part.replace(rule).is_some_and(|prev| prev != rule)
                        {
                            continue 'season;
                        }
                    }
                }
                let title = normalize_title(&item.title);
                if title.is_empty() || titles.get(&title) != Some(&1) {
                    continue;
                }
                let ep = by_name[&title];
                let Some(target) = ep.absolute.filter(|t| *t > 0) else {
                    continue;
                };
                if offset.replace(target - n).is_some_and(|o| o != target - n)
                    || part.is_some_and(|(_, _, t)| t != target)
                {
                    continue 'season;
                }
                let Some((day, guide_day)) = item.originally_available_at.zip(ep.airdate) else {
                    continue;
                };
                let delta = (day - guide_day).num_days();
                if names[&title] != 1
                    || delta.abs() != 1
                    || dates.contains_key(&day)
                    || dates[&guide_day] != 1
                    || ep.kind == EpisodeType::Unknown
                {
                    continue;
                }
                if shift.replace(delta).is_some_and(|d| d != delta) {
                    continue 'season;
                }
                pairs.push(((s, n), target));
            }
            if pairs.len() >= 3 {
                result.extend(pairs);
            }
        }
        let claims = counts(result.values().copied());
        result.retain(|_, t| claims[t] == 1);
        Ok(result)
    }
}

#[test]
fn jojo_second_part_restarts_within_season_two_and_batch_dates_are_held() {
    assert_eq!(jojo_part(2, 24), Some((10206, 24, 50)));
    assert_eq!(jojo_part(2, 25), Some((10835, 1, 51)));
    assert_eq!(jojo_part(2, 48), Some((10835, 24, 74)));
    assert_eq!(jojo_part(2, 49), None);
    assert_eq!(jojo_part(3, 1), Some((11734, 1, 75)));
    assert_eq!(jojo_part(4, 39), Some((14173, 39, 152)));
    assert_eq!(jojo_part(5, 1), None);
}
