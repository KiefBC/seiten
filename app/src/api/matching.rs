use std::collections::{HashMap, HashSet};

use super::anidb::normalize_title;
use super::plex::Item;
use crate::{Episode, EpisodeType};
use chrono::NaiveDate;
use entity::episode;

#[derive(Default)]
pub(super) struct Catalog {
    // None marks a collision. Never resolve it by insertion order.
    titles: HashMap<String, Option<i32>>,
    short: HashSet<(i32, String)>,
    direct: HashMap<String, Option<String>>,
    aliases: HashMap<String, Option<String>>,
    by_id: HashMap<i32, Option<String>>,
}

fn add<K: Eq + std::hash::Hash, V: Eq>(map: &mut HashMap<K, Option<V>>, key: K, value: V) {
    map.entry(key)
        .and_modify(|prev| {
            if prev.as_ref() != Some(&value) {
                *prev = None;
            }
        })
        .or_insert(Some(value));
}

impl Catalog {
    pub fn add_title(&mut self, title: &str, id: i32) {
        let key = normalize_title(title);
        if !key.is_empty() {
            add(&mut self.titles, key, id);
        }
    }

    // A short title can corroborate an existing ID, never select one alone.
    pub fn add_short(&mut self, title: &str, id: i32) {
        self.short.insert((id, normalize_title(title)));
    }

    pub fn aid(&self, title: &str) -> Option<i32> {
        self.titles.get(&normalize_title(title)).copied().flatten()
    }

    pub fn add_guide(&mut self, title: &str, slug: String) {
        let key = normalize_title(title);
        if key.is_empty() {
            return;
        }
        if let Some(id) = self.aid(title) {
            add(&mut self.by_id, id, slug.clone());
        }
        add(&mut self.direct, key, slug.clone());
        // Directory entries can append a translated title after the edition
        // year, including nested parentheses. Never alias the bare title.
        if let Some((prefix, alternate)) = title.split_once(") (") {
            if let Some((base, year)) = prefix.rsplit_once(" (") {
                if year.len() == 4
                    && year.bytes().all(|b| b.is_ascii_digit())
                    && alternate.ends_with(')')
                    && !base.is_empty()
                {
                    add(
                        &mut self.direct,
                        format!("{} {year}", normalize_title(base)),
                        slug,
                    );
                    return;
                }
            }
        }
        // A suffix such as "(Shingeki no Kyojin)" may be an alternate title.
        // Years and format qualifiers distinguish remakes and editions.
        if let Some((base, alt)) = title.strip_suffix(')').and_then(|s| s.rsplit_once(" (")) {
            let alt_id = self.aid(alt);
            let base_id = self.aid(base);
            let same_show = base_id.is_some_and(|id| {
                alt_id == Some(id) || self.short.contains(&(id, normalize_title(alt)))
            });
            let alternate_name = (alt.contains(' ') || (base_id.is_none() && alt_id.is_some()))
                && !alt.chars().any(char::is_numeric);
            if (same_show || alternate_name)
                && !alt.chars().all(char::is_numeric)
                && !["season", "movie", "part", "edition", "version", "special"]
                    .iter()
                    .any(|s| alt.to_lowercase().contains(s))
            {
                for text in [base, alt] {
                    add(&mut self.aliases, normalize_title(text), slug.clone());
                }
            }
        }
    }

    pub fn resolve(&self, title: &str, year: Option<i32>) -> Option<String> {
        let key = normalize_title(title);
        if let Some(year) = year {
            if let Some(hit) = self.direct.get(&format!("{key} {year}")) {
                return hit.clone();
            }
        }
        if let Some(hit) = self.direct.get(&key).or_else(|| self.aliases.get(&key)) {
            return hit.clone();
        }
        self.by_id.get(&self.aid(title)?)?.clone()
    }
}

pub(super) fn guide_episode(row: &episode::Model) -> Episode {
    use episode::EpisodeType as Stored;
    Episode {
        season: None,
        number: Some(row.episode_num),
        plex_identified: false,
        classification_source: None,
        label_review: None,
        anidb_hint: None,
        absolute: Some(row.episode_num),
        title: row.title.clone().unwrap_or_default(),
        airdate: row.airdate,
        minutes: row.length,
        files: vec![],
        kind: match row.episode_type {
            Stored::Canon => EpisodeType::Canon,
            Stored::AnimeCanon => EpisodeType::AnimeCanon,
            Stored::MixedCanon => EpisodeType::Mixed,
            Stored::Filler => EpisodeType::Filler,
            Stored::Unknown => EpisodeType::Unknown,
        },
    }
}

#[derive(Default)]
pub(super) struct Index {
    dates: HashMap<NaiveDate, Option<i32>>,
    names: HashMap<String, Option<i32>>,
    offsets: HashMap<i32, Option<i32>>,
}

impl Index {
    pub(super) fn add_episode(&mut self, n: i32, ep: &Episode) {
        if let Some(date) = ep.airdate {
            add(&mut self.dates, date, n);
        }
        let name = normalize_title(&ep.title);
        if !name.is_empty() {
            add(&mut self.names, name, n);
        }
    }

    pub(super) fn anchor(&self, item: &Item) -> std::result::Result<Option<i32>, ()> {
        let date = item
            .originally_available_at
            .and_then(|d| self.dates.get(&d).copied().flatten());
        let name = self
            .names
            .get(&normalize_title(&item.title))
            .copied()
            .flatten();
        match (date, name) {
            (Some(a), Some(b)) if a != b => Err(()),
            _ => Ok(date.or(name)),
        }
    }
}

// Later seasons need an observed anchor. Counting files would shift every
// classification after a missing episode. Specials are never collection items.
pub(super) fn classify(items: &[Item], guide: &[Episode]) -> Vec<Episode> {
    classify_except(items, guide, |_| false)
}

pub(super) fn classify_except(
    items: &[Item],
    guide: &[Episode],
    skip: impl Fn(i32) -> bool,
) -> Vec<Episode> {
    let mut index = Index::default();
    let mut by_number = HashMap::new();
    for ep in guide {
        let Some(n) = ep.absolute else { continue };
        by_number.insert(n, ep);
        index.add_episode(n, ep);
    }
    let mut positions = HashSet::new();
    let mut duplicates = HashSet::new();
    for item in items {
        let position = (item.parent_index, item.index);
        if !positions.insert(position) {
            duplicates.insert(position);
        }
    }
    let anchors: Vec<_> = items
        .iter()
        .map(|item| {
            if item.parent_index.is_some_and(&skip)
                || duplicates.contains(&(item.parent_index, item.index))
            {
                return Err(());
            }
            let abs = index.anchor(item)?;
            if let (Some(date), Some(ep)) = (
                item.originally_available_at,
                abs.and_then(|n| by_number.get(&n)),
            ) {
                if ep.airdate.is_some_and(|day| day != date) {
                    // An unmatched broadcast date cannot establish an offset.
                    // A date belonging to another episode rules out the title.
                    return if index.dates.contains_key(&date) {
                        Err(())
                    } else {
                        Ok(None)
                    };
                }
            }
            Ok(abs)
        })
        .collect();
    for (item, anchor) in items.iter().zip(&anchors) {
        if let (Some(season), Some(n), Ok(Some(abs))) = (item.parent_index, item.index, anchor) {
            if season > 0 && n > 0 {
                add(&mut index.offsets, season, abs - n);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut ambiguous = HashSet::new();
    let matches: Vec<_> = items
        .iter()
        .zip(anchors)
        .map(|(item, anchor)| {
            let season = item.parent_index.filter(|s| *s > 0)?;
            let n = item.index.filter(|n| *n > 0)?;
            let abs = match anchor.ok()? {
                Some(abs) => abs,
                None => match index.offsets.get(&season) {
                    Some(Some(offset)) => n.checked_add(*offset)?,
                    None if season == 1 => n,
                    _ => return None,
                },
            };
            let ep = *by_number.get(&abs)?;
            if let (Some(a), Some(b)) = (item.originally_available_at, ep.airdate) {
                // Some release dates differ between providers (e.g. Shippuden 169).
                // Require an independent position match AND a unique matching title.
                if a != b
                    && (index.dates.contains_key(&a)
                        || index.names.get(&normalize_title(&item.title)) != Some(&Some(abs)))
                {
                    return None;
                }
            }
            if !seen.insert(abs) {
                ambiguous.insert(abs);
            }
            Some(ep)
        })
        .collect();
    items
        .iter()
        .zip(matches)
        .map(|(item, source)| {
            let source = source.filter(|ep| !ep.absolute.is_some_and(|n| ambiguous.contains(&n)));
            Episode {
                season: item.parent_index,
                files: item.files.clone(),
                number: item.index,
                plex_identified: false,
                classification_source: None,
                label_review: None,
                anidb_hint: None,
                absolute: source.and_then(|ep| ep.absolute),
                title: if item.title.is_empty() {
                    source.map(|ep| ep.title.clone()).unwrap_or_default()
                } else {
                    item.title.clone()
                },
                kind: source.map_or(EpisodeType::Unknown, |ep| ep.kind),
                airdate: item
                    .originally_available_at
                    .or_else(|| source.and_then(|ep| ep.airdate)),
                minutes: item
                    .duration
                    .map(|ms| (ms / 60000) as i32)
                    .or_else(|| source.and_then(|ep| ep.minutes)),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_year_precedes_a_nested_alternate_title() {
        let mut c = Catalog::default();
        c.add_guide("Rurouni Kenshin", "original".into());
        c.add_guide(
            "Rurouni Kenshin (2023) (Rurouni Kenshin: Meiji Kenkaku Romantan (2023))",
            "remake".into(),
        );
        assert_eq!(
            c.resolve("Rurouni Kenshin", Some(2023)).as_deref(),
            Some("remake")
        );
        assert_eq!(
            c.resolve("Rurouni Kenshin", Some(1996)).as_deref(),
            Some("original")
        );
        c.add_guide("Rurouni Kenshin (2023) (Other Title)", "alternative".into());
        assert!(c.resolve("Rurouni Kenshin", Some(2023)).is_none());
        c.add_guide("Example (2023) Part 2", "part".into());
        assert!(c.resolve("Example", Some(2023)).is_none());
    }

    #[test]
    fn preserves_qualifiers_and_rejects_collisions() {
        let mut c = Catalog::default();
        c.add_title("Naruto: Shippuden", 1);
        c.add_title("Naruto Shippuden The Movie", 2);
        c.add_title("Naruto (2023)", 3);
        c.add_title("Naruto", 4);
        c.add_title("NARUTO", 5);
        assert_eq!(c.aid("Naruto Shippuden"), Some(1));
        assert_eq!(c.aid("Naruto"), None);
        assert_eq!(c.aid("Naruto (2023)"), Some(3));
        c.add_title("Black Butler", 6048);
        c.add_title("Kuroshitsuji", 6048);
        c.add_guide("Black Butler (Kuroshitsuji)", "black-butler".into());
        assert_eq!(
            c.resolve("Black Butler", None).as_deref(),
            Some("black-butler")
        );
        c.add_title("Kaiju No. 8", 17550);
        c.add_title("Kaijuu 8 Gou", 17550);
        c.add_guide("Kaiju No. 8 (Kaijuu 8-gou)", "kaiju-no8".into());
        assert_eq!(c.resolve("Kaiju No. 8", None).as_deref(), Some("kaiju-no8"));
        c.add_title("Parasyte: The Maxim", 10272);
        c.add_short("Kiseijuu", 10272);
        assert!(c.aid("Kiseijuu").is_none());
        c.add_guide("Parasyte: The Maxim (Kiseijuu)", "parasyte-maxim".into());
        assert_eq!(
            c.resolve("Parasyte -the maxim-", None).as_deref(),
            Some("parasyte-maxim")
        );
        c.add_guide("Example (TV)", "other".into());
        assert!(c.resolve("Example", None).is_none());
        c.add_title("Shippuuden", 1);
        c.add_guide("Naruto Shippuden", "shippuden".into());
        assert_eq!(c.resolve("Shippuuden", None).as_deref(), Some("shippuden"));
        c.add_guide("Hunter × Hunter", "old".into());
        c.add_guide("Hunter × Hunter (2011)", "new".into());
        assert_eq!(
            c.resolve("Hunter x Hunter", Some(2011)).as_deref(),
            Some("new")
        );
        c.add_guide(
            "Attack on Titan (Shingeki no Kyojin)",
            "attack-titan".into(),
        );
        assert_eq!(
            c.resolve("Attack on Titan", None).as_deref(),
            Some("attack-titan")
        );
        c.add_guide("Attack on Titan (Final Season)", "final".into());
        assert_eq!(
            c.resolve("Attack on Titan", None).as_deref(),
            Some("attack-titan")
        );
    }

    #[test]
    fn later_season_numbering_depends_on_an_anchor_across_every_gap_pattern() {
        use EpisodeType::*;
        let guide: Vec<_> = (1..=8)
            .map(|n| Episode {
                number: Some(32 + n),
                plex_identified: false,
                classification_source: None,
                label_review: None,
                anidb_hint: None,
                absolute: Some(32 + n),
                title: format!("Story {n}"),
                kind: if n % 2 == 0 { Canon } else { Filler },
                season: None,
                airdate: None,
                minutes: None,
                files: vec![],
            })
            .collect();

        // Only E04 has a known title. Remove every possible subset of files,
        // including the anchor, and check both Plex listing orders.
        for mask in 1..256 {
            let mut items: Vec<_> = (1..=8)
                .filter(|n| mask & (1 << (n - 1)) != 0)
                .map(|n| Item {
                    parent_index: Some(2),
                    index: Some(n),
                    title: if n == 4 {
                        "Story 4".into()
                    } else {
                        String::new()
                    },
                    ..Default::default()
                })
                .collect();
            for _ in 0..2 {
                let result = classify(&items, &guide);
                assert_eq!(result.len(), items.len());
                for (item, ep) in items.iter().zip(result) {
                    let n = item.index.unwrap();
                    let expected = if mask & (1 << 3) == 0 {
                        (None, Unknown)
                    } else {
                        (Some(32 + n), if n % 2 == 0 { Canon } else { Filler })
                    };
                    assert_eq!((ep.absolute, ep.kind), expected, "mask={mask:08b}, E{n}");
                }
                items.reverse();
            }
        }
    }

    #[test]
    fn gaps_specials_duplicate_dates_and_missing_seasons() {
        let guide: Vec<_> = (1..=6)
            .map(|n| Episode {
                season: None,
                number: Some(n),
                plex_identified: false,
                classification_source: None,
                label_review: None,
                anidb_hint: None,
                absolute: Some(n),
                title: format!("Story {n}"),
                kind: if n == 3 || n == 5 {
                    EpisodeType::Filler
                } else {
                    EpisodeType::Canon
                },
                airdate: NaiveDate::from_ymd_opt(2020, 1, if n == 5 { 4 } else { n as u32 }),
                minutes: None,
                files: vec![],
            })
            .collect();
        let item = |s, n, d| Item {
            parent_index: Some(s),
            index: Some(n),
            originally_available_at: NaiveDate::from_ymd_opt(2020, 1, d),
            ..Default::default()
        };
        let items = [
            item(0, 1, 1),
            item(1, 1, 1),
            item(1, 3, 0),
            item(2, 1, 4),
            item(2, 2, 4),
            item(2, 3, 6),
            item(3, 1, 0),
        ];
        let result = classify(&items, &guide);
        use EpisodeType::*;
        assert_eq!(
            result.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [Unknown, Canon, Filler, Canon, Filler, Canon, Unknown]
        );
        assert_eq!(classify(&[item(2, 1, 4)], &guide)[0].kind, Unknown);
    }
    #[test]
    fn conflicting_evidence_and_duplicate_files_stay_unknown() {
        let guide: Vec<_> = (1..=2)
            .map(|n| Episode {
                title: format!("Chapter {n}"),
                season: None,
                number: Some(n),
                plex_identified: false,
                classification_source: None,
                label_review: None,
                anidb_hint: None,
                absolute: Some(n),
                airdate: NaiveDate::from_ymd_opt(2022, 1, n as u32),
                minutes: None,
                files: vec![],
                kind: EpisodeType::Canon,
            })
            .collect();
        let item = |n, name| Item {
            parent_index: Some(1),
            index: Some(n),
            title: format!("Chapter {name}"),
            originally_available_at: guide[0].airdate,
            ..Default::default()
        };
        assert_eq!(
            classify(&[item(1, 2)], &guide)[0].kind,
            EpisodeType::Unknown
        );
        for items in [[item(1, 1), item(1, 1)], [item(1, 1), item(2, 1)]] {
            assert!(classify(&items, &guide)
                .iter()
                .all(|ep| ep.kind == EpisodeType::Unknown));
        }
    }
    #[test]
    fn unmatched_release_date_needs_independent_title_and_position() {
        let guide: Vec<_> = (168..=169)
            .map(|n| Episode {
                title: format!("Story {n}"),
                season: None,
                number: Some(n),
                plex_identified: false,
                classification_source: None,
                label_review: None,
                anidb_hint: None,
                absolute: Some(n),
                airdate: NaiveDate::from_ymd_opt(2010, 7, if n == 168 { 15 } else { 22 }),
                minutes: None,
                files: vec![],
                kind: EpisodeType::Canon,
            })
            .collect();
        let item = |n, day, title: &str| Item {
            parent_index: Some(7),
            index: Some(n),
            originally_available_at: NaiveDate::from_ymd_opt(2010, 7, day),
            title: title.into(),
            ..Default::default()
        };
        let anchor = || item(18, 15, "Story 168");
        let changed = || item(19, 14, "Story 169");
        assert_eq!(
            classify(&[anchor(), changed()], &guide)[1].kind,
            EpisodeType::Canon
        );
        assert_eq!(classify(&[changed()], &guide)[0].kind, EpisodeType::Unknown);
        assert_eq!(
            classify(&[anchor(), item(19, 14, "Unrelated")], &guide)[1].kind,
            EpisodeType::Unknown
        );
    }
}
