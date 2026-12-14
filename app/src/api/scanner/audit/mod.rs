//! Manual evidence snapshots. Episode identities and provider inventories stay read-only.
use super::{
    store::{now, sql},
    Root,
};
pub(in crate::api::scanner) use crate::Review;
use crate::{AppState, AuditFilter, AuditOption, AuditRow, LinkAction, MediaAudit};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, FromQueryResult, TransactionTrait};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

mod paths;
pub(in crate::api::scanner) mod provider;
mod report;
mod review;
pub(crate) mod unlisted;
pub(crate) use report::report;
pub(crate) use review::review;

type Result<T> = std::result::Result<T, DbErr>;
fn invalid() -> DbErr {
    DbErr::Custom("Media evidence changed or unavailable".into())
}
fn digest(data: impl Serialize) -> String {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &data).expect("serializable evidence");
    format!("{hash:x}", hash = hash.finalize())
}
fn scope(roots: &[Root]) -> String {
    digest(
        roots
            .iter()
            .map(|r| (&r.id, r.digest(), &r.plex))
            .collect::<Vec<_>>(),
    )
}

#[derive(FromQueryResult, Serialize)]
struct Location {
    id: String,
    generation: i64,
    size: i64,
    content: Option<String>,
    ready: bool,
    present: bool,
}
type Inventory = BTreeMap<(String, Vec<u8>), Location>;
async fn inventory(db: &impl ConnectionTrait, roots: &[Root]) -> Result<Inventory> {
    let mut items = BTreeMap::new();
    for root in roots {
        let rows = db
            .query_all_raw(sql(
                "SELECT l.id,l.relative_path,l.generation,f.size,l.presence='present' AS present,
            CASE WHEN h.state='conflict' THEN NULL ELSE c.content_id END AS content,
            j.state='idle' AND NOT EXISTS(SELECT 1 FROM media_change change
                WHERE change.root_id=r.id AND change.error='offline') AS ready FROM media_location l
            JOIN media_root r ON r.id=l.root_id JOIN media_job j ON j.root_id=r.id
            JOIN file_observation f ON f.location_id=l.id AND f.generation=l.generation
            LEFT JOIN observation_content c ON c.location_id=l.id AND c.generation=l.generation
            LEFT JOIN hash_job h ON h.location_id=l.id AND h.generation=l.generation
            WHERE l.kind='video' AND l.presence!='missing' AND r.id=? AND r.config_digest=?",
                [root.id.as_str().into(), root.digest().into()],
            ))
            .await?;
        for row in rows {
            items.insert(
                (root.id.clone(), row.try_get("", "relative_path")?),
                Location::from_query_result(&row, "")?,
            );
        }
    }
    Ok(items)
}

#[derive(FromQueryResult, Serialize)]
struct Source {
    id: String,
    revision: String,
    decision: Option<String>,
    state: Option<String>,
    title: String,
    series: String,
    edition_year: Option<i32>,
    season: Option<i32>,
    number: Option<i32>,
    tvdb: Option<String>,
    tmdb: Option<String>,
}
#[derive(Serialize)]
struct Episode {
    source: Source,
    stories: Vec<String>,
}
type Ledger = BTreeMap<[String; 4], Episode>;
async fn ledger(db: &impl ConnectionTrait, roots: &[Root]) -> Result<Ledger> {
    let mut items = Ledger::new();
    let rows=db.query_all_raw(sql("SELECT e.instance,e.library,e.external_key,s.source_key,s.id,s.revision_id AS revision,
        c.decision_id AS decision,d.state,s.title,e.title AS series,e.edition_year,CAST(p.season_key AS INTEGER) AS season,p.number,
        b.tvdb,b.tmdb,a.story_episode_id AS story
        FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
        LEFT JOIN current_identity c ON c.source_episode_id=s.id
        LEFT JOIN identity_decision d ON d.id=c.decision_id
        LEFT JOIN decision_part a ON a.decision_id=c.decision_id AND d.state='confirmed'
        LEFT JOIN episode_position p ON p.source_episode_id=s.id AND p.ordering='plex'
        LEFT JOIN episode_binding b ON b.source_episode_id=s.id AND b.active=1
        WHERE e.provider='plex' AND s.key_kind='rating_key' AND s.available=1
        ORDER BY s.id,a.sequence",[])).await?;
    for row in rows {
        let key: [String; 4] = [
            row.try_get("", "instance")?,
            row.try_get("", "library")?,
            row.try_get("", "external_key")?,
            row.try_get("", "source_key")?,
        ];
        if !roots
            .iter()
            .flat_map(|r| &r.plex)
            .any(|m| m.instance == key[0] && m.library == key[1])
        {
            continue;
        }
        let src = Source::from_query_result(&row, "")?;
        let ep = items.entry(key).or_insert_with(|| Episode {
            source: src,
            stories: vec![],
        });
        if let Some(story) = row.try_get::<Option<String>>("", "story")? {
            if ep.stories.contains(&story) {
                ep.source.state = Some("conflict".into())
            } else {
                ep.stories.push(story);
            }
        }
    }
    Ok(items)
}

fn basis(files: &Inventory, episodes: &Ledger) -> String {
    digest((
        files.iter().collect::<Vec<_>>(),
        episodes.iter().collect::<Vec<_>>(),
    ))
}

#[derive(Serialize)]
struct Binding {
    scope: [String; 4],
    version: Option<String>,
    part: Option<String>,
    number: i64,
    count: i64,
    size: Option<i64>,
    location: Option<String>,
    generation: Option<i64>,
    source: Option<String>,
    revision: Option<String>,
    decision: Option<String>,
    issue: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<&'static str>,
    manifest: String,
    content: Option<String>,
    stories: Vec<String>,
    edition: Option<String>,
    group: Option<String>,
}

fn bind(part: provider::Part, paths: &paths::Matcher<'_>, episodes: &Ledger) -> Binding {
    let matched = paths.resolve(&part);
    let file = matched.as_ref().ok().map(|m| m.file);
    let ep = episodes.get(&part.scope);
    let src = ep.map(|ep| &ep.source);
    let issue = match (&part.location, &matched, ep) {
        (Err(reason), _, _) => *reason,
        _ if part.version.is_none() || part.key.is_none() || part.size.is_none() => "unsupported",
        (_, Err(reason), _) => *reason,
        (_, Ok(m), _) if Some(m.file.size) != part.size => "mismatch",
        (_, Ok(m), _) if !m.file.ready || m.file.content.is_none() => "unverified",
        (_, _, None) => "ambiguous",
        (_, _, Some(ep)) => {
            let s = &ep.source;
            let ids = [("tvdb://", &s.tvdb), ("tmdb://", &s.tmdb)];
            if s.state.as_deref() == Some("conflict")
                || part.series != s.series
                || s.edition_year.zip(part.year).is_some_and(|(a, b)| a != b)
                || part.title != s.title
                || part.position != (s.season, s.number)
                || ids.iter().any(|(prefix, id)| {
                    id.as_ref().is_some_and(|id| {
                        if *prefix == "tvdb://"
                            && part.reviewed_tvdb.is_some_and(|v| v.to_string() == *id)
                        {
                            return false;
                        }
                        let mut claims = part.guids.iter().filter_map(|g| g.strip_prefix(prefix));
                        claims.next() != Some(id.as_str()) || claims.next().is_some()
                    })
                })
            {
                "conflict"
            } else if s.season.is_none()
                || s.number.is_none()
                || ep.stories.is_empty()
                || s.state.as_deref() != Some("confirmed")
            {
                "ambiguous"
            } else {
                ""
            }
        }
    };
    Binding {
        scope: part.scope,
        version: part.version,
        part: part.key,
        number: part.number,
        count: part.count,
        size: part.size,
        location: file.map(|f| f.id.clone()),
        generation: file.map(|f| f.generation),
        source: src.map(|s| s.id.clone()),
        revision: src.map(|s| s.revision.clone()),
        decision: src.and_then(|s| s.decision.clone()),
        issue,
        origin: matched.ok().and_then(|m| m.origin),
        manifest: String::new(),
        content: file.and_then(|f| f.content.clone()),
        stories: ep.map(|ep| ep.stories.clone()).unwrap_or_default(),
        edition: part.edition,
        group: part.group,
    }
}

pub(crate) async fn refresh(state: &AppState) -> Result<()> {
    let _single = state.auditing.try_lock().map_err(|_| invalid())?;
    let roots = state.scanner.roots().map_err(|_| invalid())?;
    if roots.iter().all(|r| r.plex.is_empty()) {
        return Ok(());
    }
    // Never hold an application writer or SQLite snapshot across Plex requests.
    let tx = state.db.begin().await?;
    let before = basis(&inventory(&tx, roots).await?, &ledger(&tx, roots).await?);
    tx.commit().await?;
    match provider::fetch(state, roots).await {
        Ok(parts) => save(state, parts, Some(before)).await,
        Err(()) => {
            outage(state).await?;
            Err(invalid())
        }
    }
}

pub(in crate::api::scanner) async fn outage(state: &AppState) -> Result<()> {
    let _guard = state.writer.lock().await;
    state
        .db
        .execute_unprepared("UPDATE media_audit SET unavailable=1 WHERE current_slot=1")
        .await?;
    Ok(())
}
#[cfg(test)]
pub(in crate::api::scanner) async fn publish(
    state: &AppState,
    parts: Vec<provider::Part>,
) -> Result<()> {
    save(state, parts, None).await
}
async fn save(state: &AppState, parts: Vec<provider::Part>, before: Option<String>) -> Result<()> {
    let roots = state.scanner.roots().map_err(|_| invalid())?;
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let files = inventory(&tx, roots).await?;
    let episodes = ledger(&tx, roots).await?;
    if before.is_some_and(|s| s != basis(&files, &episodes)) {
        return Err(invalid());
    }
    let paths = paths::Matcher::new(&files, &parts);
    let candidates = unlisted::compare(roots, &files, &parts, &paths);
    let mut refs = parts
        .into_iter()
        .map(|p| bind(p, &paths, &episodes))
        .collect::<Vec<_>>();
    refs.sort_by(|a, b| (&a.scope, &a.version, a.number).cmp(&(&b.scope, &b.version, b.number)));
    // A version ID can be reused when an import replaces only some parts.
    // A review belongs to one ordered set of bytes, even across audit runs.
    for version in refs.chunk_by_mut(|a, b| a.scope == b.scope && a.version == b.version) {
        let mut keys = HashSet::new();
        let malformed = version.iter().enumerate().any(|(i, r)| {
            r.count != version.len() as i64
                || r.number != i as i64 + 1
                || r.part.as_ref().is_some_and(|id| !keys.insert(id))
        });
        let manifest = digest((
            &version[0].scope,
            &version[0].version,
            version
                .iter()
                .map(|r| (&r.part, r.number, r.size, &r.content, &r.edition, &r.group))
                .collect::<Vec<_>>(),
        ));
        for r in version {
            if malformed && r.issue.is_empty() {
                r.issue = "ambiguous";
            }
            r.manifest = manifest.clone();
        }
    }
    let config = scope(roots);
    let revision = digest((&config, &refs));
    tx.execute_unprepared("UPDATE media_audit SET current_slot=NULL WHERE current_slot=1")
        .await?;
    let inserted = tx
        .execute_raw(sql(
            "INSERT INTO media_audit VALUES(?,?,?,0,1) ON CONFLICT(revision) DO NOTHING",
            [revision.as_str().into(), config.into(), now().into()],
        ))
        .await?;
    if inserted.rows_affected() == 0 {
        tx.execute_raw(sql(
            "UPDATE media_audit SET current_slot=1,unavailable=0,checked_at=? WHERE revision=?",
            [now().into(), revision.as_str().into()],
        ))
        .await?;
    } else {
        persist(&tx, &revision, refs).await?;
    }
    candidates.save(&tx, &revision).await?;
    tx.commit().await
}

async fn persist(tx: &DatabaseTransaction, revision: &str, refs: Vec<Binding>) -> Result<()> {
    use crate::api::identity::insert;
    let mut bindings = vec![];
    let mut claims = vec![];
    for (i, b) in refs.into_iter().enumerate() {
        let ordinal = i as i64;
        let [instance, library, show, item] = b.scope;
        bindings.push([
            revision.into(),
            ordinal.into(),
            "plex".into(),
            instance.into(),
            library.into(),
            show.into(),
            item.into(),
            b.version.into(),
            b.part.into(),
            b.number.into(),
            b.count.into(),
            b.size.into(),
            b.location.into(),
            b.generation.into(),
            b.source.into(),
            b.revision.into(),
            b.decision.into(),
            b.issue.into(),
            b.manifest.into(),
        ]);
        let role = if !b.issue.is_empty() {
            "unknown"
        } else if b.count == 1 {
            "whole"
        } else {
            "partial"
        };
        for n in 0..b.stories.len().max(1) {
            claims.push([
                revision.into(),
                ordinal.into(),
                (n as i64 + 1).into(),
                b.stories.get(n).cloned().into(),
                role.into(),
                b.edition.clone().into(),
                b.group.clone().into(),
                b.origin.unwrap_or("plex").into(),
                "reported".into(),
            ]);
        }
    }
    insert(tx, "media_source_ref", bindings, "").await?;
    insert(tx, "media_claim", claims, "").await?;
    tx.execute_raw(sql(
        "INSERT INTO media_source_anchor(content_id,source_episode_id,decision_id)
        SELECT o.content_id,r.source_episode_id,r.decision_id FROM media_source_ref r
        JOIN observation_content o ON o.location_id=r.location_id AND o.generation=r.generation
        WHERE r.revision=? AND r.issue='' ON CONFLICT(content_id,source_episode_id) DO NOTHING",
        [revision.into()],
    ))
    .await?;
    Ok(())
}
