//! A dedicated Recently Added endpoint. Plex remains the source of truth,
//! so notification payloads never need to contain library or viewing data.
use axum::{
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    routing::{post, MethodRouter},
};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::sync::mpsc::{self, error::TrySendError};

use super::{discovery, library, plex::Plex};
use crate::AppState;

pub(super) fn token() -> Option<String> {
    std::env::var("TAUTULLI_WEBHOOK_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub fn route(state: AppState) -> MethodRouter<AppState> {
    let Some(secret) = token().filter(|_| state.settings.plex_configured) else {
        return post(|| async { StatusCode::NOT_FOUND });
    };
    let (sender, mut pending) = mpsc::channel(1);
    tokio::spawn(async move {
        while pending.recv().await.is_some() {
            // Group episode bursts and keep one follow-up if more arrive mid-sync.
            tokio::time::sleep(Duration::from_secs(3)).await;
            let permit = state.writer.lock().await;
            let _ = pending.try_recv();
            let Ok(plex) = Plex::configured(&state.http) else {
                continue;
            };
            library::begin_sync(&state).await;
            let success = library::run_sync(state.clone(), plex).await;
            drop(permit);
            if success {
                discovery::refresh_home(&state).await;
            }
        }
    });
    post(move |headers: HeaderMap| {
        let status = enqueue(&headers, &secret, &sender);
        async move { status }
    })
}

fn enqueue(headers: &HeaderMap, secret: &str, sender: &mpsc::Sender<()>) -> StatusCode {
    let authorized = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
        .is_some_and(|v| bool::from(v.ct_eq(secret.as_bytes())));
    if !authorized {
        return StatusCode::UNAUTHORIZED;
    }
    match sender.try_send(()) {
        Ok(()) | Err(TrySendError::Full(())) => StatusCode::ACCEPTED,
        Err(TrySendError::Closed(())) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_authorized_requests_queue_one_pending_sync() {
        let (sender, mut pending) = mpsc::channel(1);
        let mut headers = HeaderMap::new();
        let send = |h: &HeaderMap| enqueue(h, "example", &sender);
        assert_eq!(send(&headers), StatusCode::UNAUTHORIZED);
        headers.insert(AUTHORIZATION, "Bearer invalid".parse().unwrap());
        assert_eq!(send(&headers), StatusCode::UNAUTHORIZED);
        assert!(pending.try_recv().is_err());
        headers.insert(AUTHORIZATION, "Bearer example".parse().unwrap());
        assert_eq!(send(&headers), StatusCode::ACCEPTED);
        assert_eq!(send(&headers), StatusCode::ACCEPTED);
        assert!(pending.try_recv().is_ok());
        assert!(pending.try_recv().is_err());
        drop(pending);
        assert_eq!(send(&headers), StatusCode::SERVICE_UNAVAILABLE);
    }
}
