use super::{normalize_title, plex_show, series, DatabaseTransaction, DbErr, HashMap, Uuid};
use chrono::NaiveDate;
use sea_orm::{ConnectionTrait, DbBackend, FromQueryResult, Statement, Value};
use serde::Serialize;
use sha2::{Digest, Sha256};

fn uuid() -> String {
    Uuid::new_v4().to_string()
}

pub(super) fn sql<const N: usize>(text: &str, values: [Value; N]) -> Statement {
    Statement::from_sql_and_values(DbBackend::Sqlite, text, values)
}

async fn id(tx: &DatabaseTransaction, stmt: Statement) -> Result<String, DbErr> {
    tx.query_one_raw(stmt)
        .await?
        .ok_or_else(|| DbErr::Custom("Missing identity row".into()))?
        .try_get_by_index(0)
}

// Keep every statement below SQLite's historical 999-variable limit.
pub(in crate::api) async fn insert<const N: usize>(
    tx: &DatabaseTransaction,
    table: &str,
    rows: Vec<[Value; N]>,
    suffix: &str,
) -> Result<(), DbErr> {
    let group = format!("({})", vec!["?"; N].join(","));
    for chunk in rows.chunks(900 / N) {
        let values = vec![group.as_str(); chunk.len()].join(",");
        let statement = Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("INSERT INTO {table} VALUES {values} {suffix}"),
            chunk.iter().flatten().cloned(),
        );
        tx.execute_raw(statement).await?;
    }
    Ok(())
}

#[derive(Default, Serialize)]
pub(super) struct Observation {
    pub key: String,
    pub season: Option<i32>,
    pub number: Option<i32>,
    pub title: String,
    pub date: Option<NaiveDate>,
    pub anidb: Option<i32>,
    pub label: Option<&'static str>,
    pub raw_label: Option<String>,
}

pub(super) enum Decision {
    Guide,
    Confirmed { story: String, reason: &'static str },
    Season { story: String, rule: String },
    Reviewed { story: String, rule: String },
    Candidate(&'static str),
    Conflict(&'static str),
}

pub(super) struct Anchor {
    pub story: String,
    pub number: i32,
    pub aid: Option<i32>,
}

pub(super) struct Entry {
    id: String,
    revision: String,
    changed_edition: bool,
}

impl Entry {
    pub async fn guide(
        tx: &DatabaseTransaction,
        show: &series::Model,
        items: &[Observation],
    ) -> Result<Self, DbErr> {
        Self::open(
            tx,
            ["animefillerlist", "", "", &show.slug],
            &show.title,
            None,
            show.anidb_id,
            items,
        )
        .await
    }

    pub async fn plex(
        tx: &DatabaseTransaction,
        show: &plex_show::Model,
        items: &[Observation],
    ) -> Result<Self, DbErr> {
        Self::open(
            tx,
            ["plex", &show.machine, &show.section, &show.rating_key],
            &show.title,
            show.year,
            None,
            (&show.slug, show.pinned, items),
        )
        .await
    }

    async fn open(
        tx: &DatabaseTransaction,
        scope: [&str; 4],
        title: &str,
        year: Option<i32>,
        aid: Option<i32>,
        payload: impl Serialize,
    ) -> Result<Self, DbErr> {
        let [provider, instance, library, key] = scope;
        // A guide link may have created a placeholder before its first fetch.
        // Fill missing evidence once and compare future snapshots with that baseline.
        let statement = sql(
            "INSERT INTO source_entry(id,provider,instance,library,external_key,title,edition_year,anidb_series_id)
             VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(provider,instance,library,external_key)
             DO UPDATE SET title=CASE WHEN source_entry.title='' THEN excluded.title ELSE source_entry.title END,
                edition_year=coalesce(source_entry.edition_year,excluded.edition_year),
                anidb_series_id=coalesce(source_entry.anidb_series_id,excluded.anidb_series_id)
             RETURNING id,title,edition_year,anidb_series_id",
            [
                uuid().into(), provider.into(), instance.into(), library.into(),
                key.into(), title.into(), year.into(), aid.into(),
            ],
        );
        let row = tx
            .query_one_raw(statement)
            .await?
            .ok_or_else(|| DbErr::Custom("Missing source entry".into()))?;
        let entry: String = row.try_get_by_index(0)?;
        let prior: String = row.try_get_by_index(1)?;
        let prior_year: Option<i32> = row.try_get_by_index(2)?;
        let prior_aid: Option<i32> = row.try_get_by_index(3)?;
        let changed_edition = normalize_title(title) != normalize_title(&prior)
            || year.zip(prior_year).is_some_and(|(a, b)| a != b)
            || aid.zip(prior_aid).is_some_and(|(a, b)| a != b);
        let data = serde_json::to_vec(&(title, year, aid, payload))
            .map_err(|_| DbErr::Custom("Cannot fingerprint source".into()))?;
        let digest = format!("{:x}", Sha256::digest(data));
        let revision = id(
            tx,
            sql(
                "INSERT INTO source_revision(id,entry_id,digest) VALUES(?,?,?)
            ON CONFLICT(entry_id,digest) DO UPDATE SET digest=excluded.digest RETURNING id",
                [uuid().into(), entry.as_str().into(), digest.into()],
            ),
        )
        .await?;
        Ok(Self {
            id: entry,
            revision,
            changed_edition,
        })
    }

    pub async fn story_series(
        &self,
        tx: &DatabaseTransaction,
        title: &str,
    ) -> Result<String, DbErr> {
        id(
            tx,
            sql(
                "INSERT INTO story_series(id,title,origin_entry_id) VALUES(?,?,?)
            ON CONFLICT(origin_entry_id) DO UPDATE SET title=excluded.title RETURNING id",
                [uuid().into(), title.into(), self.id.as_str().into()],
            ),
        )
        .await
    }

    pub async fn guide_link(
        &self,
        tx: &DatabaseTransaction,
        show: &plex_show::Model,
    ) -> Result<Option<String>, DbErr> {
        let previous = tx.query_one_raw(sql(
            "SELECT r.id,r.origin,d.external_key FROM current_guide c
             JOIN mapping_rule r ON r.id=c.rule_id JOIN source_entry d ON d.id=r.destination_entry_id
             WHERE c.entry_id=?",
            [self.id.as_str().into()],
        )).await?;
        let origin = if show.pinned { "manual" } else { "candidate" };
        let mut predecessor = None;
        if let Some(row) = previous {
            let key: String = row.try_get_by_index(2)?;
            let old: String = row.try_get_by_index(1)?;
            let rule: String = row.try_get_by_index(0)?;
            if (old == "manual" && !show.pinned)
                || (old == origin && Some(&key) == show.slug.as_ref())
            {
                return Ok(Some(rule));
            }
            predecessor = Some(rule);
        }
        let Some(slug) = show.slug.as_deref() else {
            tx.execute_raw(sql(
                "DELETE FROM current_guide WHERE entry_id=?",
                [self.id.as_str().into()],
            ))
            .await?;
            return Ok(None);
        };
        // Preserve a pinned slug even if its guide is temporarily unavailable.
        let target = id(tx,sql("INSERT INTO source_entry(id,provider,instance,library,external_key,title)
            VALUES(?,'animefillerlist','','',?,'') ON CONFLICT(provider,instance,library,external_key)
            DO UPDATE SET external_key=excluded.external_key RETURNING id",[uuid().into(),slug.into()])).await?;
        let rule = uuid();
        tx.execute_raw(sql("INSERT INTO mapping_rule(id,source_entry_id,destination_entry_id,action,origin,revision_id,predecessor)
            VALUES(?,?,?,'guide',?,?,?)", [rule.as_str().into(),self.id.as_str().into(),target.into(),origin.into(),
            self.revision.as_str().into(),predecessor.into()])).await?;
        tx.execute_raw(sql(
            "INSERT INTO current_guide(entry_id,rule_id) VALUES(?,?)
            ON CONFLICT(entry_id) DO UPDATE SET rule_id=excluded.rule_id",
            [self.id.as_str().into(), rule.as_str().into()],
        ))
        .await?;
        Ok(Some(rule))
    }

    pub async fn anchors(
        &self,
        tx: &DatabaseTransaction,
    ) -> Result<HashMap<(String, NaiveDate), Option<Anchor>>, DbErr> {
        let rows = tx.query_all_raw(sql(
            "SELECT s.title,s.airdate,p.story_episode_id,CAST(s.source_key AS INTEGER),g.anidb_series_id FROM current_guide c
             JOIN mapping_rule r ON r.id=c.rule_id
             JOIN source_entry g ON g.id=r.destination_entry_id
             JOIN source_episode s ON s.entry_id=r.destination_entry_id
             JOIN current_identity i ON i.source_episode_id=s.id
             JOIN identity_decision d ON d.id=i.decision_id
             JOIN decision_part p ON p.decision_id=d.id
             WHERE c.entry_id=? AND s.available=1 AND d.state='confirmed' AND s.airdate IS NOT NULL",
            [self.id.as_str().into()])).await?;
        let mut anchors = HashMap::new();
        for row in rows {
            let title: String = row.try_get_by_index(0)?;
            let key = (normalize_title(&title), row.try_get_by_index(1)?);
            anchors
                .entry(key)
                .and_modify(|a| *a = None)
                .or_insert(Some(Anchor {
                    story: row.try_get_by_index(2)?,
                    number: row.try_get_by_index(3)?,
                    aid: row.try_get_by_index(4)?,
                }));
        }
        Ok(anchors)
    }

    async fn previous(&self, tx: &DatabaseTransaction) -> Result<HashMap<String, Prior>, DbErr> {
        let mut old = HashMap::new();
        for row in tx
            .query_all_raw(sql(
                "SELECT s.id,s.source_key,s.title,s.airdate,s.anidb_episode_id,
                    d.id AS decision_id,d.origin,d.state,d.reason,d.rule_id,p.story_episode_id,previous.story_episode_id AS prior_story,last.reason AS prior_reason
             FROM source_episode s JOIN current_identity i ON i.source_episode_id=s.id
             JOIN identity_decision d ON d.id=i.decision_id
             LEFT JOIN decision_part p ON p.decision_id=d.id AND p.sequence=1
             LEFT JOIN identity_decision last ON last.id=i.last_confirmed_id LEFT JOIN decision_part previous ON previous.decision_id=i.last_confirmed_id AND previous.sequence=1
             WHERE s.entry_id=?",
                [self.id.as_str().into()],
            ))
            .await?
        {
            let prior = Prior::from_query_result(&row, "")?;
            old.insert(prior.source_key.clone(), prior);
        }
        Ok(old)
    }

    pub async fn publish(
        &self,
        tx: &DatabaseTransaction,
        items: &[Observation],
        series: Option<&str>,
        rule: Option<&str>,
        decide: impl Fn(&Observation) -> Decision,
    ) -> Result<(), DbErr> {
        let mut old = self.previous(tx).await?;
        let mut batch = Batch::default();
        let mut first = 0;
        while first < items.len() {
            let item = &items[first];
            let mut next = first + 1;
            while next < items.len() && items[next].key == item.key {
                next += 1;
            }
            let decision = if next > first + 1 || item.key.is_empty() {
                Decision::Conflict("duplicate_or_empty_key")
            } else if self.changed_edition {
                Decision::Conflict("edition_changed")
            } else {
                decide(item)
            };
            let prior = old.remove(&item.key);
            let source = prior.as_ref().map(|p| p.id.clone()).unwrap_or_else(uuid);
            let decision = match &prior {
                Some(p) => p.reconcile(item, decision),
                None => decision,
            };
            batch.observe(self, &source, item, series.is_some());
            if !prior.as_ref().is_some_and(|p| p.origin == "manual") {
                let mut rule = rule;
                let season_rule;
                let (state, reason, story) = match decision {
                    Decision::Reviewed { story, rule: id } => {
                        season_rule = id;
                        rule = Some(&season_rule);
                        ("confirmed", "episode_review", Some(story))
                    }
                    Decision::Season { story, rule: id } => {
                        season_rule = id;
                        rule = Some(&season_rule);
                        ("confirmed", "season_guide", Some(story))
                    }
                    Decision::Guide => {
                        let story = match prior.as_ref().and_then(|p| p.story_episode_id.clone()) {
                            Some(id) => id,
                            None => {
                                let id = uuid();
                                batch.stories.push([
                                    id.as_str().into(),
                                    series
                                        .ok_or_else(|| {
                                            DbErr::Custom("Missing story series".into())
                                        })?
                                        .into(),
                                ]);
                                id
                            }
                        };
                        ("confirmed", "guide_position", Some(story))
                    }
                    Decision::Confirmed { story, reason } => ("confirmed", reason, Some(story)),
                    Decision::Conflict(reason) => ("conflict", reason, None),
                    Decision::Candidate(reason) => ("candidate", reason, None),
                };
                batch.record(
                    self,
                    source,
                    prior,
                    Assignment {
                        state,
                        reason,
                        story,
                        rule,
                        origin: "import",
                    },
                );
            }
            first = next;
        }
        tx.execute_raw(sql(
            "UPDATE source_episode SET available=0 WHERE entry_id=? AND available=1",
            [self.id.as_str().into()],
        ))
        .await?;
        tx.execute_raw(sql("DELETE FROM episode_position WHERE ordering=? AND source_episode_id IN (SELECT id FROM source_episode WHERE entry_id=?)",
            [if series.is_some() {"absolute"} else {"plex"}.into(), self.id.as_str().into()])).await?;
        batch.flush(tx).await
    }
}

#[derive(FromQueryResult)]
struct Prior {
    id: String,
    source_key: String,
    title: String,
    airdate: Option<NaiveDate>,
    anidb_episode_id: Option<i32>,
    decision_id: String,
    origin: String,
    state: String,
    reason: String,
    rule_id: Option<String>,
    story_episode_id: Option<String>,
    prior_story: Option<String>,
    prior_reason: Option<String>,
}

impl Prior {
    fn reconcile(&self, item: &Observation, proposed: Decision) -> Decision {
        if self.state == "conflict" && self.reason == "identity_changed" {
            return Decision::Conflict("identity_changed");
        }
        let changed_id = self
            .anidb_episode_id
            .zip(item.anidb)
            .is_some_and(|(a, b)| a != b);
        let changed_signature = !item.title.is_empty()
            && !self.title.is_empty()
            && normalize_title(&item.title) != normalize_title(&self.title)
            && !matches!((self.airdate,item.date),(Some(a),Some(b)) if a==b);
        // A Plex-only story can yield to a guide. Withdrawing a reviewed
        // guide may restore that source's own active binding, never a
        // different guide story. Signature and edition checks still apply.
        let reassigned = match (&self.prior_story, &proposed) {
            (
                Some(a),
                Decision::Confirmed {
                    reason: "plex_episode_guid" | "reviewed_file_title",
                    story: b,
                },
            ) => {
                a != b
                    && !matches!(
                        self.prior_reason.as_deref(),
                        Some("episode_review" | "season_guide")
                    )
            }
            (
                Some(a),
                Decision::Confirmed { story: b, .. } | Decision::Reviewed { story: b, .. },
            ) => {
                a != b
                    && self.reason != "season_guide"
                    && !matches!(
                        self.prior_reason.as_deref(),
                        Some("plex_episode_guid" | "reviewed_file_title")
                    )
            }
            (Some(a), Decision::Season { story, rule }) => {
                a != story && self.rule_id.as_ref() == Some(rule)
            }
            _ => false,
        };
        if self.prior_story.is_some()
            && (changed_id
                || changed_signature
                || reassigned
                || matches!(proposed, Decision::Conflict(_)))
        {
            return Decision::Conflict("identity_changed");
        }
        proposed
    }
}

#[derive(Default)]
struct Batch {
    stories: Vec<[Value; 2]>,
    sources: Vec<[Value; 8]>,
    positions: Vec<[Value; 5]>,
    claims: Vec<[Value; 5]>,
    decisions: Vec<[Value; 8]>,
    parts: Vec<[Value; 3]>,
    pointers: Vec<[Value; 3]>,
}

struct Assignment<'a> {
    state: &'a str,
    reason: &'a str,
    story: Option<String>,
    rule: Option<&'a str>,
    origin: &'a str,
}

impl Batch {
    fn record(
        &mut self,
        entry: &Entry,
        source: String,
        prior: Option<Prior>,
        assignment: Assignment<'_>,
    ) {
        let Assignment {
            state,
            reason,
            story,
            rule,
            origin,
        } = assignment;
        if !prior.as_ref().is_some_and(|p| {
            p.origin == origin
                && p.state == state
                && p.reason == reason
                && p.story_episode_id == story
                && p.rule_id.as_deref() == rule
        }) {
            let decision_id = uuid();
            self.decisions.push([
                decision_id.as_str().into(),
                source.as_str().into(),
                state.into(),
                reason.into(),
                entry.revision.as_str().into(),
                origin.into(),
                rule.into(),
                prior.map(|p| p.decision_id).into(),
            ]);
            let confirmed = story.is_some().then_some(decision_id.as_str());
            if let Some(story) = story {
                self.parts
                    .push([decision_id.as_str().into(), 1.into(), story.into()]);
            }
            self.pointers
                .push([source.into(), decision_id.as_str().into(), confirmed.into()]);
        }
    }

    fn observe(&mut self, entry: &Entry, source: &str, item: &Observation, guide: bool) {
        let kind = if guide { "guide_number" } else { "rating_key" };
        self.sources.push([
            source.into(),
            entry.id.as_str().into(),
            kind.into(),
            item.key.as_str().into(),
            entry.revision.as_str().into(),
            item.title.as_str().into(),
            item.date.into(),
            item.anidb.into(),
        ]);
        if let Some(n) = item.number.filter(|n| *n > 0) {
            let position = match (guide, item.season) {
                (true, _) => Some(("absolute", "regular", String::from("none"))),
                (false, Some(s)) if s >= 0 => Some((
                    "plex",
                    if s == 0 { "special" } else { "regular" },
                    s.to_string(),
                )),
                _ => None,
            };
            if let Some((order, kind, season)) = position {
                self.positions.push([
                    source.into(),
                    order.into(),
                    kind.into(),
                    season.into(),
                    n.into(),
                ]);
            }
        }
        if let Some(label) = item.label {
            self.claims.push([
                entry.id.as_str().into(),
                source.into(),
                entry.revision.as_str().into(),
                item.raw_label.as_deref().unwrap_or(label).into(),
                label.into(),
            ]);
        }
    }

    async fn flush(self, tx: &DatabaseTransaction) -> Result<(), DbErr> {
        insert(tx, "story_episode(id,story_series_id)", self.stories, "").await?;
        insert(tx,"source_episode(id,entry_id,key_kind,source_key,revision_id,title,airdate,anidb_episode_id)",self.sources,
            "ON CONFLICT(id) DO UPDATE SET available=1,revision_id=excluded.revision_id,title=excluded.title,
             airdate=excluded.airdate,anidb_episode_id=excluded.anidb_episode_id").await?;
        insert(
            tx,
            "episode_position(source_episode_id,ordering,kind,season_key,number)",
            self.positions,
            "",
        )
        .await?;
        insert(tx,"classification_claim(entry_id,source_episode_id,revision_id,raw_label,normalized_label)",self.claims,
            "ON CONFLICT(source_episode_id,revision_id) DO NOTHING").await?;
        insert(
            tx,
            "identity_decision(id,source_episode_id,state,reason,revision_id,origin,rule_id,predecessor)",
            self.decisions,
            "",
        )
        .await?;
        insert(
            tx,
            "decision_part(decision_id,sequence,story_episode_id)",
            self.parts,
            "",
        )
        .await?;
        insert(
            tx,
            "current_identity(source_episode_id,decision_id,last_confirmed_id)",
            self.pointers,
            "ON CONFLICT(source_episode_id) DO UPDATE SET decision_id=excluded.decision_id,
             last_confirmed_id=coalesce(excluded.last_confirmed_id,current_identity.last_confirmed_id)",
        )
        .await
    }
}

pub mod providers;
