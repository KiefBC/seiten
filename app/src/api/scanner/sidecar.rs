//! Match stable observations by directory and exact stem. Keep every plausible
//! candidate rather than choosing an encode or treating a filename as proof.
use super::store::sql;
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, FromQueryResult, Statement, Value,
};
use std::collections::HashMap;

#[derive(FromQueryResult)]
struct File {
    id: String,
    generation: i64,
    relative_path: Vec<u8>,
    kind: String,
}

// An unchanged v7 inventory might never trigger a presence transition.
// Derive candidates from its stored observations without touching storage.
pub(in crate::api) async fn backfill(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    for row in tx
        .query_all_raw(sql(
            "SELECT DISTINCT root_id FROM media_location
        WHERE presence='present' AND kind='subtitle'",
            [],
        ))
        .await?
    {
        reconcile(tx, &row.try_get::<String>("", "root_id")?).await?;
    }
    Ok(())
}

fn stem(path: &[u8]) -> &[u8] {
    path.iter()
        .rposition(|b| *b == b'.')
        .map_or(path, |i| &path[..i])
}

pub(super) async fn reconcile(tx: &DatabaseTransaction, root: &str) -> Result<(), DbErr> {
    tx.execute_raw(sql(
        "DELETE FROM sidecar_link WHERE video_id IN
        (SELECT id FROM media_location WHERE root_id=?)",
        [root.into()],
    ))
    .await?;
    let files = File::find_by_statement(sql(
        "SELECT id,generation,relative_path,kind FROM media_location
        WHERE root_id=? AND presence='present' AND EXISTS
        (SELECT 1 FROM media_location WHERE root_id=? AND presence='present' AND kind='subtitle')",
        [root.into(), root.into()],
    ))
    .all(tx)
    .await?;
    link(tx, &files).await
}

// A subtitle can drop several dot-separated tags. Cover all possible stems
// in that directory, including other encodes that affect ambiguity.
fn family(path: &[u8]) -> &[u8] {
    let start = path.iter().rposition(|b| *b == b'/').map_or(0, |i| i + 1);
    let end = path[start..]
        .iter()
        .position(|b| *b == b'.')
        .expect("media extension");
    &path[..start + end + 1]
}

pub(super) async fn refresh<'a>(
    tx: &DatabaseTransaction,
    root: &str,
    paths: impl Iterator<Item = &'a Vec<u8>>,
) -> Result<(), DbErr> {
    let mut families = paths.map(|path| family(path)).collect::<Vec<_>>();
    families.sort_unstable();
    families.dedup();
    for group in families.chunks(200) {
        let ranges = vec!["(?,?)"; group.len()].join(",");
        let values = group
            .iter()
            .flat_map(|prefix| {
                let mut end = prefix.to_vec();
                // '.' and '/' are adjacent bytes. The exclusive range works for
                // arbitrary filesystem bytes, including '%' and invalid UTF-8.
                *end.last_mut().unwrap() = b'/';
                [Value::from(prefix.to_vec()), end.into()]
            })
            .chain([root.into()]);
        let query=format!("WITH ranges(lo,hi) AS (VALUES {ranges})
            SELECT l.id,l.generation,l.relative_path,l.kind,l.presence FROM ranges
            CROSS JOIN media_location l WHERE l.root_id=? AND l.relative_path>=lo AND l.relative_path<hi
            AND instr(substr(l.relative_path,length(lo)+1),x'2f')=0");
        let rows = tx
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                query,
                values,
            ))
            .await?;
        let mut videos = vec![];
        let mut files = vec![];
        for row in rows {
            let file = File::from_query_result(&row, "")?;
            if file.kind == "video" {
                videos.push(Value::from(file.id.clone()));
            }
            if row.try_get::<String>("", "presence")? == "present" {
                files.push(file);
            }
        }
        for batch in videos.chunks(400) {
            let marks = vec!["?"; batch.len()].join(",");
            tx.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                format!("DELETE FROM sidecar_link WHERE video_id IN ({marks})"),
                batch.iter().cloned(),
            ))
            .await?;
        }
        link(tx, &files).await?;
    }
    Ok(())
}

async fn link(tx: &DatabaseTransaction, files: &[File]) -> Result<(), DbErr> {
    let mut videos = HashMap::<&[u8], Vec<&File>>::new();
    for video in files.iter().filter(|f| f.kind == "video") {
        videos
            .entry(stem(&video.relative_path))
            .or_default()
            .push(video);
    }
    let mut batch = Vec::new();
    for sub in files.iter().filter(|f| f.kind == "subtitle") {
        let mut name = stem(&sub.relative_path);
        let mut lang = None;
        let mut forced = None;
        let mut candidates = vec![];
        loop {
            if let Some(matches) = videos.get(name) {
                for video in matches {
                    candidates.push((video, lang.clone(), forced));
                }
            }
            let Some(pos) = name.iter().rposition(|b| *b == b'.') else {
                break;
            };
            let Ok(tag) = std::str::from_utf8(&name[pos + 1..]) else {
                break;
            };
            match tag.to_ascii_lowercase().as_str() {
                "forced" => forced = Some(true),
                "sdh" | "cc" | "default" | "signs" | "songs" => {}
                code if lang.is_none()
                    && (2..=3).contains(&code.len())
                    && code.bytes().all(|b| b.is_ascii_alphabetic()) =>
                {
                    lang = Some(code.to_owned())
                }
                _ => break,
            }
            name = &name[..pos];
        }
        let ambiguous = candidates.len() > 1;
        for (video, language, forced) in candidates {
            batch.extend::<[Value; 7]>([
                video.id.as_str().into(),
                video.generation.into(),
                sub.id.as_str().into(),
                sub.generation.into(),
                ambiguous.into(),
                language.into(),
                forced.into(),
            ]);
            if batch.len() == 700 {
                insert(tx, std::mem::take(&mut batch)).await?;
            }
        }
    }
    if !batch.is_empty() {
        insert(tx, batch).await?;
    }
    Ok(())
}

async fn insert(tx: &DatabaseTransaction, values: Vec<Value>) -> Result<(), DbErr> {
    let slots = vec!["(?,?,?,?,?,?,?)"; values.len() / 7].join(",");
    tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,format!(
        "INSERT INTO sidecar_link(video_id,video_generation,subtitle_id,subtitle_generation,ambiguous,language_hint,forced_hint) VALUES {slots}"
    ),values)).await?;
    Ok(())
}
