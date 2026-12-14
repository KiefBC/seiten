//! Tautulli sends a wake-up only. Ignore paths, root selectors and hash requests.
use super::{discovery, library, plex::Plex, scanner::changes};
use crate::AppState;
use axum::{
    http::{HeaderMap, StatusCode},
    routing::{post, MethodRouter},
};
use sea_orm::{ConnectionTrait, DbBackend, DbErr, Statement};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

pub(super) fn token() -> Option<String> {
    changes::secret("TAUTULLI_WEBHOOK_TOKEN")
}

pub fn route(state: AppState) -> MethodRouter<AppState> {
    let Some(secret) = token().filter(|_| state.settings.webhook_enabled) else {
        return post(|| async { StatusCode::NOT_FOUND });
    };
    let wake = Arc::new(Notify::new());
    let plex = state.settings.plex_configured;
    if plex {
        tokio::spawn(worker(state.clone(), wake.clone()));
    }
    post(move |headers: HeaderMap| {
        let allowed = changes::authorized(&headers, &secret);
        let state = state.clone();
        let wake = wake.clone();
        async move {
            if !allowed {
                return StatusCode::UNAUTHORIZED;
            }
            let status = changes::tautulli(&state, plex).await;
            if plex && status == StatusCode::ACCEPTED {
                wake.notify_one();
            }
            status
        }
    })
}

async fn worker(state: AppState, wake: Arc<Notify>) {
    loop {
        match refresh(&state).await {
            Ok(None) => wake.notified().await,
            Ok(Some(0)) => continue,
            result => tokio::select! {
                _=wake.notified()=>{},
                _=tokio::time::sleep(Duration::from_secs(result.ok().flatten().unwrap_or(30)))=>{}
            },
        }
    }
}

async fn refresh(state: &AppState) -> Result<Option<u64>, DbErr> {
    let Some(signal) = state
        .db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT due_at,attempts FROM media_signal WHERE singleton=1",
        ))
        .await?
    else {
        return Ok(None);
    };
    let due: i64 = signal.try_get_by_index(0)?;
    let delay = due.saturating_sub(chrono::Utc::now().timestamp());
    if delay > 0 {
        return Ok(Some(delay.min(3600) as u64));
    }
    let permit = state.library_gate.lock().await;
    let Ok(plex) = Plex::configured(&state.http) else {
        return Ok(Some(60));
    };
    {
        let _writer = state.writer.lock().await;
        state
            .db
            .execute_unprepared("UPDATE media_signal SET running=1 WHERE singleton=1")
            .await?;
    }
    library::begin_sync(state).await;
    let success = library::run_sync(state.clone(), plex).await;
    // A crash replays this signal. A newer delivery clears running while
    // network work is in progress and must survive this completion.
    let writer = state.writer.lock().await;
    let attempts: i64 = signal.try_get_by_index(1)?;
    if success || attempts >= 8 {
        state
            .db
            .execute_unprepared("DELETE FROM media_signal WHERE singleton=1 AND running=1")
            .await?;
    } else {
        let retry = chrono::Utc::now().timestamp() + (30_i64 << attempts).min(3600);
        state
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE media_signal SET due_at=?, running=0, attempts=attempts+1 WHERE singleton=1 AND running=1",
                [retry.into()],
            ))
            .await?;
    }
    drop(writer);
    drop(permit);
    if success {
        discovery::refresh_home(state).await;
    }
    Ok(Some(0))
}
