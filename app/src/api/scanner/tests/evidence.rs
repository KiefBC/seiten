use super::super::audit::{self, provider, Review};
use super::*;
use crate::{AuditFilter, LinkAction};
use serde_json::json;

async fn prepare(tree: &Fixture) -> AppState {
    let mut state = verification::configured(tree, false).await;
    for (name, bytes) in [
        ("first.mkv", "abc"),
        ("copy.mkv", "abc"),
        ("other.mkv", "def"),
    ] {
        fs::write(tree.0.join(name), bytes).unwrap();
        age(&tree.0.join(name));
    }
    settle(&state).await;
    verify(&state, "shows", crate::HashAction::Start)
        .await
        .unwrap();
    verification::drain(&state).await;
    state.scanner = Scanner::parse(
        &json!([{"id":"shows","path":tree.0,"exclude":["skip"],"plex":[
            {"instance":"mock","library":"2","prefix":"/mapped"},
            {"instance":"mock","library":"2","prefix":"/mapped/shows"},
            {"instance":"mock","library":"2","prefix":"D:\\Library"},
            {"instance":"mock","library":"2","prefix":"\\\\NAS\\TV","relative":"日本"}
        ]}])
        .to_string(),
    );
    state.db.execute_unprepared("
       INSERT INTO source_entry VALUES('entry','plex','mock','2','11','One Piece',NULL,NULL);
       INSERT INTO source_revision(id,entry_id,digest) VALUES('rev','entry','test');
       INSERT INTO story_series VALUES('series','One Piece',NULL,'entry');
       INSERT INTO story_episode VALUES('a','series'),('b','series'),('c','series');
       INSERT INTO source_episode(id,entry_id,key_kind,source_key,revision_id,title) VALUES
         ('ep','entry','rating_key','111','rev','Same'),('ep2','entry','rating_key','112','rev','Same'),
         ('special','entry','rating_key','139','rev','Same');
       INSERT INTO episode_position VALUES('ep','plex','regular','16',11),('ep2','plex','regular','16',12),
         ('special','plex','special','0',39);
       INSERT INTO identity_decision(id,source_episode_id,state,reason,revision_id) VALUES
         ('d1','ep','confirmed','plex','rev'),('d2','ep2','confirmed','guide','rev'),
         ('d3','ep','confirmed','guide','rev'),('ds','special','confirmed','plex','rev');
       INSERT INTO decision_part VALUES('d1',1,'a'),('d2',1,'b'),('d3',1,'c'),('ds',1,'c');
       INSERT INTO current_identity VALUES('ep','d1','d1'),('ep2','d2','d2'),('special','ds','ds');
    ").await.unwrap();
    state
}

fn show() -> crate::api::plex::Item {
    crate::api::plex::Item {
        rating_key: "11".into(),
        title: "One Piece".into(),
        ..Default::default()
    }
}

fn evidence(state: &AppState, n: i32, names: &[&str]) -> Vec<provider::Part> {
    let item=serde_json::from_value(json!({"ratingKey":(100+n).to_string(),"title":"Same",
        "parentIndex":if n==39 {0}else{16},"index":n,"Media":[{"id":9,"Part":
        names.iter().enumerate().map(|(i,name)|json!({"id":i+1,"file":format!("/mapped/shows/{name}"),"size":3})).collect::<Vec<_>>()}]})).unwrap();
    provider::extract(state.scanner.roots().unwrap(), "mock", "2", &show(), &item)
}
async fn read(state: &AppState) -> crate::MediaAudit {
    audit::report(state, 0, AuditFilter::All).await.unwrap()
}

#[tokio::test]
async fn evidence_scopes_paths_and_never_opens_provider_input() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    let roots = state.scanner.roots().unwrap();
    let resolve = |m: &str, l: &str, p: &str| provider::map(roots, m, l, p).ok();
    for p in ["/mapped/shows/first.mkv", "D:\\Library\\first.mkv"] {
        assert_eq!(
            resolve("mock", "2", p),
            Some(("shows".into(), b"first.mkv".to_vec()))
        );
    }
    assert_eq!(
        resolve("mock", "2", "\\\\NAS\\TV\\abc"),
        Some(("shows".into(), "日本/abc".as_bytes().to_vec()))
    );
    for p in [
        "/mapped2/first.mkv",
        "/mapped/../first.mkv",
        "/mapped//abc",
        "/mapped/a\\b",
        "/mapped/x\0y",
        "D:\\Library\\..\\abc",
        "/mapped/./x",
    ] {
        assert!(resolve("mock", "2", p).is_none());
    }
    assert!(
        resolve("mock", "3", "/mapped/x").is_none()
            && resolve("unknown", "2", "/mapped/x").is_none()
    );
}

#[tokio::test]
async fn evidence_conflicts_splits_combined_and_repeats() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    let r = read(&state).await;
    assert_eq!((r.locations, r.unique, r.unlinked), (3, 2, 2));
    let mut parts = evidence(&state, 11, &["first.mkv"]);
    parts.extend(evidence(&state, 12, &["copy.mkv"]));
    audit::publish(&state, parts).await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.conflicts, r.reported, r.reviewed), (1, 0, 0));
    audit::publish(&state, evidence(&state, 11, &["first.mkv", "missing.mkv"]))
        .await
        .unwrap();
    let r = read(&state).await;
    assert_eq!((r.incomplete, r.reported), (1, 0));
    audit::publish(&state, evidence(&state, 11, &["first.mkv", "other.mkv"]))
        .await
        .unwrap();
    assert_eq!(read(&state).await.reported, 1);
    state
        .db
        .execute_unprepared("INSERT INTO decision_part VALUES('d1',2,'b')")
        .await
        .unwrap();
    audit::publish(&state, evidence(&state, 11, &["first.mkv"]))
        .await
        .unwrap();
    let r = read(&state).await;
    assert_eq!(r.reported, 2);
    let row = r.rows.iter().find(|row| !row.options.is_empty()).unwrap();
    assert_eq!(row.options[0].stories, ["a", "b"]);
    assert!(!serde_json::to_string(&r).unwrap().contains("first.mkv"));
    assert_eq!(count(&state, "media_link_decision").await, 0);
}

#[tokio::test]
async fn evidence_history_survives_reparenting_undo_offline_and_replay() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    for _ in 0..2 {
        audit::publish(&state, evidence(&state, 11, &["first.mkv"]))
            .await
            .unwrap();
    }
    assert_eq!(count(&state, "media_audit").await, 1);
    let r = read(&state).await;
    let row = r.rows.iter().find(|row| !row.options.is_empty()).unwrap();
    let review = Review {
        content: row.id.clone(),
        token: row.token.clone(),
        action: LinkAction::Accept(row.options[0].ordinal),
    };
    audit::review(&state, review.clone()).await.unwrap();
    assert!(audit::review(&state, review).await.is_err());
    assert_eq!(read(&state).await.reviewed, 1);
    state
        .db
        .execute_unprepared(
            "UPDATE current_identity SET decision_id='d3' WHERE source_episode_id='ep'",
        )
        .await
        .unwrap();
    let r = read(&state).await;
    assert_eq!((r.stale, r.reported, r.reviewed), (1, 0, 1));
    audit::publish(&state, evidence(&state, 11, &["first.mkv"]))
        .await
        .unwrap();
    let r = read(&state).await;
    assert_eq!((r.conflicts, r.reported, r.reviewed), (1, 0, 1));
    state
        .db
        .execute_unprepared(
            "UPDATE current_identity SET decision_id='d1' WHERE source_episode_id='ep'",
        )
        .await
        .unwrap();
    audit::publish(&state, evidence(&state, 11, &["first.mkv"]))
        .await
        .unwrap();
    let r = read(&state).await;
    assert_eq!((r.conflicts, r.reported, r.reviewed), (0, 1, 1));
    audit::outage(&state).await.unwrap();
    let r = read(&state).await;
    assert!(r.unavailable);
    assert_eq!((r.stale, r.reported, r.reviewed), (1, 0, 1));
    let row = r
        .rows
        .iter()
        .find(|row| row.decision == "accepted")
        .unwrap();
    audit::review(
        &state,
        Review {
            content: row.id.clone(),
            token: row.token.clone(),
            action: LinkAction::Undo,
        },
    )
    .await
    .unwrap();
    assert_eq!(read(&state).await.reviewed, 0);
    assert_eq!(count(&state, "media_link_decision").await, 2);
    assert_eq!(count(&state, "story_episode").await, 3);
}

#[tokio::test]
async fn evidence_exact_bytes_ambiguity_specials_and_rejected_repeats() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    let roots = state.scanner.roots().unwrap();
    let candidate = |size: i64| {
        let item=serde_json::from_value(json!({"ratingKey":"139","title":"Same","parentIndex":0,"index":39,
            "Media":[{"id":9,"editionTitle":"International","releaseGroup":"Example","Part":[{"id":1,"size":size,"file":"/mapped/shows/first.mkv"}]},
                {"id":10,"Part":[{"id":2,"size":3,"file":"/mapped/shows/copy.mkv"}]}]})).unwrap();
        provider::extract(roots, "mock", "2", &show(), &item)
    };
    audit::publish(&state, candidate(5)).await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.conflicts, r.unmatched, r.reported), (1, 1, 0));
    assert_eq!((r.matched, r.matched_paths, r.unverified_paths), (1, 1, 0));
    audit::publish(&state, candidate(3)).await.unwrap();
    let r = read(&state).await;
    assert_eq!(
        (r.reported, r.repeated, r.alternate_versions, r.editions),
        (1, 1, 1, 1)
    );
    let row = r.rows.iter().find(|row| !row.options.is_empty()).unwrap();
    assert!(row
        .options
        .iter()
        .any(|o| o.label.contains("S00E39") && o.label.contains("International")));
    assert_eq!(
        count(&state, "media_claim WHERE release_group='Example'").await,
        2
    );
    audit::review(
        &state,
        Review {
            content: row.id.clone(),
            token: row.token.clone(),
            action: LinkAction::Reject(row.options[0].ordinal),
        },
    )
    .await
    .unwrap();
    let mut next = candidate(3);
    next.extend(evidence(&state, 12, &["other.mkv"]));
    audit::publish(&state, next).await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.reported, r.conflicts, r.reviewed), (1, 1, 0));
    state
        .db
        .execute_unprepared(
            "UPDATE current_identity SET decision_id='d3' WHERE source_episode_id='ep'",
        )
        .await
        .unwrap();
    let mut duplicate = evidence(&state, 11, &["first.mkv"]);
    duplicate.extend(evidence(&state, 11, &["copy.mkv"]));
    audit::publish(&state, duplicate).await.unwrap();
    let r = read(&state).await;
    assert_eq!(r.reported, 0);
    assert!(r.ambiguous > 0 && r.rows.iter().all(|r| r.options.iter().all(|o| !o.eligible)));
}

#[tokio::test]
async fn evidence_partial_reviews_cannot_span_different_manifests() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    audit::publish(&state, evidence(&state, 11, &["first.mkv", "other.mkv"]))
        .await
        .unwrap();
    let accept = |r: crate::MediaAudit, n: i64| {
        let row = r
            .rows
            .iter()
            .find(|row| row.options.iter().any(|o| o.part == n))
            .unwrap();
        Review {
            content: row.id.clone(),
            token: row.token.clone(),
            action: LinkAction::Accept(row.options[0].ordinal),
        }
    };
    audit::review(&state, accept(read(&state).await, 1))
        .await
        .unwrap();
    assert_eq!(read(&state).await.reviewed, 0);
    let item = serde_json::from_value(
        json!({"ratingKey":"111","title":"Same","parentIndex":16,"index":11,
        "Media":[{"id":9,"Part":[{"id":101,"size":3,"file":"/mapped/shows/first.mkv"},
            {"id":102,"size":3,"file":"/mapped/shows/other.mkv"}]}]}),
    )
    .unwrap();
    audit::publish(
        &state,
        provider::extract(state.scanner.roots().unwrap(), "mock", "2", &show(), &item),
    )
    .await
    .unwrap();
    audit::review(&state, accept(read(&state).await, 2))
        .await
        .unwrap();
    assert_eq!(read(&state).await.reviewed, 0);
    audit::review(&state, accept(read(&state).await, 1))
        .await
        .unwrap();
    assert_eq!(read(&state).await.reviewed, 1);
    state.db.execute_unprepared("UPDATE media_location SET presence='suspect' WHERE relative_path=CAST('other.mkv' AS BLOB)").await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.reported, r.reviewed, r.incomplete), (0, 0, 1));
}

#[tokio::test]
async fn evidence_manual_without_plex_survives_move_and_holds_on_replacement() {
    let tree = Fixture::new();
    let mut state = prepare(&tree).await;
    state.scanner = Scanner::parse(
        &json!([{"id":"shows","path":tree.0,"exclude":["skip"],"hash_mib_per_second":64}])
            .to_string(),
    );
    audit::refresh(&state).await.unwrap();
    let story = Uuid::new_v4().to_string();
    state
        .db
        .execute_raw(store::sql(
            "INSERT INTO story_episode VALUES(?,'series')",
            [story.as_str().into()],
        ))
        .await
        .unwrap();
    let r = read(&state).await;
    assert!(!r.configured);
    let row = r.rows.iter().find(|row| row.copies == 1).unwrap();
    let assign = |ids| Review {
        content: row.id.clone(),
        token: row.token.clone(),
        action: LinkAction::Assign(ids),
    };
    assert!(
        audit::review(&state, assign(vec![Uuid::new_v4().to_string()]))
            .await
            .is_err()
    );
    assert!(
        audit::review(&state, assign(vec![story.clone(), story.clone()]))
            .await
            .is_err()
    );
    assert_eq!(count(&state, "media_link_decision").await, 0);
    audit::review(&state, assign(vec![story])).await.unwrap();
    fs::rename(tree.0.join("other.mkv"), tree.0.join("moved.mkv")).unwrap();
    for bytes in [None, Some("xyz")] {
        if let Some(bytes) = bytes {
            fs::write(tree.0.join("moved.mkv"), bytes).unwrap();
            age(&tree.0.join("moved.mkv"));
        }
        settle(&state).await;
        verify(&state, "shows", crate::HashAction::Start)
            .await
            .unwrap();
        verification::drain(&state).await;
        assert_eq!(read(&state).await.reviewed, usize::from(bytes.is_none()));
    }
    assert_eq!(count(&state, "current_media_link").await, 1);
    assert_eq!(count(&state, "media_audit").await, 0);
}

// Seed the exact bytes a scanner on another host can return. Some test volumes
// cannot create two canonically equivalent names in the same directory.
async fn observed_name(state: &AppState, from: &str, to: &[u8]) {
    let result = state
        .db
        .execute_raw(store::sql(
            "UPDATE media_location SET relative_path=? WHERE relative_path=?",
            [to.to_vec().into(), from.as_bytes().to_vec().into()],
        ))
        .await
        .unwrap();
    assert_eq!(result.rows_affected(), 1);
}

#[tokio::test]
async fn unicode_audit_matches_both_directions_and_keeps_raw_locations() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    let a = "Cafe\u{301}/ガ.mkv";
    let b = "Café/カ\u{3099}.mkv";
    observed_name(&state, "first.mkv", a.as_bytes()).await;
    for _ in 0..2 {
        audit::publish(&state, evidence(&state, 11, &[b]))
            .await
            .unwrap();
        let r = read(&state).await;
        assert_eq!((r.reported, r.reviewed, r.unmatched), (1, 0, 0));
        let option = r.rows.iter().flat_map(|r| &r.options).next().unwrap();
        assert!(option.eligible && option.label.contains("Unicode"));
        assert!(!serde_json::to_string(&r).unwrap().contains(".mkv"));
    }
    assert_eq!(count(&state, "media_audit").await, 1);
    audit::publish(&state, evidence(&state, 11, &[a]))
        .await
        .unwrap();
    let r = read(&state).await;
    let option = r.rows.iter().flat_map(|r| &r.options).next().unwrap();
    assert!(option.eligible && !option.label.contains("Unicode"));
    assert_eq!(count(&state, "media_audit").await, 2);
    assert_eq!(count(&state, "media_link_decision").await, 0);
    observed_name(&state, a, b"first.mkv").await;
}

#[tokio::test]
async fn unicode_audit_collisions_on_either_side_do_not_override_exact_matches() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "first.mkv", "Å.mkv".as_bytes()).await;
    let mut parts = evidence(&state, 11, &["A\u{30a}.mkv"]);
    parts.extend(evidence(&state, 12, &["Å.mkv"]));
    audit::publish(&state, parts).await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.reported, r.ambiguous), (0, 2));
    let mut parts = evidence(&state, 11, &["Å.mkv"]);
    parts.extend(evidence(&state, 12, &["Å.mkv"]));
    audit::publish(&state, parts).await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.reported, r.ambiguous), (1, 1));
    observed_name(&state, "other.mkv", "A\u{30a}.mkv".as_bytes()).await;
    audit::publish(&state, evidence(&state, 11, &["Å.mkv"]))
        .await
        .unwrap();
    let r = read(&state).await;
    assert_eq!((r.reported, r.ambiguous), (0, 1));
    audit::publish(&state, evidence(&state, 11, &["Å.mkv"]))
        .await
        .unwrap();
    assert_eq!(read(&state).await.reported, 1);
}

#[tokio::test]
async fn unicode_audit_invalidates_review_if_a_new_spelling_appears() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "first.mkv", "A\u{30a}.mkv".as_bytes()).await;
    audit::publish(&state, evidence(&state, 11, &["Å.mkv"]))
        .await
        .unwrap();
    let r = read(&state).await;
    assert_eq!(r.reported, 1);
    let row = r.rows.iter().find(|r| !r.options.is_empty()).unwrap();
    let review = Review {
        content: row.id.clone(),
        token: row.token.clone(),
        action: LinkAction::Accept(row.options[0].ordinal),
    };
    observed_name(&state, "other.mkv", "Å.mkv".as_bytes()).await;
    state.db.execute_unprepared("UPDATE media_location SET presence='pending' WHERE relative_path=CAST('Å.mkv' AS BLOB)").await.unwrap();
    assert_eq!(read(&state).await.reported, 0);
    assert!(audit::review(&state, review).await.is_err());
    audit::publish(&state, evidence(&state, 11, &["Å.mkv"]))
        .await
        .unwrap();
    assert_eq!(read(&state).await.reported, 0);
}

#[tokio::test]
async fn unicode_audit_repeated_references_are_not_different_spellings() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "first.mkv", "Café.mkv".as_bytes()).await;
    let mut parts = evidence(&state, 11, &["Cafe\u{301}.mkv"]);
    parts.extend(evidence(&state, 12, &["Cafe\u{301}.mkv"]));
    audit::publish(&state, parts).await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.conflicts, r.reported, r.ambiguous), (1, 0, 0));
}

#[tokio::test]
async fn unicode_audit_requires_exact_size_and_valid_case_sensitive_text() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "first.mkv", "Café.mkv".as_bytes()).await;
    observed_name(&state, "other.mkv", b"bad\xff.mkv").await;
    for name in ["cafe\u{301}.mkv", "Ｃafé.mkv", "bad\u{fffd}.mkv"] {
        audit::publish(&state, evidence(&state, 11, &[name]))
            .await
            .unwrap();
        assert_eq!(read(&state).await.unmatched, 1);
    }
    for size in [Some(4), None] {
        let item=serde_json::from_value(json!({"ratingKey":"111","title":"Same","parentIndex":16,"index":11,
            "Media":[{"id":9,"Part":[{"id":1,"size":size,"file":"/mapped/shows/Cafe\u{301}.mkv"}]}]})).unwrap();
        let parts = provider::extract(state.scanner.roots().unwrap(), "mock", "2", &show(), &item);
        audit::publish(&state, parts).await.unwrap();
        let r = read(&state).await;
        assert_eq!(r.reported, 0);
        assert_eq!(
            count(&state, "media_source_ref WHERE location_id IS NOT NULL").await,
            0
        );
    }
    assert_eq!(
        count(&state, "media_source_ref WHERE issue='mismatch'").await,
        1
    );
    assert_eq!(
        count(&state, "media_source_ref WHERE issue='unsupported'").await,
        1
    );
}

#[tokio::test]
async fn unicode_audit_disagreed_sizes_for_one_plex_path_block_fallback() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "first.mkv", "Café.mkv".as_bytes()).await;
    let mut parts = evidence(&state, 11, &["Cafe\u{301}.mkv"]);
    let item = serde_json::from_value(json!({
        "ratingKey":"112", "title":"Same","parentIndex":16,"index":12,
        "Media":[{"id":10,"Part":[{"id":2,"size":4,"file":"/mapped/shows/Cafe\u{301}.mkv"}]}]
    }))
    .unwrap();
    parts.extend(provider::extract(
        state.scanner.roots().unwrap(),
        "mock",
        "2",
        &show(),
        &item,
    ));
    audit::publish(&state, parts).await.unwrap();
    let r = read(&state).await;
    assert_eq!((r.reported, r.ambiguous), (0, 2));
    assert_eq!(
        count(&state, "media_source_ref WHERE location_id IS NOT NULL").await,
        0
    );
}

#[tokio::test]
async fn unicode_audit_keeps_malformed_unmatched_references_unsupported() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    let item = serde_json::from_value(json!({
        "ratingKey":"111","title":"Same","parentIndex":16,"index":11,
        "Media":[{"Part":[{"size":3,"file":"/mapped/shows/unseen.mkv"}]}]
    }))
    .unwrap();
    let parts = provider::extract(state.scanner.roots().unwrap(), "mock", "2", &show(), &item);
    audit::publish(&state, parts).await.unwrap();
    assert_eq!(read(&state).await.unsupported, 1);
}

#[tokio::test]
async fn unicode_audit_accepts_literal_colons_only_in_unix_plex_filenames() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "first.mkv", "Café: Part 1.mkv".as_bytes()).await;
    let roots = state.scanner.roots().unwrap();
    for path in [
        "/mapped/shows/C:episode.mkv",
        "/mapped/shows/dir:other/file.mkv",
        "/mapped/shows/../file:other.mkv",
        "/mapped/shows/dir\\file:other.mkv",
        "/mapped/shows/file:bad\0.mkv",
        "D:\\Library\\file:other.mkv",
        "\\\\NAS\\TV\\file:other.mkv",
    ] {
        assert!(provider::map(roots, "mock", "2", path).is_err());
    }
    assert!(super::super::paths::absolute("/imported/file:other.mkv").is_none());
    for name in ["Café: Part 1.mkv", "Cafe\u{301}: Part 1.mkv"] {
        audit::publish(&state, evidence(&state, 11, &[name]))
            .await
            .unwrap();
        let r = read(&state).await;
        assert_eq!((r.reported, r.unsupported), (1, 0));
    }
}

#[tokio::test]
async fn audit_counts_current_paths_separately_from_references_and_verified_content() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "first.mkv", "Café.mkv".as_bytes()).await;
    let mut parts = evidence(&state, 11, &["Cafe\u{301}.mkv"]);
    parts.extend(evidence(&state, 12, &["Cafe\u{301}.mkv"]));
    parts.extend(evidence(&state, 39, &["copy.mkv", "missing.mkv"]));
    audit::publish(&state, parts).await.unwrap();
    let summary = read(&state).await;
    assert_eq!(summary.matched, 3);
    assert_eq!(summary.matched_paths, 2);
    assert_eq!(summary.unverified_paths, 0);
    assert_eq!(summary.unmatched, 1);
    // A new canonical collision invalidates both fallback references, but
    // leaves the exact location with identical content intact.
    observed_name(&state, "other.mkv", "Cafe\u{301}.mkv".as_bytes()).await;
    let summary = read(&state).await;
    assert_eq!(summary.matched, 1);
    assert_eq!(summary.matched_paths, 1);
    assert_eq!(summary.stale_references, 2);
    assert_eq!(summary.unmatched, 1);
}

#[tokio::test]
async fn unlisted_comparison_tracks_locations_without_hashing_or_probing() {
    let tree = Fixture::new();
    let mut state = tree.setup().await;
    state.scanner = Scanner::parse(
        &json!([{"id":"shows","path":tree.0,"exclude":["skip"],
        "plex":[{"instance":"mock","library":"2","prefix":"/mapped/shows","relative":"scope"}]}])
        .to_string(),
    );
    for name in [
        "scope/series/first.mkv",
        "scope/series/Season 00/OVA.mkv",
        "scope/series/Extras/Menu.mkv",
        "scope/series/movie.mkv",
        "scope/series/first.srt",
        "outside.mkv",
    ] {
        let file = tree.0.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"abc").unwrap();
        age(&file);
    }
    settle(&state).await;
    audit::publish(&state, evidence(&state, 11, &["series/first.mkv"]))
        .await
        .unwrap();
    assert_eq!(
        count(&state, "sqlite_master WHERE name='unlisted_candidate'").await,
        1
    );
    assert_eq!(count(&state, "unlisted_candidate").await, 3);
    let summary = read(&state).await;
    assert_eq!(
        (summary.unmatched, summary.unique, summary.reported),
        (0, 0, 0)
    );
    assert_eq!(summary.matched, 1);
    assert_eq!(summary.matched_paths, 1);
    assert_eq!(summary.unverified_paths, 1);
    assert_eq!(
        count(&state, "unlisted_candidate WHERE show_hint='One Piece'").await,
        3
    );
    for table in [
        "unlisted_review",
        "hash_job",
        "media_probe",
        "media_link_decision",
        "story_episode",
    ] {
        assert_eq!(count(&state, table).await, 0);
    }
    audit::publish(
        &state,
        evidence(&state, 11, &["series/first.mkv", "series/movie.mkv"]),
    )
    .await
    .unwrap();
    assert_eq!(count(&state, "unlisted_candidate").await, 2);
    let mut parts = evidence(&state, 11, &["series/first.mkv"]);
    parts.extend(evidence(&state, 12, &["series/first.mkv"]));
    audit::publish(&state, parts).await.unwrap();
    let summary = read(&state).await;
    assert_eq!(summary.matched, 2);
    assert_eq!(summary.matched_paths, 1);
    assert_eq!(summary.unverified_paths, 1);
    assert_eq!(summary.unmatched, 0);
    // A same-length replacement cannot inherit the last comparison.
    let video = tree.0.join("scope/series/first.mkv");
    fs::write(&video, b"xyz").unwrap();
    age(&video);
    settle(&state).await;
    let replaced = read(&state).await;
    assert_eq!((replaced.matched, replaced.stale_references), (0, 2));
    audit::publish(&state, evidence(&state, 11, &["series/first.mkv"]))
        .await
        .unwrap();
    assert_eq!(read(&state).await.matched, 1);
    audit::outage(&state).await.unwrap();
    let stale = read(&state).await;
    assert_eq!(stale.matched, 0);
    assert_eq!(stale.unverified_paths, 0);
    assert_eq!(stale.stale_references, 1);
}

#[tokio::test]
async fn unlisted_review_is_local_reversible_and_bound_to_a_generation() {
    use crate::{UnlistedFilter as F, UnlistedKind as K, UnlistedReview};
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    let page = |change| audit::unlisted::page(&state, 0, F::All, change);
    assert!(!page(None).await.unwrap().current);
    let compare = || audit::publish(&state, evidence(&state, 11, &["first.mkv"]));
    compare().await.unwrap();
    let data = page(None).await.unwrap();
    // Two paths may have the same content and different Plex membership.
    assert_eq!((data.total, data.reviewed, data.rows.len()), (2, 0, 2));
    assert!(!serde_json::to_string(&data).unwrap().contains(".mkv"));
    let change = |row: &crate::UnlistedRow, category| UnlistedReview {
        location: row.location.clone(),
        token: row.token.clone(),
        category,
    };
    let mark = change(&data.rows[0], Some(K::Special));
    let reviewed = page(Some(mark.clone())).await.unwrap();
    assert_eq!(reviewed.reviewed, 1);
    assert!(page(Some(mark)).await.is_err());
    compare().await.unwrap();
    let only = audit::unlisted::page(&state, 0, F::Reviewed, None)
        .await
        .unwrap();
    assert_eq!(only.rows.len(), 1);
    assert_eq!(only.rows[0].category, Some(K::Special));
    let reset = change(&only.rows[0], None);
    assert_eq!(page(Some(reset)).await.unwrap().reviewed, 0);
    let old = page(None).await.unwrap();
    let marked = page(Some(change(&old.rows[0], Some(K::Unknown))))
        .await
        .unwrap();
    assert_eq!(marked.reviewed, 1);
    let stale = change(&marked.rows[0], Some(K::Extra));
    audit::outage(&state).await.unwrap();
    assert!(!page(None).await.unwrap().current);
    assert!(page(Some(stale.clone())).await.is_err());
    compare().await.unwrap();
    for name in ["other.mkv", "copy.mkv"] {
        fs::write(tree.0.join(name), "replaced").unwrap();
        age(&tree.0.join(name));
    }
    settle(&state).await;
    assert!(!page(None).await.unwrap().current);
    compare().await.unwrap();
    assert_eq!(page(None).await.unwrap().reviewed, 0);
    assert!(page(Some(stale)).await.is_err());
    assert_eq!(count(&state, "unlisted_review").await, 3);
    assert_eq!(count(&state, "media_link_decision").await, 0);
    assert_eq!(count(&state, "story_episode").await, 3);
}

#[tokio::test]
async fn unlisted_review_withholds_unicode_collisions_and_size_disagreements() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    observed_name(&state, "copy.mkv", "Å.mkv".as_bytes()).await;
    observed_name(&state, "other.mkv", "A\u{30a}.mkv".as_bytes()).await;
    audit::publish(&state, evidence(&state, 11, &["first.mkv", "Å.mkv"]))
        .await
        .unwrap();
    let r = audit::unlisted::page(&state, 0, crate::UnlistedFilter::All, None)
        .await
        .unwrap();
    assert_eq!((r.held, r.total), (2, 0));
    observed_name(&state, "A\u{30a}.mkv", b"other.mkv").await;
    state
        .db
        .execute_unprepared(
            "UPDATE file_observation SET size=4 WHERE location_id IN
        (SELECT id FROM media_location WHERE relative_path=CAST('Å.mkv' AS BLOB))",
        )
        .await
        .unwrap();
    audit::publish(&state, evidence(&state, 11, &["first.mkv", "Å.mkv"]))
        .await
        .unwrap();
    let r = audit::unlisted::page(&state, 0, crate::UnlistedFilter::All, None)
        .await
        .unwrap();
    assert_eq!((r.held, r.total), (1, 1));
}

#[tokio::test]
async fn unlisted_review_stops_for_a_pending_library_change() {
    let tree = Fixture::new();
    let state = prepare(&tree).await;
    audit::publish(&state, evidence(&state, 11, &["first.mkv"]))
        .await
        .unwrap();
    let page = |change| audit::unlisted::page(&state, 0, crate::UnlistedFilter::All, change);
    let row = page(None).await.unwrap().rows.remove(0);
    let review = crate::UnlistedReview {
        location: row.location,
        token: row.token,
        category: Some(crate::UnlistedKind::Extra),
    };
    state.db.execute_unprepared("INSERT INTO media_change(root_id,scope,directory,due_at) VALUES('shows','folder','',1)").await.unwrap();
    assert!(!page(None).await.unwrap().current);
    assert!(page(Some(review)).await.is_err());
    assert_eq!(count(&state, "unlisted_review").await, 0);
}
