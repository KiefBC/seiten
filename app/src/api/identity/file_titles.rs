//! Revalidate a historical filename decision from transient Plex metadata.
//! New installations and unreviewed stories have no archived evidence.
use super::{normalize_title, store::sql, Item};
use sea_orm::{ConnectionTrait, DbErr};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(serde::Deserialize)]
struct Evidence {
    series: String,
    aliases: Vec<u32>,
    digest: String,
}

pub(in crate::api) async fn verify(
    db: &impl ConnectionTrait,
    scope: [&str; 3],
    title: &str,
    year: Option<i32>,
    items: &mut [Item],
) -> Result<(), DbErr> {
    for item in &mut *items {
        item.reviewed_tvdb = None;
    }
    if !items.iter().any(|i| i.originally_available_at.is_none()) {
        return Ok(());
    }
    let [machine, section, show] = scope;
    let rows=db.query_all_raw(sql("SELECT s.source_key,r.season,r.number,r.tvdb,r.filename
        FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
        JOIN legacy_episode a ON a.source_episode_id=s.id
        JOIN identity_decision d ON d.id=a.decision_id AND d.reason='reviewed_file_title'
        JOIN episode_binding b ON b.source_episode_id=s.id AND b.story_episode_id=a.story_episode_id AND b.tvdb=a.tvdb
        JOIN legacy_record r ON r.tvdb=b.tvdb AND r.season=b.season AND r.number=b.number
        WHERE e.provider='plex' AND e.instance=? AND e.library=? AND e.external_key=?
          AND a.title=? AND a.edition_year=? AND r.filename IS NOT NULL",
        [machine.into(),section.into(),show.into(),title.into(),year.into()])).await?;
    let mut map = HashMap::new();
    for row in rows {
        let id: String = row.try_get_by_index(3)?;
        let raw: String = row.try_get_by_index(4)?;
        let evidence: Evidence = serde_json::from_str(&raw)
            .map_err(|_| DbErr::Custom("Invalid archived title evidence".into()))?;
        let key: String = row.try_get_by_index(0)?;
        map.insert(
            key,
            (
                row.try_get_by_index::<i32>(1)?,
                row.try_get_by_index::<i32>(2)?,
                id,
                evidence,
            ),
        );
    }
    for item in items {
        if let Some((season, number, id, proof)) = map.get(&item.rating_key) {
            if item.parent_index == Some(*season)
                && item.index == Some(*number)
                && proof.series == title
            {
                if let Some(y) = year {
                    item.reviewed_tvdb = identify(item, proof, y).and_then(|_| id.parse().ok());
                }
            }
        }
    }
    Ok(())
}

fn identify(item: &Item, proof: &Evidence, year: i32) -> Option<()> {
    if !item.guids.is_empty() || item.originally_available_at.is_some() {
        return None;
    }
    let (season, number) = (item.parent_index?, item.index?);
    if item.title != format!("Episode {number}") {
        return None;
    }
    let edition = format!("{} ({year})", proof.series);
    let versions = item.media.as_array()?;
    if versions.is_empty() {
        return None;
    }
    for v in versions {
        let [part] = v["Part"].as_array()?.as_slice() else {
            return None;
        };
        let path = part["file"].as_str()?;
        if path.contains("://") || path.contains('\0') {
            return None;
        }
        let mut components = path.rsplit(['/', '\\']);
        let file = components.next()?;
        if components.next()? != format!("Season {season:02}")
            || !proof.aliases.iter().any(|id| {
                components.clone().next() == Some(format!("{edition} {{tvdb-{id}}}").as_str())
            })
        {
            return None;
        }
        let (stem, _) = file.rsplit_once('.')?;
        let rest = stem.strip_prefix(&format!("{edition} - S{season:02}E{number:02} - "))?;
        // A release's optional numeric field is never used to infer order.
        let title = match rest.split_once(" - ") {
            Some((v, t)) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => t,
            _ => rest,
        };
        let title = title.split_once('[').map_or(title, |(t, _)| t);
        let normalized = normalize_title(&title.replace('&', " and "));
        if format!("{:x}", Sha256::digest(normalized.as_bytes())) != proof.digest {
            return None;
        }
    }
    Some(())
}

#[test]
fn reviewed_edition_requires_consensus_and_exact_title_position_and_folder() {
    use serde_json::json;
    let fixture="/fixture/Blood of Zeus (2020) {tvdb-361140}/Season 02/Blood of Zeus (2020) - S02E02 - 010 - Weights and Measures [HD].mkv";
    let make = |name: &str| {
        serde_json::from_value::<Item>(json!({"ratingKey":"12","title":"Episode 2","index":2,"parentIndex":2,"Media":[{"Part":[{"file":name}]}]})).unwrap()
    };
    let proof = Evidence {
        series: "Blood of Zeus".into(),
        aliases: vec![361140, 473467],
        digest: format!("{:x}", Sha256::digest(b"weights and measures")),
    };
    let identify = |item: &Item| self::identify(item, &proof, 2020);
    let mut item = make(fixture);
    assert_eq!(identify(&item), Some(()));
    assert_eq!(
        identify(&make(
            &fixture.replace("361140", "473467").replace("and", "&")
        )),
        Some(())
    );
    for (a, b) in [
        ("361140", "123"),
        ("2020", "2021"),
        ("Season 02", "Season 00"),
        ("S02E02", "S02E02-E03"),
        ("S02E02", "S02E01"),
        ("Weights", "Weight"),
    ] {
        assert_eq!(identify(&make(&fixture.replace(a, b))), None);
    }
    item.media[0]["Part"]
        .as_array_mut()
        .unwrap()
        .push(json!({"file":fixture}));
    assert_eq!(identify(&item), None);
    let mut item = make(fixture);
    item.media
        .as_array_mut()
        .unwrap()
        .push(json!({"Part":[{"file":"other.mkv"}]}));
    assert_eq!(identify(&item), None);
    let mut item = make(fixture);
    item.guids = serde_json::from_value(json!([{"id":"tvdb://456"}])).unwrap();
    assert_eq!(identify(&item), None);
    item.guids.clear();
    item.parent_index = Some(0);
    assert_eq!(identify(&item), None);
}
