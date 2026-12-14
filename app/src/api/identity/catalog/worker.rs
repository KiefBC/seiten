use super::*;
use crate::AppState;
use chrono::Utc;
use sea_orm::TransactionTrait;
use std::time::Duration;

pub(in crate::api) fn schedule(state: AppState) {
    if ![
        Provider::Maze,
        Provider::Tvdb,
        Provider::Tmdb,
        Provider::FillerLists,
    ]
    .into_iter()
    .any(Provider::enabled)
    {
        return;
    }
    tokio::spawn(async move {
        let mut guard = state.provider_gate.lock().await;
        let mut api = remote::Http {
            client: &state.http,
            tvdb_token: None,
            next: std::mem::take(&mut *guard),
            paused: Default::default(),
        };
        if [Provider::Maze, Provider::Tvdb, Provider::Tmdb]
            .into_iter()
            .any(Provider::enabled)
            && run(&state, &mut api, Provider::enabled).await.is_err()
        {
            eprintln!("Identity preview incomplete. Saved decisions unchanged.")
        }
        if Provider::FillerLists.enabled()
            && filler::run(&state, &mut api, Provider::Maze.enabled())
                .await
                .is_err()
        {
            eprintln!("Classification preview incomplete. Saved labels unchanged.")
        }
        *guard = api.next;
    });
}

async fn refresh_changes(state: &AppState, api: &mut impl Transport) -> Result<Changes, DbErr> {
    let now = Utc::now().timestamp();
    let last = state
        .db
        .query_one_raw(sql(
            "SELECT checked_at FROM provider_cursor WHERE namespace='tvdb'",
            [],
        ))
        .await?
        .map(|r| r.try_get_by_index::<i64>(0))
        .transpose()?
        .unwrap_or(0);
    if now - last >= 3600 {
        let since = if last == 0 {
            now - 86400
        } else {
            (last - 300).max(now - 89 * 86400)
        };
        if let Ok(rows) = remote::updates(api, since).await {
            let rows = relevant(&state.db, rows).await?;
            let _writer = state.writer.lock().await;
            let tx = state.db.begin().await?;
            let values = rows
                .into_iter()
                .map(|e| {
                    [
                        "tvdb".into(),
                        e.kind.into(),
                        e.from.into(),
                        e.time.into(),
                        e.to.into(),
                    ]
                })
                .collect();
            super::super::insert(
                &tx,
                "provider_change(namespace,kind,external_id,changed_at,replacement)",
                values,
                "ON CONFLICT DO NOTHING",
            )
            .await?;
            tx.execute_raw(sql(
                "INSERT INTO provider_cursor VALUES('tvdb',?) ON CONFLICT(namespace) DO UPDATE SET checked_at=excluded.checked_at",
                [now.into()],
            )).await?;
            tx.commit().await?;
        }
    }
    saved_changes(&state.db).await
}

pub(super) async fn saved_changes(db: &impl ConnectionTrait) -> Result<Changes, DbErr> {
    let mut changes = Changes::default();
    let rows = db
        .query_all_raw(sql(
            "SELECT kind,external_id,replacement FROM provider_change WHERE namespace='tvdb'",
            [],
        ))
        .await?;
    for r in rows {
        // Conflicting targets are retained and held by resolve() for this ID.
        let _ = changes.add(
            &r.try_get_by_index::<String>(0)?,
            &r.try_get_by_index::<String>(1)?,
            r.try_get_by_index::<Option<String>>(2)?.as_deref(),
        );
    }
    Ok(changes)
}

// Keep only changes that can affect a local public ID, including transitive
// merge targets. The update feed also contains unrelated libraries.
async fn relevant(
    db: &impl ConnectionTrait,
    rows: Vec<remote::Event>,
) -> Result<Vec<remote::Event>, DbErr> {
    let known=db.query_all_raw(sql(
        "SELECT CASE WHEN source_episode_id IS NULL THEN 'series' ELSE 'episodes' END,external_id
             FROM plex_guid WHERE namespace='tvdb'
         UNION SELECT kind,replacement FROM provider_change WHERE namespace='tvdb' AND replacement IS NOT NULL
         UNION SELECT CASE WHEN subject='series' THEN 'series' ELSE 'episodes' END, external_id FROM provider_review_event WHERE namespace='tvdb' AND external_id IS NOT NULL
         UNION SELECT 'episodes',tvdb FROM episode_binding
         UNION SELECT 'series',CAST(j.value AS TEXT) FROM legacy_record r
             JOIN legacy_episode a ON a.tvdb=r.tvdb JOIN json_each(r.filename,'$.aliases') j WHERE r.filename IS NOT NULL",
        [],
    )).await?;
    let mut pending = Vec::new();
    for r in known {
        pending.push((
            r.try_get_by_index::<String>(0)?,
            r.try_get_by_index::<String>(1)?,
        ));
    }
    let mut events = BTreeMap::new();
    for e in rows {
        events
            .entry((e.kind.clone(), e.from.clone()))
            .or_insert_with(Vec::new)
            .push(e);
    }
    let mut result = vec![];
    while let Some(key) = pending.pop() {
        if let Some(group) = events.remove(&key) {
            for e in group {
                if let Some(to) = &e.to {
                    pending.push((e.kind.clone(), to.clone()))
                }
                result.push(e);
            }
        }
    }
    Ok(result)
}

pub(super) async fn run(
    state: &AppState,
    api: &mut impl Transport,
    enabled: fn(Provider) -> bool,
) -> Result<(), DbErr> {
    let changes = if enabled(Provider::Tvdb) {
        refresh_changes(state, api).await?
    } else {
        Changes::default()
    };
    let snapshots=state.db.query_all_raw(sql(
        "SELECT h.snapshot_id FROM provider_head h JOIN source_entry e ON e.id=h.entry_id
         JOIN plex_shows p ON p.machine=e.instance AND p.section=e.library AND p.rating_key=e.external_key ORDER BY e.id",
        [],
    )).await?;
    for r in snapshots {
        let id: String = r.try_get_by_index(0)?;
        let tx = state.db.begin().await?;
        let series = Series::read(&tx, &id).await?;
        tx.commit().await?;
        let Some(series) = series else { continue };
        let mut refreshed = BTreeSet::new();
        for provider in [Provider::Tvdb, Provider::Maze, Provider::Tmdb] {
            if !enabled(provider) {
                continue;
            }
            if state.db.query_one_raw(sql(
                "SELECT 1 FROM provider_check c WHERE snapshot_id=? AND provider=? AND checked_at>?
                 AND NOT EXISTS(SELECT 1 FROM provider_review_event ev WHERE ev.snapshot_id=c.snapshot_id
                    AND ev.action IN ('accept','automatic','undo') AND unixepoch(ev.decided_at)>=c.checked_at) LIMIT 1",
                [id.as_str().into(),
                   provider.name().into(),
                   (Utc::now().timestamp()-3600).into(),],
            )).await?.is_some(){continue}
            let output = tokio::time::timeout(
                Duration::from_secs(90),
                remote::lookup(api, provider, &series, &changes),
            )
            .await
            .unwrap_or(Err(Failure::Offline))
            .map(|list| series.compare(provider, &list, &changes));
            if output.is_ok() {
                refreshed.insert(provider.name());
            }
            publish(state, &series, provider, output).await?;
        }
        if std::env::var("SEITEN_AUTO_IDENTITY").as_deref() == Ok("1")
            && !refreshed.is_empty()
            && review::automatic(state, &id, &refreshed).await.is_err()
        {
            eprintln!("Could not confirm provider candidates. Saved identities unchanged.")
        }
    }
    Ok(())
}

pub(super) async fn publish(
    state: &AppState,
    series: &Series,
    provider: Provider,
    result: Result<Report, Failure>,
) -> Result<(), DbErr> {
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let Some(current) = Series::read(&tx, &series.snapshot).await? else {
        return Ok(());
    };
    if current.selected != series.selected
        || current.items.len() != series.items.len()
        || current.year != series.year
        || series.items.iter().any(|(id, i)| {
            current.items.get(id).is_none_or(|j| {
                i.decision != j.decision || i.blocked != j.blocked || i.selected != j.selected
            })
        })
    {
        return Ok(());
    }
    let (status, note, key, refs) = match result {
        Ok(r) => ("complete", r.note, Some(r.series), r.references),
        Err(f) => ("unavailable", f.label().to_owned(), None, vec![]),
    };
    let digest = fingerprint(&(status, &note, &key, &refs));
    let check = Uuid::new_v4().to_string();
    let row=tx.query_one_raw(sql(
        "INSERT INTO provider_check(id,snapshot_id,provider,checked_at,status,digest,series_id,ordering,note)
         VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(snapshot_id,provider,digest) DO UPDATE SET checked_at=excluded.checked_at RETURNING id",
        [check.as_str().into(),
           series.snapshot.as_str().into(),
           provider.name().into(),
           Utc::now().timestamp().into(),
           status.into(),
           digest.into(),
           key.into(),
           provider.order().into(),
           note.into(),],
    )).await?.ok_or_else(invalid)?;
    if row.try_get_by_index::<String>(0)? == check {
        let candidates = refs
            .iter()
            .filter(|r| {
                r.story.is_none()
                    && matches!(
                        r.basis.as_str(),
                        "identifier and position"
                            | "title and position"
                            | "identifier, title, date and position"
                    )
            })
            .map(|r| {
                [
                    Uuid::new_v4().to_string().into(),
                    r.source.as_str().into(),
                    r.decision.as_str().into(),
                ]
            })
            .collect();
        super::super::insert(
            &tx,
            "provider_candidate(candidate_id,source_episode_id,decision_id)",
            candidates,
            "ON CONFLICT(source_episode_id,decision_id) DO NOTHING",
        )
        .await?;
        let rows = refs
            .into_iter()
            .map(|r| {
                [
                    check.as_str().into(),
                    r.source.into(),
                    r.decision.into(),
                    r.story.into(),
                    r.external.into(),
                    r.position.map(|p| p.0).into(),
                    r.position.map(|p| p.1).into(),
                    r.basis.into(),
                ]
            })
            .collect();
        super::super::insert(
            &tx,
            "provider_reference(check_id,source_episode_id,decision_id,story_episode_id,
                 external_id,season,number,basis)",
            rows,
            "",
        )
        .await?;
    }
    tx.commit().await
}
