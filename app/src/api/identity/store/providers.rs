//! Reviewed positions from independent providers, directed at existing guide identities.
use super::*;
use crate::api::resolver::{
    Entry as External, Evidence, Hold, Order, Position, Provider, Resolver, Rule,
};
use sea_orm::{DatabaseConnection, TransactionTrait};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    rules: Vec<Spec>,
}

#[derive(Serialize, Deserialize, FromQueryResult, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
struct Spec {
    provider: String,
    entry: String,
    order: String,
    season: Option<i32>,
    start: i32,
    end: Option<i32>,
    kind: String,
    guide: Option<String>,
    target: Option<i32>,
}

fn invalid() -> DbErr {
    DbErr::Custom("Invalid provider episode mapping".into())
}

fn provider(name: &str) -> Result<Provider, DbErr> {
    match name {
        "tvdb" => Ok(Provider::Tvdb),
        "anilist" => Ok(Provider::AniList),
        "mal" => Ok(Provider::MyAnimeList),
        "anidb" => Ok(Provider::AniDb),
        _ => Err(invalid()),
    }
}

fn order(name: &str, season: Option<i32>) -> Result<Order, DbErr> {
    match (name, season) {
        ("aired", Some(n)) => Ok(Order::Aired(n)),
        ("scene", Some(n)) => Ok(Order::Scene(n)),
        ("absolute", None) => Ok(Order::Absolute),
        ("special", None) => Ok(Order::Special),
        _ => Err(invalid()),
    }
}

fn guide_position(slug: &str, number: i32) -> Position<'_> {
    Position {
        entry: External {
            provider: Provider::AnimeFillerList,
            key: slug,
        },
        order: Order::Absolute,
        number,
    }
}

impl Spec {
    fn source(&self) -> Result<Position<'_>, DbErr> {
        Ok(Position {
            entry: External {
                provider: provider(&self.provider)?,
                key: &self.entry,
            },
            order: order(&self.order, self.season)?,
            number: self.start,
        })
    }

    fn rule(&self) -> Result<Rule<'_>, DbErr> {
        let first = self.source()?;
        if self.entry.trim() != self.entry || self.guide.as_ref().is_some_and(|g| g.trim() != g) {
            return Err(invalid());
        }
        let rule = match (
            self.kind.as_str(),
            self.end,
            self.guide.as_deref(),
            self.target,
        ) {
            ("range", Some(end), Some(g), Some(n)) => Rule::range(first, end, guide_position(g, n)),
            ("manual_range", Some(end), Some(g), Some(n)) => {
                Rule::manual_range(first, end, guide_position(g, n))
            }
            ("exception", None, Some(g), Some(n)) => {
                Rule::exact(first, guide_position(g, n), Evidence::Exception)
            }
            ("manual_episode", None, Some(g), Some(n)) => {
                Rule::exact(first, guide_position(g, n), Evidence::ManualEpisode)
            }
            ("block", None, None, None) => Rule::block(first, Provider::AnimeFillerList),
            _ => None,
        };
        rule.ok_or_else(invalid)
    }

    fn manual(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "manual_episode" | "manual_range" | "block"
        )
    }

    async fn save(&self, tx: &DatabaseTransaction, entry: &Entry) -> Result<(), DbErr> {
        let target = if let Some(slug) = &self.guide {
            Some(id(tx,sql("INSERT INTO source_entry(id,provider,instance,library,external_key,title)
                VALUES(?,'animefillerlist','','',?,'') ON CONFLICT(provider,instance,library,external_key)
                DO UPDATE SET external_key=excluded.external_key RETURNING id",[uuid().into(),slug.as_str().into()])).await?)
        } else {
            None
        };
        let rule = uuid();
        let season = self
            .season
            .map(|s| s.to_string())
            .unwrap_or_else(|| "none".into());
        let mapped = target.is_some();
        tx.execute_raw(sql(
            "INSERT INTO mapping_rule(id,source_entry_id,destination_entry_id,action,origin,
            source_order,source_kind,source_season,source_start,source_end,
            destination_order,destination_kind,destination_season,destination_start,revision_id)
            VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            [
                rule.as_str().into(),
                entry.id.as_str().into(),
                target.into(),
                if mapped { "map" } else { "block" }.into(),
                if self.manual() { "manual" } else { "provider" }.into(),
                self.order.as_str().into(),
                if self.source()?.special() {
                    "special"
                } else {
                    "regular"
                }
                .into(),
                season.into(),
                self.start.into(),
                self.end.unwrap_or(self.start).into(),
                mapped.then_some("absolute").into(),
                mapped.then_some("regular").into(),
                mapped.then_some("none").into(),
                self.target.into(),
                entry.revision.as_str().into(),
            ],
        ))
        .await?;
        tx.execute_raw(sql(
            "INSERT INTO provider_rule(rule_id,evidence,active) VALUES(?,?,1)",
            [rule.into(), self.kind.as_str().into()],
        ))
        .await?;
        Ok(())
    }
}

/// The operator file is a complete snapshot. No file means keep the saved rules.
/// Apply before serving requests, or under AppState.writer.
pub async fn replace(db: &DatabaseConnection, json: &str) -> Result<(), DbErr> {
    let mut snapshot: Snapshot = serde_json::from_str(json).map_err(|_| invalid())?;
    if snapshot.version != 1 {
        return Err(invalid());
    }
    snapshot.rules.sort();
    snapshot.rules.dedup();
    // Bound work before expanding explicit ranges, including overlapping inputs.
    let mut remaining = 100_000;
    for spec in &snapshot.rules {
        spec.rule()?;
        let len = spec.end.unwrap_or(spec.start) - spec.start + 1;
        if len > remaining {
            return Err(invalid());
        }
        remaining -= len;
    }
    let tx = db.begin().await?;
    tx.execute_unprepared("UPDATE provider_rule SET active=0 WHERE active=1")
        .await?;
    for group in snapshot
        .rules
        .chunk_by(|a, b| a.provider == b.provider && a.entry == b.entry)
    {
        let first = &group[0];
        let entry = Entry::open(
            &tx,
            [&first.provider, "", "", &first.entry],
            "",
            None,
            None,
            group,
        )
        .await?;
        let reused = tx
            .execute_raw(sql(
                "UPDATE provider_rule SET active=1 WHERE rule_id IN
            (SELECT id FROM mapping_rule WHERE revision_id=?)",
                [entry.revision.as_str().into()],
            ))
            .await?;
        if reused.rows_affected() == 0 {
            for spec in group {
                spec.save(&tx, &entry).await?;
            }
        }
    }
    // Only a replacement snapshot can retire a provider reference.
    tx.execute_unprepared(
        "UPDATE source_episode SET available=0 WHERE key_kind='provider_position' AND available=1",
    )
    .await?;
    refresh(&tx, None).await?;
    tx.commit().await
}

struct Saved {
    id: String,
    entry: Entry,
    spec: Spec,
}

#[derive(FromQueryResult)]
struct Anchor {
    slug: String,
    number: i32,
    story: String,
}

pub(in crate::api::identity) async fn refresh(
    tx: &DatabaseTransaction,
    changed_guide: Option<&str>,
) -> Result<(), DbErr> {
    let query = "SELECT r.id,r.source_entry_id,r.revision_id,e.provider,e.external_key AS entry,
                r.source_order AS 'order',CAST(NULLIF(r.source_season,'none') AS INTEGER) AS season,
                r.source_start AS start,CASE WHEN a.evidence IN ('range','manual_range') THEN r.source_end END AS 'end',
                a.evidence AS kind,g.external_key AS guide,r.destination_start AS target
         FROM provider_rule a JOIN mapping_rule r ON r.id=a.rule_id
         JOIN source_entry e ON e.id=r.source_entry_id
         LEFT JOIN source_entry g ON g.id=r.destination_entry_id
         WHERE a.active=1 ORDER BY r.id";
    let mut groups = BTreeMap::new();
    for row in tx.query_all_raw(sql(query, [])).await? {
        let spec = Spec::from_query_result(&row, "")?;
        let saved = Saved {
            id: row.try_get_by_index(0)?,
            entry: Entry {
                id: row.try_get_by_index(1)?,
                revision: row.try_get_by_index(2)?,
                changed_edition: false,
            },
            spec,
        };
        // Multiple orders may legitimately describe one story. Within an order
        // two tracker entries claiming the same episode are a conflict.
        let group = (saved.spec.provider.clone(), saved.spec.order.clone());
        groups.entry(group).or_insert_with(Vec::new).push(saved);
    }
    // Recheck all possible competing claims in each affected order.
    if let Some(slug) = changed_guide {
        groups.retain(|_, rules| rules.iter().any(|r| r.spec.guide.as_deref() == Some(slug)));
    }
    if groups.is_empty() {
        return Ok(());
    }
    let query = "SELECT e.external_key AS slug,ep.number,p.story_episode_id AS story
         FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
         JOIN episode_position ep ON ep.source_episode_id=s.id
         JOIN current_identity c ON c.source_episode_id=s.id
         JOIN identity_decision d ON d.id=c.decision_id JOIN decision_part p ON p.decision_id=d.id
         WHERE e.provider='animefillerlist' AND ep.ordering='absolute' AND s.available=1 AND d.state='confirmed'
         AND e.id IN (SELECT r.destination_entry_id FROM mapping_rule r JOIN provider_rule a ON a.rule_id=r.id WHERE a.active=1)";
    let anchors = tx
        .query_all_raw(sql(query, []))
        .await?
        .iter()
        .map(|r| Anchor::from_query_result(r, ""))
        .collect::<Result<Vec<_>, _>>()?;
    let mut prior = HashMap::new();
    let mut batch = Batch::default();
    for saved in groups.values() {
        for rule in saved {
            if !prior.contains_key(&rule.entry.id) {
                prior.insert(rule.entry.id.clone(), rule.entry.previous(tx).await?);
            }
        }
        resolve_group(
            saved,
            &anchors,
            &mut prior,
            &mut batch,
            changed_guide.is_none(),
        )?;
    }
    batch.flush(tx).await
}

fn resolve_group(
    saved: &[Saved],
    anchors: &[Anchor],
    prior: &mut HashMap<String, HashMap<String, Prior>>,
    batch: &mut Batch,
    publishing: bool,
) -> Result<(), DbErr> {
    let rules = saved
        .iter()
        .map(|s| s.spec.rule())
        .collect::<Result<Vec<_>, _>>()?;
    let mut sources = HashSet::new();
    for saved in saved {
        let start = saved.spec.source()?;
        for number in start.number..=saved.spec.end.unwrap_or(start.number) {
            sources.insert(Position { number, ..start });
        }
    }
    let sources: Vec<_> = sources.into_iter().collect();
    let positions = anchors.iter().map(|a| guide_position(&a.slug, a.number));
    let stories: HashMap<_, _> = positions.clone().zip(anchors).collect();
    let resolver = Resolver::new(&rules, positions);
    let resolved = resolver.resolve_traced(&sources, Provider::AnimeFillerList.into());
    let entries: HashMap<_, _> = saved
        .iter()
        .map(|s| (s.spec.entry.as_str(), &s.entry))
        .collect();
    for (pos, (index, result)) in sources.into_iter().zip(resolved) {
        let entry = entries[pos.entry.key];
        let selected = index.map(|i| &saved[i]);
        let key = position_key(pos);
        let previous = prior.get_mut(&entry.id).unwrap().remove(&key);
        let source = previous.as_ref().map(|p| p.id.clone()).unwrap_or_else(uuid);
        if publishing {
            let (ordering, season) = parts(pos.order);
            batch.sources.push([
                source.as_str().into(),
                entry.id.as_str().into(),
                "provider_position".into(),
                key.into(),
                entry.revision.as_str().into(),
                "".into(),
                Option::<String>::None.into(),
                Option::<i32>::None.into(),
            ]);
            if previous.is_none() {
                batch.positions.push([
                    source.as_str().into(),
                    ordering.into(),
                    if pos.special() { "special" } else { "regular" }.into(),
                    season.into(),
                    pos.number.into(),
                ]);
            }
        } else if previous.is_none() {
            return Err(DbErr::Custom("Missing published provider position".into()));
        }
        let manual = selected.is_some_and(|s| s.spec.manual());
        let (state, reason, story) = match result {
            Ok(mapped) => {
                let story = &stories[&mapped.target].story;
                if !manual
                    && previous
                        .as_ref()
                        .and_then(|p| p.prior_story.as_ref())
                        .is_some_and(|prior| prior != story)
                {
                    ("conflict", "identity_changed", None)
                } else {
                    (
                        "confirmed",
                        selected.unwrap().spec.kind.as_str(),
                        Some(story.clone()),
                    )
                }
            }
            Err(Hold::Blocked) => ("blocked", "manual_block", None),
            Err(Hold::MissingTarget) => ("candidate", "missing_target", None),
            Err(Hold::DuplicateTarget) => ("conflict", "duplicate_target", None),
            Err(Hold::Conflict) => ("conflict", "rule_conflict", None),
            Err(Hold::DuplicateSource | Hold::NoRule) => return Err(invalid()),
        };
        batch.record(
            entry,
            source,
            previous,
            Assignment {
                state,
                reason,
                story,
                rule: selected.map(|s| s.id.as_str()),
                origin: if manual { "manual" } else { "import" },
            },
        );
    }
    Ok(())
}

fn parts(order: Order) -> (&'static str, String) {
    match order {
        Order::Absolute => ("absolute", "none".into()),
        Order::Special => ("special", "none".into()),
        Order::Aired(n) => ("aired", n.to_string()),
        Order::Scene(n) => ("scene", n.to_string()),
    }
}

pub(in crate::api::identity) fn position_key(pos: Position<'_>) -> String {
    let (name, season) = parts(pos.order);
    format!("{name}/{season}/{}", pos.number)
}

#[derive(Debug)]
pub struct ProviderPosition {
    pub provider: Provider,
    pub entry: String,
    pub order: Order,
    pub number: i32,
}
impl ProviderPosition {
    pub fn position(&self) -> Position<'_> {
        Position {
            entry: External {
                provider: self.provider,
                key: &self.entry,
            },
            order: self.order,
            number: self.number,
        }
    }
}

/// Only return active, uniquely confirmed counterparts. Never invert a range
/// directly: exceptions, retired revisions and competing entries may invalidate it.
pub async fn for_story(
    db: &impl ConnectionTrait,
    story: Uuid,
) -> Result<Vec<ProviderPosition>, DbErr> {
    let query = "SELECT e.provider,e.external_key,ep.ordering,CAST(NULLIF(ep.season_key,'none') AS INTEGER),ep.number
         FROM decision_part p JOIN current_identity c ON c.decision_id=p.decision_id
         JOIN identity_decision d ON d.id=c.decision_id
         JOIN source_episode s ON s.id=c.source_episode_id
         JOIN source_entry e ON e.id=s.entry_id
         JOIN episode_position ep ON ep.source_episode_id=s.id
         WHERE p.story_episode_id=? AND s.key_kind='provider_position' AND s.available=1 AND d.state='confirmed'
         ORDER BY e.provider,ep.ordering,e.external_key,ep.season_key,ep.number";
    db.query_all_raw(sql(query, [story.to_string().into()]))
        .await?
        .into_iter()
        .map(|row| {
            Ok(ProviderPosition {
                provider: provider(&row.try_get_by_index::<String>(0)?)?,
                entry: row.try_get_by_index(1)?,
                order: order(
                    &row.try_get_by_index::<String>(2)?,
                    row.try_get_by_index(3)?,
                )?,
                number: row.try_get_by_index(4)?,
            })
        })
        .collect()
}
