//! Only the running scanner can publish locations for its root. Compare its
//! completed stage before taking the writer, then fence publication by run ID.
//! Keep a bounded list of exceptional paths. Large changes use set operations.
use super::*;
use crate::api::scanner::sidecar;

const LIMIT: usize = 4096;
const BATCH: usize = 400;

pub(super) struct Delta {
    absent: Vec<Vec<u8>>,
    paths: Option<Vec<Vec<u8>>>,
}

impl Delta {
    pub(super) async fn prepare(
        state: &AppState,
        root: &Root,
        run: &str,
        scoped: bool,
    ) -> Result<Option<Self>> {
        let db = &state.db;
        let id = root.id.as_str();
        let mut absent = Vec::new();
        if !scoped {
            let total: i64 = row(
                db,
                sql(
                    "SELECT count(*) FROM media_location
                WHERE root_id=? AND presence!='missing'",
                    [id.into()],
                ),
            )
            .await?
            .try_get_by_index(0)?;
            if total > 0 {
                let threshold = total.min(((total + 9) / 10).clamp(3, 100));
                let missing=db.query_all_raw(sql("SELECT l.relative_path FROM media_location l
                    WHERE l.root_id=? AND l.presence!='missing' AND NOT EXISTS
                    (SELECT 1 FROM scan_stage s WHERE s.run_id=? AND s.relative_path=l.relative_path)
                    LIMIT ?",[id.into(),run.into(),threshold.into()])).await?;
                if missing.len() as i64 >= threshold {
                    return Ok(None);
                }
                for entry in missing {
                    absent.push(entry.try_get_by_index(0)?);
                }
            }
        }
        // Pending observations need the quiet-period check even if unchanged.
        // Enabling probes on a previously scanned root also needs a first job.
        let rows=db.query_all_raw(sql("SELECT s.relative_path FROM scan_stage s
            LEFT JOIN media_location l ON l.root_id=? AND l.relative_path=s.relative_path
            LEFT JOIN file_observation f ON f.location_id=l.id AND f.generation=l.generation
            WHERE s.run_id=? AND (f.location_id IS NULL OR l.presence!='present'
            OR f.size<>s.size OR f.file_key<>s.file_key OR f.modified_ns<>s.modified_ns OR f.changed_ns<>s.changed_ns
            OR (? AND l.kind='video' AND NOT EXISTS (SELECT 1 FROM media_probe p
                WHERE p.location_id=l.id AND p.generation=l.generation AND p.profile=?))) LIMIT ?",
            [id.into(),run.into(),root.probe.into(),PROFILE.into(),((LIMIT+1) as i64).into()])).await?;
        let paths = if rows.len() > LIMIT {
            None
        } else {
            Some(
                rows.iter()
                    .map(|r| r.try_get_by_index(0))
                    .collect::<Result<_>>()?,
            )
        };
        Ok(Some(Self { absent, paths }))
    }

    pub(super) async fn publish(
        &self,
        tx: &DatabaseTransaction,
        root: &Root,
        run: &str,
        at: i64,
    ) -> Result<()> {
        let id = root.id.as_str();
        if !self.absent.is_empty() {
            let marks = placeholders(self.absent.len());
            tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
                format!("UPDATE media_location SET
                presence=CASE WHEN absent_since<=? THEN 'missing' ELSE 'suspect' END,
                absent_since=coalesce(absent_since,?) WHERE root_id=? AND relative_path IN ({marks})"),
                [Value::from(at-3600),at.into(),id.into()].into_iter().chain(self.absent.iter().cloned().map(Value::from)))).await?;
        }
        let mut refresh = !self.absent.is_empty();
        if refresh {
            retire(tx, id, Some(&self.absent)).await?;
        }
        if let Some(paths) = &self.paths {
            for batch in paths.chunks(BATCH) {
                refresh |= apply(tx, root, run, at, Some(batch)).await?;
            }
        } else {
            refresh |= apply(tx, root, run, at, None).await?;
        }
        if refresh {
            match &self.paths {
                Some(paths) => sidecar::refresh(tx, id, paths.iter().chain(&self.absent)).await?,
                None => sidecar::reconcile(tx, id).await?,
            }
        }
        Ok(())
    }
}

// Changed locations are pending and absent ones are suspect or missing.
// Invalidate only those locations. Never erase completed probes or conflicts.
async fn retire(tx: &DatabaseTransaction, id: &str, paths: Option<&[Vec<u8>]>) -> Result<()> {
    let filter = path_filter(paths);
    for delete in [
        "DELETE FROM hash_job WHERE state!='conflict'",
        "DELETE FROM media_probe WHERE status='queued'",
    ] {
        let values = std::iter::once(Value::from(id))
            .chain(paths.unwrap_or_default().iter().cloned().map(Value::from));
        tx.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!(
                "{delete} AND location_id IN (SELECT id FROM media_location
             WHERE root_id=? AND presence!='present'{filter})"
            ),
            values,
        ))
        .await?;
    }
    Ok(())
}

fn path_filter(paths: Option<&[Vec<u8>]>) -> String {
    paths
        .map(|p| format!(" AND relative_path IN ({})", placeholders(p.len())))
        .unwrap_or_default()
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

async fn apply(
    tx: &DatabaseTransaction,
    root: &Root,
    run: &str,
    at: i64,
    paths: Option<&[Vec<u8>]>,
) -> Result<bool> {
    let id = root.id.as_str();
    let filter = path_filter(paths);
    let stage = |query: &str, args: Vec<Value>| {
        let values = std::iter::once(Value::from(run))
            .chain(paths.unwrap_or_default().iter().cloned().map(Value::from))
            .chain(args);
        Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("WITH staged AS (SELECT * FROM scan_stage WHERE run_id=?{filter}) {query}"),
            values,
        )
    };
    let changed = tx
        .execute_raw(stage(
            "UPDATE media_location SET generation=generation+1,presence='pending',absent_since=NULL
        WHERE id IN (SELECT l.id FROM staged s JOIN media_location l
            ON l.root_id=? AND l.relative_path=s.relative_path
            JOIN file_observation f ON f.location_id=l.id AND f.generation=l.generation
            WHERE l.absent_since IS NOT NULL OR f.size<>s.size OR f.file_key<>s.file_key
                OR f.modified_ns<>s.modified_ns OR f.changed_ns<>s.changed_ns)",
            vec![id.into()],
        ))
        .await?;
    let added=tx.execute_raw(stage("INSERT INTO media_location(id,root_id,relative_path,kind,generation,presence)
        SELECT s.location_id,?,s.relative_path,s.kind,1,'pending' FROM staged s
        WHERE NOT EXISTS(SELECT 1 FROM media_location l WHERE l.root_id=? AND l.relative_path=s.relative_path)",
        vec![id.into(),id.into()])).await?;
    if added.rows_affected() + changed.rows_affected() > 0 {
        tx.execute_raw(stage("INSERT INTO file_observation(location_id,generation,run_id,observed_at,size,file_key,modified_ns,changed_ns)
            SELECT l.id,l.generation,s.run_id,?,s.size,s.file_key,s.modified_ns,s.changed_ns
            FROM staged s CROSS JOIN media_location l WHERE l.root_id=? AND l.relative_path=s.relative_path
            AND NOT EXISTS(SELECT 1 FROM file_observation f WHERE f.location_id=l.id AND f.generation=l.generation)",
            vec![at.into(),id.into()])).await?;
    }
    if changed.rows_affected() > 0 {
        retire(tx, id, paths).await?;
    }
    // Two matching observations a quiet minute apart, including a nonzero size.
    let settled=tx.execute_raw(stage("UPDATE media_location SET presence='present' WHERE id IN (
        SELECT l.id FROM staged s JOIN media_location l ON l.root_id=? AND l.relative_path=s.relative_path
        JOIN file_observation f ON f.location_id=l.id AND f.generation=l.generation
        WHERE l.presence='pending' AND f.size>0 AND f.observed_at<=? AND f.modified_ns<=?)",
        vec![id.into(),(at-60).into(),((at-60)*1_000_000_000).into()])).await?;
    if root.probe {
        tx.execute_raw(stage(
            "INSERT INTO media_probe(location_id,generation,profile,root_id,status)
            SELECT l.id,l.generation,?,l.root_id,'queued' FROM staged s CROSS JOIN media_location l
            WHERE l.root_id=? AND l.relative_path=s.relative_path
            AND l.kind='video' AND l.presence='present'
            ON CONFLICT(location_id,generation,profile) DO NOTHING",
            vec![PROFILE.into(), id.into()],
        ))
        .await?;
    }
    Ok(changed.rows_affected() + settled.rows_affected() > 0)
}
