//! Acknowledged notifications are committed hints to re-read library metadata.
//! Only the scanner can publish observations. A sender cannot declare a deletion.
use super::{
    paths,
    store::{now, sql},
    Root,
};
use crate::AppState;
use axum::{
    body::to_bytes,
    extract::Request,
    http::{header::AUTHORIZATION, HeaderMap, StatusCode as Code},
    routing::{post, MethodRouter},
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, TransactionTrait};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, time::Duration};
use subtle::ConstantTimeEq;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mapping {
    instance: String,
    prefix: String,
    #[serde(default)]
    relative: String,
}
impl Mapping {
    pub(super) fn valid(&self) -> bool {
        !self.instance.trim().is_empty()
            && self.instance.len() <= 128
            && paths::absolute(&self.prefix).is_some()
            && (self.relative.is_empty() || paths::segments(&self.relative, '/').is_some())
    }
}

pub(in crate::api) fn secret(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
pub(in crate::api) fn authorized(headers: &HeaderMap, key: &str) -> bool {
    let mut auth = headers.get_all(AUTHORIZATION).iter();
    auth.next()
        .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
        .is_some_and(|v| bool::from(v.ct_eq(key.as_bytes())))
        && auth.next().is_none()
}

#[derive(Clone, Copy)]
pub enum Source {
    Sonarr,
    Rescan,
}
impl Source {
    pub(in crate::api) fn configured(self, scanner: &super::Scanner) -> Option<String> {
        let roots = scanner.roots().ok()?;
        match self {
            Self::Sonarr if roots.iter().any(|r| !r.sonarr.is_empty()) => {
                secret("SONARR_WEBHOOK_TOKEN")
            }
            Self::Rescan if scanner.receives_notifications() => secret("SEITEN_RESCAN_TOKEN"),
            _ => None,
        }
    }
}

pub fn route(state: AppState, source: Source) -> MethodRouter<AppState> {
    let Some(key) = source.configured(&state.scanner) else {
        return post(|| async { Code::NOT_FOUND });
    };
    post(move |req: Request| {
        let allowed = authorized(req.headers(), &key);
        let state = state.clone();
        async move {
            if !allowed {
                return Code::UNAUTHORIZED;
            }
            let limit = match source {
                Source::Sonarr => 512 * 1024,
                Source::Rescan => 1024,
            };
            let Ok(data) = to_bytes(req.into_body(), limit).await else {
                return Code::PAYLOAD_TOO_LARGE;
            };
            match source {
                Source::Sonarr => sonarr(&state, &data).await,
                Source::Rescan => rescan(&state, &data).await,
            }
        }
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    event_type: String,
    instance_name: Option<String>,
    episode_file: Option<Imported>,
    episode_files: Option<Vec<Imported>>,
}
#[derive(Deserialize)]
struct Imported {
    id: i64,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RequestRoot {
    root: String,
    request_id: String,
}

struct Hint<'a> {
    root: &'a Root,
    directory: Option<String>,
    receipt: Option<String>,
}

fn receipt(data: impl serde::Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&data).expect("simple delivery fields"))
    )
}

pub(super) async fn sonarr(state: &AppState, data: &[u8]) -> Code {
    let Ok(event) = serde_json::from_slice::<Event>(data) else {
        return Code::BAD_REQUEST;
    };
    match event.event_type.as_str() {
        "Test" => return Code::OK,
        "Download" => {}
        _ => return Code::NO_CONTENT,
    }
    let files = match (event.episode_file, event.episode_files) {
        (Some(f), None) => vec![f],
        (None, Some(files)) if !files.is_empty() => files,
        _ => return Code::BAD_REQUEST,
    };
    if files.len() > 256 {
        return Code::PAYLOAD_TOO_LARGE;
    }
    let Some(instance) = event.instance_name else {
        return Code::BAD_REQUEST;
    };
    let Ok(roots) = state.scanner.roots() else {
        return Code::NOT_FOUND;
    };
    let mut hints = Vec::new();
    for f in files {
        if f.id <= 0 || f.path.len() > 4096 {
            return Code::UNPROCESSABLE_ENTITY;
        }
        let mapped = paths::translate(
            &f.path,
            roots.iter().flat_map(|r| {
                r.sonarr
                    .iter()
                    .filter(|m| m.instance == instance)
                    .map(|m| (r.id.as_str(), m.prefix.as_str(), m.relative.as_str()))
            }),
        );
        let Ok((id, bytes)) = mapped else {
            return Code::UNPROCESSABLE_ENTITY;
        };
        let Some(root) = roots.iter().find(|r| r.id == id) else {
            return Code::UNPROCESSABLE_ENTITY;
        };
        let Ok(path) = String::from_utf8(bytes) else {
            return Code::UNPROCESSABLE_ENTITY;
        };
        #[cfg(unix)]
        if !super::walk::allowed_video(root, &path) {
            return Code::UNPROCESSABLE_ENTITY;
        }
        let directory = path.rsplit_once('/').map_or("", |(d, _)| d);
        hints.push(Hint {
            root,
            directory: Some(directory.to_owned()),
            receipt: Some(receipt(("sonarr", &instance, &id, f.id, path))),
        });
    }
    submit(state, hints, false).await
}

pub(super) async fn rescan(state: &AppState, data: &[u8]) -> Code {
    let Ok(req) = serde_json::from_slice::<RequestRoot>(data) else {
        return Code::BAD_REQUEST;
    };
    if req.request_id.is_empty()
        || req.request_id.len() > 128
        || !req
            .request_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Code::BAD_REQUEST;
    }
    let Ok(roots) = state.scanner.roots() else {
        return Code::NOT_FOUND;
    };
    let Some(root) = roots
        .iter()
        .find(|r| r.id == req.root && r.on_library_change)
    else {
        return Code::UNPROCESSABLE_ENTITY;
    };
    submit(
        state,
        vec![Hint {
            root,
            directory: None,
            receipt: Some(receipt(("rescan", req.root, req.request_id))),
        }],
        false,
    )
    .await
}

pub(in crate::api) async fn tautulli(state: &AppState, plex: bool) -> Code {
    let roots = state.scanner.roots().unwrap_or_default();
    let hints = roots
        .iter()
        .filter(|r| r.on_library_change)
        .map(|root| Hint {
            root,
            directory: None,
            receipt: None,
        })
        .collect();
    submit(state, hints, plex).await
}

async fn submit(state: &AppState, hints: Vec<Hint<'_>>, plex: bool) -> Code {
    let Ok(_writer) = tokio::time::timeout(Duration::from_millis(500), state.writer.lock()).await
    else {
        return Code::SERVICE_UNAVAILABLE;
    };
    let Ok(tx) = state.db.begin().await else {
        return Code::SERVICE_UNAVAILABLE;
    };
    let status = queue(&tx, &hints, plex)
        .await
        .unwrap_or(Code::SERVICE_UNAVAILABLE);
    if status != Code::ACCEPTED {
        let _ = tx.rollback().await;
        return status;
    }
    if tx.commit().await.is_err() {
        return Code::SERVICE_UNAVAILABLE;
    }
    for hint in hints {
        hint.root.wake.notify_one();
    }
    status
}

async fn queue(tx: &DatabaseTransaction, hints: &[Hint<'_>], plex: bool) -> Result<Code, DbErr> {
    let at = now();
    let due = at + 3;
    tx.execute_raw(sql(
        "DELETE FROM media_delivery WHERE expires_at<=?",
        [at.into()],
    ))
    .await?;
    let mut roots = BTreeSet::new();
    for h in hints {
        let id = h.root.id.as_str();
        if roots.insert(id) {
            let Some(row) = tx
                .query_one_raw(sql(
                    "SELECT j.state,j.due_at FROM media_job j JOIN media_root r ON r.id=j.root_id
                WHERE r.id=? AND r.config_digest=?",
                    [id.into(), h.root.digest().into()],
                ))
                .await?
            else {
                return Ok(Code::CONFLICT);
            };
            let status: String = row.try_get("", "state")?;
            let retry: Option<i64> = row.try_get("", "due_at")?;
            if matches!(status.as_str(), "held" | "cancelled")
                || (matches!(status.as_str(), "failed" | "offline" | "partial") && retry.is_none())
            {
                // Tautulli can still refresh Plex when a root has been cancelled.
                if h.receipt.is_some() {
                    return Ok(Code::CONFLICT);
                }
                continue;
            }
        }
        if let Some(key) = &h.receipt {
            let inserted = tx
                .execute_raw(sql(
                    "INSERT INTO media_delivery VALUES(?,?) ON CONFLICT(digest) DO NOTHING",
                    [key.as_str().into(), (at + 86400).into()],
                ))
                .await?;
            if inserted.rows_affected() == 0 {
                continue;
            }
        }
        let scope = if h.directory.is_some() {
            "folder"
        } else {
            "full"
        };
        tx.execute_raw(sql(
            "INSERT INTO media_change(root_id,scope,directory,due_at) VALUES(?,?,?,?)
            ON CONFLICT(root_id,scope,directory) DO UPDATE SET
            again=CASE WHEN run_id IS NULL THEN again ELSE 1 END,
            attempts=CASE WHEN due_at IS NULL THEN 0 ELSE attempts END,
            error=CASE WHEN due_at IS NULL THEN NULL ELSE error END,
            due_at=CASE WHEN due_at IS NULL THEN excluded.due_at WHEN attempts>0 THEN due_at ELSE min(due_at,excluded.due_at) END",
            [
                id.into(),
                scope.into(),
                h.directory.as_deref().unwrap_or_default().into(),
                due.into(),
            ],
        ))
        .await?;
    }
    if tx.query_one_raw(sql("SELECT 1 FROM media_delivery LIMIT 1 OFFSET 8192",[])).await?.is_some()
        || tx.query_one_raw(sql("SELECT 1 FROM media_change WHERE scope='folder' GROUP BY root_id HAVING count(*)>128 LIMIT 1",[])).await?.is_some(){
        return Ok(Code::TOO_MANY_REQUESTS)
    }
    if plex {
        tx.execute_raw(sql("INSERT INTO media_signal(singleton,due_at) VALUES(1,?) ON CONFLICT(singleton) DO UPDATE SET
            due_at=CASE WHEN running=1 OR attempts>0 THEN excluded.due_at ELSE due_at END,
            running=0, attempts=0",[due.into()])).await?;
    }
    Ok(Code::ACCEPTED)
}
