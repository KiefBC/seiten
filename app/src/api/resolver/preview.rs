//! Side-by-side dry run for a single show in a verified aired order.
use super::{counts, Destination, Entry, Evidence, Hold, Order, Position, Resolver, Rule};
use crate::api::{matching, plex::Item};
use crate::{Episode, EpisodeType};
use chrono::NaiveDate;
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub struct Observation<'a> {
    pub key: &'a str,
    pub season: i32,
    pub number: i32,
    pub title: &'a str,
    pub airdate: Option<NaiveDate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome<'a> {
    pub guide: Option<Entry<'a>>,
    pub number: Option<i32>,
    pub kind: EpisodeType,
    pub eligible: bool,
}

pub struct Comparison<'a> {
    pub key: &'a str,
    pub legacy: Outcome<'a>,
    pub proposed: Outcome<'a>,
    pub reason: Result<Evidence, Hold>,
}

impl<'a> Outcome<'a> {
    fn new(guide: Entry<'a>, number: Option<i32>, kind: EpisodeType, special: bool) -> Self {
        Self {
            guide: number.map(|_| guide),
            number,
            kind,
            eligible: number.is_some() && !special && kind.collection_eligible(None),
        }
    }
}

pub struct LinkedGuide<'a, 'r> {
    pub entry: Entry<'a>,
    pub rows: &'r [Episode],
    pub pinned: bool,
}

/// Compare one scoped show's current guide with its proposed guide mappings.
/// The caller must verify the edition and aired order before supplying items.
/// Extra guides can cover continuations whose numbering restarts.
pub fn compare<'a>(
    show: Entry<'a>,
    items: &[Observation<'a>],
    legacy: LinkedGuide<'a, '_>,
    additional: &[(Entry<'a>, &[Episode])],
    rules: &[Rule<'a>],
) -> Vec<Comparison<'a>> {
    let mut indices = HashMap::<_, matching::Index>::new();
    let mut labels = HashMap::new();
    let mut targets = Vec::new();
    for (entry, rows) in
        std::iter::once((legacy.entry, legacy.rows)).chain(additional.iter().copied())
    {
        let index = indices.entry(entry).or_default();
        for row in rows {
            let Some(number) = row.absolute else { continue };
            index.add_episode(number, row);
            let position = Position {
                entry,
                order: Order::Absolute,
                number,
            };
            // Preserve repeated positions so the resolver can reject ambiguous labels.
            targets.push(position);
            labels.insert(position, row.kind);
        }
    }
    let sources: Vec<_> = items
        .iter()
        .map(|item| Position {
            entry: show,
            order: Order::Aired(item.season),
            number: item.number,
        })
        .collect();
    let inventory: Vec<_> = items
        .iter()
        .map(|item| Item {
            rating_key: item.key.into(),
            parent_index: Some(item.season),
            index: Some(item.number),
            title: item.title.into(),
            originally_available_at: item.airdate,
            ..Default::default()
        })
        .collect();
    let current = matching::classify(&inventory, legacy.rows);
    let destination = if legacy.pinned {
        Destination::Pinned(legacy.entry)
    } else {
        Destination::Any(legacy.entry.provider)
    };
    let proposed = Resolver::new(rules, targets).resolve(&sources, destination);
    let keys = counts(items.iter().map(|item| item.key));

    proposed
        .into_iter()
        .zip(current)
        .enumerate()
        .map(|(i, (decision, old))| {
            let special = sources[i].special();
            let checked = decision.and_then(|mapping| {
                if keys[items[i].key] > 1 {
                    return Err(Hold::DuplicateSource);
                }
                // Explicit IDs and manual decisions can resolve a title/date dispute.
                if matches!(mapping.evidence, Evidence::Range | Evidence::Exception) {
                    let anchor = indices[&mapping.target.entry]
                        .anchor(&inventory[i])
                        .map_err(|_| Hold::Conflict)?;
                    if anchor.is_some_and(|n| n != mapping.target.number) {
                        return Err(Hold::Conflict);
                    }
                }
                Ok(mapping)
            });
            let proposed = match checked {
                Ok(m) => Outcome::new(
                    m.target.entry,
                    Some(m.target.number),
                    labels[&m.target],
                    special,
                ),
                Err(_) => Outcome::new(legacy.entry, None, EpisodeType::Unknown, special),
            };
            Comparison {
                key: items[i].key,
                legacy: Outcome::new(legacy.entry, old.absolute, old.kind, special),
                proposed,
                reason: checked.map(|m| m.evidence),
            }
        })
        .collect()
}
