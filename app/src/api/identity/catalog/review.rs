//! Resolve only against the current scoped observation. Neither evidence from
//! another server nor the opaque browser token can select an arbitrary story.
use super::*;
use crate::{api::Error, AppState, IdentityReview};
use sea_orm::{FromQueryResult, TransactionTrait};
use std::collections::HashMap;

#[derive(FromQueryResult)]
struct Event {
    id: i64,
    subject: String,
    namespace: String,
    issue: String,
    evidence: String,
    action: String,
    external_id: Option<String>,
    promoted: Option<String>,
    previous: Option<String>,
}

pub(super) struct Issue {
    pub view: IdentityReview,
    subject: String,
    ns: String,
    evidence: String,
    digest: String,
    event: Option<Event>,
    automatic: bool,
    manual_record: Option<String>,
}

fn guard(series: &Series, subject: &str) -> String {
    let local = series.items.get(subject).map(|e| {
        (
            &e.ids,
            e.position,
            e.date,
            super::super::normalize_title(&e.title),
        )
    });
    fingerprint(&(
        series.year,
        super::super::normalize_title(&series.title),
        &series.ids,
        // Choosing a different series can invalidate an episode proposal,
        // including one accepted before a public ID was available.
        (subject != "series").then_some(&series.selected),
        local,
    ))
}

async fn events(db: &impl ConnectionTrait, snapshot: &str) -> Result<Vec<Event>, DbErr> {
    let query="SELECT * FROM provider_review_event WHERE id IN
        (SELECT max(ev.id) FROM provider_review_event ev JOIN provider_head h ON ev.entry_id=h.entry_id
         WHERE h.snapshot_id=? GROUP BY ev.subject,ev.namespace)";
    db.query_all_raw(sql(query, [snapshot.into()]))
        .await?
        .iter()
        .map(|r| Event::from_query_result(r, ""))
        .collect()
}

fn matches_decision(e: &Event, s: &Series) -> bool {
    e.subject == "series"
        || s.items
            .get(&e.subject)
            .is_some_and(|ep| e.promoted.as_ref().or(e.previous.as_ref()) == Some(&ep.decision))
}

pub(super) async fn select(db: &impl ConnectionTrait, s: &mut Series) -> Result<(), DbErr> {
    let mut latest = events(db, &s.snapshot).await?;
    latest.sort_by_key(|e| e.subject != "series");
    for event in latest {
        if event.evidence != guard(s, &event.subject) || !matches_decision(&event, s) {
            continue;
        }
        let Some(id) = event.external_id else {
            continue;
        };
        if event.subject == "series" {
            s.selected.insert(event.namespace, id);
        } else if let Some(ep) = s.items.get_mut(&event.subject) {
            ep.selected.insert(event.namespace, id);
        }
    }
    Ok(())
}

#[derive(Default)]
struct Options {
    tmdb_record: Option<(String, String)>,
    manual_record: Option<String>,
    reasons: BTreeSet<String>,
    choices: BTreeSet<String>,
    records: BTreeSet<String>,
    automatic: bool,
}
type OptionsByKey = BTreeMap<(String, String), Options>;

fn url(ns: &str, series: bool, id: &str) -> String {
    let base = match (ns, series) {
        ("tvdb", true) => "https://thetvdb.com/dereferrer/series/",
        ("tvdb", false) => "https://thetvdb.com/dereferrer/episode/",
        ("tvmaze", true) => "https://www.tvmaze.com/shows/",
        ("tvmaze", false) => "https://www.tvmaze.com/episodes/",
        ("imdb", _) => "https://www.imdb.com/title/",
        ("tmdb", true) => "https://www.themoviedb.org/tv/",
        _ => return String::new(),
    };
    format!("{base}{id}")
}

pub(super) async fn list(
    db: &impl ConnectionTrait,
    s: &Series,
    changes: &Changes,
) -> Result<Vec<Issue>, DbErr> {
    let mut pending = OptionsByKey::new();
    let mut history = BTreeMap::new();
    for e in events(db, &s.snapshot).await? {
        let key = (e.subject.clone(), e.namespace.clone());
        if e.external_id.is_some() {
            pending.entry(key.clone()).or_default();
        }
        history.insert(key, e);
    }
    let mut claims = BTreeMap::<(String, String), BTreeSet<String>>::new();
    for (subject, ids) in std::iter::once(("series", &s.ids))
        .chain(s.items.iter().map(|(id, e)| (id.as_str(), &e.ids)))
    {
        for (ns, id) in ids {
            if ns != "plex" {
                claims
                    .entry((subject.to_owned(), ns.clone()))
                    .or_default()
                    .insert(id.clone());
            }
        }
    }
    if s.aliases.is_empty() && !s.ids.iter().any(|(n, _)| n != "plex") {
        pending.entry(("series".into(),"tvdb".into())).or_default().reasons.insert(
            "No public series ID from Plex. Enter a verified TheTVDB series ID and sync to compare episodes.".into());
    }
    let mut old = BTreeMap::<(String, String), BTreeSet<String>>::new();
    let prior=db.query_all_raw(sql(
        "SELECT coalesce(g.source_episode_id,'series'),g.namespace,g.external_id FROM provider_snapshot p
         JOIN plex_guid g ON g.snapshot_id=p.previous_id WHERE p.id=? AND g.namespace!='plex'",[s.snapshot.as_str().into()])).await?;
    for r in prior {
        old.entry((r.try_get_by_index(0)?, r.try_get_by_index(1)?))
            .or_default()
            .insert(r.try_get_by_index(2)?);
    }
    for (key, before) in &old {
        if !claims.contains_key(key) && (key.0 == "series" || s.items.contains_key(&key.0)) {
            let previous = before.iter().cloned().collect::<Vec<_>>().join(", ");
            pending.entry(key.clone()).or_default().reasons.insert(format!("Plex no longer supplies {previous}. Check the edition. This does not establish retirement."));
        }
    }
    for (key, ids) in &claims {
        let series = key.0 == "series";
        let was = old.get(key);
        let aliases = series && key.1 == "tvdb" && !s.aliases.is_empty();
        if ids.len() > 1 || was.is_some_and(|before| before != ids) || aliases {
            let options = pending.entry(key.clone()).or_default();
            if aliases {
                options.reasons.insert(
                    "Historical identifiers, verified by file titles. Check the edition.".into(),
                );
                options.choices.extend(s.aliases.iter().cloned());
            }
            let previous = was.map(|v| v.iter().cloned().collect::<Vec<_>>().join(", "));
            if !aliases || ids.len() > 1 || previous.is_some() {
                options.reasons.insert(previous.map_or_else(
                    || "Conflicting identifiers".into(),
                    |old| format!("Prior Plex ID {old}"),
                ));
            }
            if series {
                options.choices.extend(ids.iter().cloned());
            }
        }
    }
    if !s.aliases.is_empty() && !s.ids.iter().any(|(ns, _)| ns == "tvdb") {
        let options = pending.entry(("series".into(), "tvdb".into())).or_default();
        options
            .reasons
            .insert("Reviewed historical aliases. Verify the edition.".into());
        options.choices.extend(s.aliases.iter().cloned());
    }
    for ((subject, ns), ids) in &claims {
        if ns != "tvdb" {
            continue;
        }
        let kind = if subject == "series" {
            "series"
        } else {
            "episodes"
        };
        for id in ids {
            let result = changes.resolve(kind, id);
            if result == Ok(None) {
                continue;
            }
            let options = pending.entry((subject.clone(), ns.clone())).or_default();
            options.choices.remove(id);
            match result {
                Ok(Some(next)) => {
                    options
                        .reasons
                        .insert(format!("Provider merge {id} → {next}"));
                    if subject == "series"
                        || s.items.get(subject).is_some_and(|e| e.story.is_some())
                    {
                        options.choices.insert(next);
                    }
                }
                _ => {
                    options.reasons.insert(format!(
                        "Deleted or contradictory record {id}. Verify before correcting."
                    ));
                }
            }
        }
    }
    let refs=db.query_all_raw(sql(
        "SELECT r.source_episode_id,c.provider,r.external_id,r.basis,r.decision_id,r.season,r.number,c.checked_at,c.series_id
        FROM provider_check c JOIN provider_reference r ON r.check_id=c.id
        WHERE c.snapshot_id=? AND c.status='complete' AND NOT EXISTS(
            SELECT 1 FROM provider_review_event ev WHERE ev.snapshot_id=c.snapshot_id
              AND ((ev.subject='series' AND ev.action IN ('accept','undo'))
                OR (ev.subject=r.source_episode_id AND ev.namespace=c.provider AND ev.action='accept' AND ev.promoted IS NULL))
              AND unixepoch(ev.decided_at)>=c.checked_at) AND c.id=(
            SELECT id FROM provider_check p WHERE p.snapshot_id=c.snapshot_id AND p.provider=c.provider
            ORDER BY p.checked_at DESC,p.id LIMIT 1)",[s.snapshot.as_str().into()])).await?;
    for r in refs {
        let source: String = r.try_get_by_index(0)?;
        let Some(ep) = s.items.get(&source) else {
            continue;
        };
        if ep.decision != r.try_get_by_index::<String>(4)? {
            continue;
        }
        let ns: String = r.try_get_by_index(1)?;
        let basis: String = r.try_get_by_index(3)?;
        let strong = basis == "identifier, title, date and position";
        let positive = strong
            || matches!(
                basis.as_str(),
                "identifier and position" | "title and position"
            );
        // A position by itself never authorizes a match. A user may inspect
        // the actual provider record and enter that exact ID to confirm it.
        let manual = basis == "insufficient evidence"
            && ep.story.is_none()
            && !ep.blocked
            && ep.position.is_some_and(|(s, n)| s > 0 && n > 0)
            && ep.position
                == r.try_get_by_index::<Option<i32>>(5)?
                    .zip(r.try_get_by_index::<Option<i32>>(6)?);
        if !(manual
            || positive && ep.story.is_none()
            || basis.contains("conflict")
            || basis.starts_with("merge ")
            || basis.contains("deletion"))
        {
            continue;
        }
        let mut reason = basis.clone();
        let options = pending.entry((source, ns.clone())).or_default();
        if let Some(id) = r.try_get_by_index::<Option<String>>(2)? {
            if manual {
                options.manual_record = Some(id.clone());
            }
            options.records.insert(id.clone());
            reason.push_str(&format!(" · record {id}"));
            if let (Some(season), Some(number)) = (
                r.try_get_by_index::<Option<i32>>(5)?,
                r.try_get_by_index::<Option<i32>>(6)?,
            ) {
                reason.push_str(&format!(" S{season:02} E{number:02}"));
                if ns == "tmdb" {
                    if let Some(series) = r
                        .try_get_by_index::<Option<String>>(8)?
                        .filter(|s| valid_id(s))
                    {
                        options.tmdb_record=Some((id.clone(),format!("https://www.themoviedb.org/tv/{series}/season/{season}/episode/{number}")));
                    }
                }
            }
            if positive
                || (ep.story.is_some()
                    && (basis == "identifier conflict" || basis.starts_with("merge ")))
            {
                options.choices.insert(id);
            }
        }
        options.automatic = strong
            && options.reasons.is_empty()
            && r.try_get_by_index::<i64>(7)? >= chrono::Utc::now().timestamp() - 600;
        options.reasons.insert(reason);
    }
    let mut result = vec![];
    let mut competing = BTreeMap::new();
    for (subject, _) in pending.keys() {
        *competing.entry(subject.clone()).or_insert(0) += 1;
    }
    // Distinct episode orders can disagree on hundreds of slots. Keep the
    // individual comparisons in the evidence panel and notify once per order.
    let mut grouped = BTreeMap::<(String, &str), Vec<_>>::new();
    for (key, options) in &pending {
        if key.0 == "series"
            || !options.choices.is_empty()
            || options.reasons.len() != 1
            || history.get(key).is_some_and(|e| e.external_id.is_some())
        {
            continue;
        }
        let reason = options.reasons.first().unwrap();
        for label in ["order conflict", "date conflict"] {
            if reason.starts_with(label) {
                grouped.entry((key.1.clone(), label)).or_default().push((
                    key.clone(),
                    reason.clone(),
                    s.items[&key.0].position,
                ));
            }
        }
    }
    for ((ns, label), rows) in grouped {
        if rows.len() < 2 {
            continue;
        }
        for (key, _, _) in &rows {
            pending.remove(key);
        }
        let subject = format!("group-{label}");
        let key = (subject.clone(), ns.clone());
        let event = history.remove(&key);
        let evidence = guard(s, &subject);
        let digest = fingerprint(&(&key, &evidence, &rows));
        let token = fingerprint(&(&s.snapshot, &digest, event.as_ref().map(|e| e.id)));
        let dismissed = event
            .as_ref()
            .is_some_and(|e| e.action == "dismiss" && e.issue == digest);
        let view=IdentityReview{
            title:format!("{ns} · {label}"),
            explanation:format!("{} episodes disagree with this provider. Compare episode order below and verify the edition before changing any match.",rows.len()),
            dismissed,token,..Default::default()
        };
        result.push(Issue {
            view,
            subject,
            ns,
            evidence,
            digest,
            event,
            automatic: false,
            manual_record: None,
        });
    }
    for (key, mut options) in pending {
        let event = history.remove(&key);
        let evidence = guard(s, &key.0);
        let series = key.0 == "series";
        let ep = s.items.get(&key.0);
        let accepted = event.as_ref().and_then(|e| e.external_id.clone());
        let stale = accepted.as_deref().is_some_and(|id| {
            event
                .as_ref()
                .is_some_and(|e| e.evidence != evidence || !matches_decision(e, s))
                || (key.1 == "tvdb"
                    && changes.resolve(if series { "series" } else { "episodes" }, id) != Ok(None))
                || (!series
                    && options
                        .reasons
                        .iter()
                        .any(|r| r.contains("conflict") || r.contains("deletion")))
        });
        let position = if series {
            "Series".into()
        } else if let Some((season, number)) = ep.and_then(|e| e.position) {
            format!("S{season:02} E{number:02}")
        } else {
            continue;
        };
        if ep.is_some_and(|e| e.blocked || e.position.is_none_or(|p| p.0 <= 0 || p.1 <= 0)) {
            options.choices.clear();
        }
        if let Some(ids) = claims.get(&key) {
            options.records.extend(ids.iter().cloned());
            options.reasons.insert(format!(
                "Plex {}",
                ids.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        if key.1 == "tvdb" {
            options.choices.retain(|id| {
                changes.resolve(if series { "series" } else { "episodes" }, id) == Ok(None)
            });
        }
        let digest = fingerprint(&(&key, &evidence, &options.reasons, &options.choices));
        let dismissed = event
            .as_ref()
            .is_some_and(|e| e.action == "dismiss" && e.issue == digest);
        let token = fingerprint(&(
            &s.snapshot,
            &digest,
            ep.map(|e| &e.decision),
            event.as_ref().map(|e| e.id),
            &s.selected,
        ));
        if event.as_ref().is_some_and(|e| e.action == "automatic") {
            options.reasons.insert("Automatically matched by provider ID, edition year, title, date and episode order.".into());
        }
        if let Some(id) = &accepted {
            options.records.insert(id.clone());
        }
        if options.reasons.is_empty() {
            options
                .reasons
                .insert("Previously reviewed provider record. Undo to reconsider.".into());
        }
        let view = IdentityReview {
            title: format!("{position} · {}", key.1),
            explanation: options.reasons.into_iter().collect::<Vec<_>>().join(" · "),
            records: options
                .records
                .union(&options.choices)
                .filter_map(|id| {
                    let link = url(&key.1, series, id);
                    (!link.is_empty()).then(|| (id.clone(), link))
                })
                .chain(options.tmdb_record)
                .collect(),
            choices: options.choices.into_iter().collect(),
            accepted,
            dismissed,
            stale,
            token,
            manual_episode: options.manual_record.is_some(),
            manual_series: series && matches!(key.1.as_str(), "tvdb" | "tmdb" | "tvmaze"),
        };
        let automatic = options.automatic
            && competing[&key.0] == 1
            && !competing.contains_key("series")
            && event.is_none();
        result.push(Issue {
            manual_record: options.manual_record,
            subject: key.0,
            ns: key.1,
            view,
            evidence,
            digest,
            event,
            automatic,
        });
    }
    result.sort_by_key(|r| {
        (
            r.view.accepted.is_some(),
            r.view.dismissed,
            r.view.title.clone(),
        )
    });
    Ok(result)
}

pub async fn review_counts(db: &impl ConnectionTrait) -> Result<HashMap<String, usize>, DbErr> {
    let mut counts = HashMap::new();
    let changes = worker::saved_changes(db).await?;
    let rows=db.query_all_raw(sql("SELECT s.rating_key,h.snapshot_id FROM provider_head h
        JOIN source_entry e ON e.id=h.entry_id JOIN plex_shows s ON s.machine=e.instance AND s.section=e.library AND s.rating_key=e.external_key
        JOIN provider_snapshot p ON p.id=h.snapshot_id
        WHERE NOT EXISTS(SELECT 1 FROM plex_guid g WHERE g.snapshot_id=h.snapshot_id AND g.source_episode_id IS NULL AND g.namespace!='plex')
        OR p.previous_id IS NOT NULL OR EXISTS(SELECT 1 FROM provider_review_event x WHERE x.entry_id=h.entry_id)
        OR EXISTS(SELECT 1 FROM provider_check c WHERE c.snapshot_id=h.snapshot_id AND c.status='complete')
        OR EXISTS(SELECT 1 FROM provider_change)
        OR EXISTS(SELECT 1 FROM plex_guid g WHERE g.snapshot_id=h.snapshot_id GROUP BY source_episode_id,namespace HAVING count(*)>1)
        OR EXISTS(SELECT 1 FROM source_episode z JOIN current_identity i ON i.source_episode_id=z.id JOIN identity_decision d ON d.id=i.decision_id
           WHERE z.entry_id=h.entry_id AND d.reason='reviewed_file_title')",[])).await?;
    for row in rows {
        let id: String = row.try_get_by_index(1)?;
        if let Some(s) = Series::read(db, &id).await? {
            let count = list(db, &s, &changes)
                .await?
                .iter()
                .filter(|r| !r.view.dismissed && (r.view.accepted.is_none() || r.view.stale))
                .count();
            if count > 0 {
                counts.insert(row.try_get_by_index(0)?, count);
            }
        }
    }
    Ok(counts)
}

fn stale() -> Error {
    Error("The identity or evidence changed. Reopen episode identifiers.")
}
fn valid_id(id: &str) -> bool {
    !id.starts_with('0')
        && id
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n.to_string() == id)
}

async fn promote(
    tx: &DatabaseTransaction,
    s: &Series,
    source: &str,
    decision: &str,
    automatic: bool,
) -> crate::api::Result<String> {
    let row = tx
        .query_one_raw(sql(
            "SELECT c.candidate_id,e.id,e.title,z.revision_id FROM provider_candidate c
         JOIN source_episode z ON z.id=c.source_episode_id JOIN source_entry e ON e.id=z.entry_id
         JOIN current_identity i ON i.source_episode_id=z.id AND i.decision_id=c.decision_id
         JOIN identity_decision d ON d.id=i.decision_id
         WHERE z.available=1 AND c.source_episode_id=? AND c.decision_id=? AND d.state='candidate'
         AND i.last_confirmed_id IS NULL AND d.origin='import'",
            [source.into(), decision.into()],
        ))
        .await?
        .ok_or_else(stale)?;
    let story: String = row.try_get_by_index(0)?;
    let entry: String = row.try_get_by_index(1)?;
    let title: String = row.try_get_by_index(2)?;
    let revision: String = row.try_get_by_index(3)?;
    tx.execute_raw(sql(
        "INSERT INTO story_series(id,title,edition_year,origin_entry_id) VALUES(?,?,?,?)
         ON CONFLICT(origin_entry_id) DO NOTHING",
        [
            Uuid::new_v4().to_string().into(),
            title.into(),
            s.year.into(),
            entry.as_str().into(),
        ],
    ))
    .await?;
    tx.execute_raw(sql("INSERT INTO story_episode(id,story_series_id) SELECT ?,id FROM story_series WHERE origin_entry_id=?
        ON CONFLICT(id) DO NOTHING",[story.as_str().into(),entry.into()])).await?;
    let id = Uuid::new_v4().to_string();
    tx.execute_raw(sql("INSERT INTO identity_decision(id,source_episode_id,state,origin,reason,revision_id,predecessor)
        VALUES(?,?,'confirmed','manual',?,?,?)",[id.as_str().into(),source.into(),(if automatic{"provider_automatic"}else{"provider_review"}).into(),revision.into(),decision.into()])).await?;
    tx.execute_raw(sql(
        "INSERT INTO decision_part VALUES(?,1,?)",
        [id.as_str().into(), story.into()],
    ))
    .await?;
    let updated=tx.execute_raw(sql("UPDATE current_identity SET decision_id=?,last_confirmed_id=? WHERE source_episode_id=? AND decision_id=?",
        [id.as_str().into(),id.as_str().into(),source.into(),decision.into()])).await?;
    if updated.rows_affected() != 1 {
        return Err(stale());
    }
    Ok(id)
}

async fn apply(
    tx: &DatabaseTransaction,
    s: &Series,
    item: &Issue,
    action: &str,
    choice: &str,
) -> crate::api::Result<()> {
    let mut promoted = None;
    let mut previous = None;
    let mut selected = None;
    let source = item.subject.as_str();
    let ns = item.ns.as_str();
    let v = &item.view;
    match action {
        "accept" | "automatic" if v.accepted.is_none() && !v.dismissed => {
            let valid = valid_id(choice)
                || (ns == "imdb"
                    && choice.strip_prefix("tt").is_some_and(|n| {
                        (7..=12).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
                    }));
            if !valid
                || (!v.manual_series
                    && !v.choices.iter().any(|id| id == choice)
                    && !(action == "accept" && item.manual_record.as_deref() == Some(choice)))
            {
                return Err(stale());
            }
            if ns == "tvdb"
                && worker::saved_changes(tx).await?.resolve(
                    if source == "series" {
                        "series"
                    } else {
                        "episodes"
                    },
                    choice,
                ) != Ok(None)
            {
                return Err(Error(
                    "This identifier is retired or has conflicting replacements.",
                ));
            }
            if source != "series" {
                let e = s.items.get(source).ok_or_else(stale)?;
                // A provider ID cannot identify two different local stories.
                if tx.query_one_raw(sql(
                    "SELECT 1 FROM provider_review_event r WHERE r.namespace=? AND r.external_id=? AND r.subject<>? AND r.subject!='series'
                       AND r.id=(SELECT max(id) FROM provider_review_event x WHERE x.entry_id=r.entry_id AND x.subject=r.subject AND x.namespace=r.namespace)
                     UNION ALL SELECT 1 FROM plex_guid g JOIN provider_head h ON h.snapshot_id=g.snapshot_id
                       WHERE g.namespace=? AND g.external_id=? AND g.source_episode_id<>? LIMIT 1",
                    [ns.into(),choice.into(),source.into(),ns.into(),choice.into(),source.into()])).await?.is_some(){
                    return Err(Error("Another episode already claims this identifier. Check the edition."))
                }
                if e.blocked {
                    return Err(stale());
                }
                previous = Some(e.decision.as_str());
                if e.story.is_none() {
                    if v.manual_episode {
                        tx.execute_raw(sql("INSERT INTO provider_candidate(candidate_id,source_episode_id,decision_id)
                          VALUES(?,?,?) ON CONFLICT(source_episode_id,decision_id) DO NOTHING",
                          [Uuid::new_v4().to_string().into(),source.into(),e.decision.as_str().into()])).await?;
                    }
                    promoted =
                        Some(promote(tx, s, source, &e.decision, action == "automatic").await?);
                }
            }
            selected = Some(choice);
        }
        "undo" if v.accepted.is_some() => {
            let event = item.event.as_ref().ok_or_else(stale)?;
            if let (Some(id), Some(old)) = (&event.promoted, &event.previous) {
                let n=tx.execute_raw(sql("UPDATE current_identity SET decision_id=?,last_confirmed_id=NULL
                    WHERE source_episode_id=? AND (decision_id=? OR (decision_id=? AND last_confirmed_id=?))",[old.as_str().into(),source.into(),id.as_str().into(),old.as_str().into(),id.as_str().into()])).await?;
                if n.rows_affected() != 1 && !v.stale {
                    return Err(stale());
                }
            }
        }
        "dismiss" if !v.dismissed && v.accepted.is_none() => {}
        "restore" if v.dismissed => {}
        _ => return Err(stale()),
    }
    let inserted=tx.execute_raw(sql(
        "INSERT INTO provider_review_event(entry_id,snapshot_id,subject,namespace,issue,evidence,action,external_id,promoted,previous)
         SELECT entry_id,snapshot_id,?,?,?,?,?,?,?,? FROM provider_head WHERE snapshot_id=?",
        [source.into(),ns.into(),item.digest.as_str().into(),item.evidence.as_str().into(),action.into(),selected.into(),promoted.into(),previous.into(),s.snapshot.as_str().into()])).await?;
    if inserted.rows_affected() != 1 {
        return Err(stale());
    }
    if matches!(action, "accept" | "undo" | "automatic") {
        tx.execute_raw(sql("UPDATE classification_head SET status='Identity changed',checked_at=0 WHERE snapshot_id=?",[s.snapshot.as_str().into()])).await?;
    }
    Ok(())
}

pub async fn review_identity(
    state: &AppState,
    key: &str,
    token: &str,
    action: &str,
    choice: &str,
) -> crate::api::Result<String> {
    if action == "automatic" {
        return Err(stale());
    }
    let _gate = state
        .library_gate
        .try_lock()
        .map_err(|_| Error("Library busy. Try again."))?;
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let row=tx.query_one_raw(sql(
        "SELECT h.snapshot_id FROM plex_shows p JOIN source_entry e ON e.provider='plex' AND e.instance=p.machine
         AND e.library=p.section AND e.external_key=p.rating_key JOIN provider_head h ON h.entry_id=e.id WHERE p.rating_key=?",
        [key.into()])).await?.ok_or_else(stale)?;
    let snapshot: String = row.try_get_by_index(0)?;
    let series = Series::read(&tx, &snapshot).await?.ok_or_else(stale)?;
    let changes = worker::saved_changes(&tx).await?;
    let item = list(&tx, &series, &changes)
        .await?
        .into_iter()
        .find(|r| r.view.token == token)
        .ok_or_else(stale)?;
    apply(&tx, &series, &item, action, choice).await?;
    if item.subject == "series" && matches!(action, "accept" | "undo") {
        let entry: String = tx
            .query_one_raw(sql(
                "SELECT entry_id FROM provider_head WHERE snapshot_id=?",
                [snapshot.as_str().into()],
            ))
            .await?
            .ok_or_else(stale)?
            .try_get_by_index(0)?;
        revalidate(&tx, &entry, &snapshot).await?;
    }
    tx.commit().await?;
    Ok("Identity review saved locally. Existing Plex collections are unchanged.".into())
}

// The sync writer has already locked the library. A changed position or ID
// must suspend an accepted candidate until a person can review its evidence.
pub(super) async fn revalidate(
    tx: &DatabaseTransaction,
    entry: &str,
    snapshot: &str,
) -> Result<(), DbErr> {
    if tx
        .query_one_raw(sql(
            "SELECT 1 FROM provider_review_event WHERE entry_id=? AND promoted IS NOT NULL LIMIT 1",
            [entry.into()],
        ))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let Some(series) = Series::read(tx, snapshot).await? else {
        return Ok(());
    };
    for event in events(tx, snapshot).await? {
        if let (Some(id), Some(old)) = (event.promoted, event.previous) {
            // Temporary removal has no replacement evidence. Revalidate
            // the same story when it returns to the inventory.
            if series.items.contains_key(&event.subject)
                && event.evidence != guard(&series, &event.subject)
            {
                tx.execute_raw(sql(
                    "UPDATE current_identity SET decision_id=?,last_confirmed_id=decision_id
                   WHERE source_episode_id=? AND decision_id=?",
                    [old.into(), event.subject.into(), id.into()],
                ))
                .await?;
            }
        }
    }
    Ok(())
}

pub(super) async fn automatic(
    state: &AppState,
    snapshot: &str,
    refreshed: &BTreeSet<&str>,
) -> crate::api::Result<()> {
    let _gate = state.library_gate.lock().await;
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let Some(series) = Series::read(&tx, snapshot).await? else {
        return Ok(());
    };
    let changes = worker::saved_changes(&tx).await?;
    for item in list(&tx, &series, &changes).await? {
        if item.automatic && refreshed.contains(item.ns.as_str()) && item.view.choices.len() == 1 {
            apply(&tx, &series, &item, "automatic", &item.view.choices[0]).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
