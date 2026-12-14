use super::*;
use uuid::Uuid;

pub(crate) async fn review(state: &AppState, input: Review) -> Result<()> {
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let roots = state.scanner.roots().map_err(|_| invalid())?;
    let snap = report::snapshot(&tx, roots).await?;
    let row = snap
        .report
        .rows
        .into_iter()
        .find(|r| r.id == input.content && r.token == input.token)
        .ok_or_else(invalid)?;
    let id = Uuid::new_v4().to_string();
    let current=tx.query_one_raw(sql("SELECT d.id,d.predecessor FROM current_media_link c JOIN media_link_decision d ON d.id=c.decision_id
        WHERE c.content_id=?",[row.id.as_str().into()])).await?;
    let previous = current
        .as_ref()
        .map(|r| r.try_get::<String>("", "id"))
        .transpose()?;
    if matches!(input.action, LinkAction::Undo) {
        let current = current.ok_or_else(invalid)?;
        let restore = current.try_get::<Option<String>>("", "predecessor")?;
        if let Some(prior) = restore {
            tx.execute_raw(sql("INSERT INTO media_link_decision(id,content_id,state,origin,evidence_revision,evidence_ordinal,predecessor,reason)
                SELECT ?,content_id,state,'manual',evidence_revision,evidence_ordinal,?,'undo' FROM media_link_decision WHERE id=? AND content_id=?",
                [id.as_str().into(),previous.into(),prior.as_str().into(),row.id.as_str().into()])).await?;
            tx.execute_raw(sql("INSERT INTO media_link_part SELECT ?,sequence,story_episode_id,role,start_ms,end_ms FROM media_link_part WHERE decision_id=?",
                [id.as_str().into(),prior.into()])).await?;
        } else {
            tx.execute_raw(sql("INSERT INTO media_link_decision(id,content_id,state,origin,predecessor,reason) VALUES(?,?,'cleared','manual',?,'undo')",
                [id.as_str().into(),row.id.as_str().into(),previous.into()])).await?;
        }
    } else {
        let (state, reason, ordinal, stories, role) = match input.action {
            LinkAction::Accept(n) | LinkAction::Reject(n) => {
                let option = row
                    .options
                    .iter()
                    .find(|o| o.ordinal == n && o.eligible)
                    .ok_or_else(invalid)?;
                let accepted = matches!(input.action, LinkAction::Accept(_));
                (
                    if accepted { "accepted" } else { "rejected" },
                    "provider review",
                    Some(n),
                    option.stories.clone(),
                    if option.parts > 1 { "partial" } else { "whole" },
                )
            }
            LinkAction::Assign(ids)
                if !ids.is_empty() && ids.len() <= 64 && row.status != AuditFilter::Stale =>
            {
                for story in &ids {
                    if Uuid::parse_str(story).is_err()
                        || tx
                            .query_one_raw(sql(
                                "SELECT id FROM story_episode WHERE id=?",
                                [story.as_str().into()],
                            ))
                            .await?
                            .is_none()
                    {
                        return Err(invalid());
                    }
                }
                ("accepted", "explicit story selection", None, ids, "whole")
            }
            _ => return Err(invalid()),
        };
        tx.execute_raw(sql("INSERT INTO media_link_decision(id,content_id,state,origin,evidence_revision,evidence_ordinal,predecessor,reason)
            VALUES(?,?,?,'manual',?,?,?,?)",[id.as_str().into(),row.id.as_str().into(),state.into(),snap.revision.into(),ordinal.into(),previous.into(),reason.into()])).await?;
        for (i, story) in stories.into_iter().enumerate() {
            tx.execute_raw(sql("INSERT INTO media_link_part(decision_id,sequence,story_episode_id,role) VALUES(?,?,?,?)",
                [id.as_str().into(),(i as i64+1).into(),story.into(),role.into()])).await?;
        }
    }
    tx.execute_raw(sql("INSERT INTO current_media_link VALUES(?,?) ON CONFLICT(content_id) DO UPDATE SET decision_id=excluded.decision_id",
        [row.id.into(),id.into()])).await?;
    tx.commit().await
}
