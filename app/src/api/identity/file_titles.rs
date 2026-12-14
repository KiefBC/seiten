//! Reviewed edition aliases and public episode titles. Only the normalized
//! title from the public listing is hashed, never file contents or a path.
//! https://thetvdb.com/series/god-and-heroes/allseasons/official
//! https://forums.sonarr.tv/t/updating-backend-for-tvdb-id-change/40035
use super::{normalize_title, Item};
use sha2::{Digest, Sha256};

// Season, episode, replacement TVDB episode ID, SHA-256 of normalized title.
const EPISODES: &[(i32, i32, u32, &str)] = &[
    (
        1,
        1,
        11595214,
        "999979bbf82bf0fc65b5ffdec67d3a22cca22783a204341b29ea7aaacb424362",
    ),
    (
        1,
        2,
        11595215,
        "5de42fb4d01bea74ae3d090bd9771c571116dc95cef27ef15193f7f554f87f02",
    ),
    (
        1,
        3,
        11595216,
        "b7cea4d88f4e75ec74ef9b3d8afeb8818dfb01d9214b76e8d915209faeaaa29f",
    ),
    (
        1,
        4,
        11595217,
        "cace40d1eb1d286245368f58e7beb26040c665678346cb2720e3461fa86f59bf",
    ),
    (
        1,
        5,
        11595218,
        "fbda02442bdd6caa8fb70dfc2fc66ec4b9816b38ec6e91f511e511b35d7092c1",
    ),
    (
        1,
        6,
        11595219,
        "f98d2f15aa6d39a402406852fe9f37bc3de8b6dd1f2f5bba328239ac43a4fd41",
    ),
    (
        1,
        7,
        11595220,
        "c11115597bb68962c6b9f743ffd637817742768a0cfa32d8e6e735c212255807",
    ),
    (
        1,
        8,
        11595221,
        "3bbcaddb8c5e47a4564b98c56d6ab1ac3aa3c5855ea7135474db810dec50804b",
    ),
    (
        2,
        1,
        11595234,
        "057fa1b348ca3f26166b2fcb2832f84290479e7d0e25da2e9754bf7c151e7b51",
    ),
    (
        2,
        2,
        11595235,
        "d5aa95cc6de7c46caebb8bd29deff9d84d904ffb2e3047ca93e4394fb57e7850",
    ),
    (
        2,
        3,
        11595236,
        "4fc3346f3055e6b05c79c5c76ac91a9a401796b91e4217e209fddeaf28476426",
    ),
    (
        2,
        4,
        11595237,
        "53705053e1a9bf6253b825535db41b63ff4c67a001d7cc655d949cfc5777766f",
    ),
    (
        2,
        5,
        11595238,
        "e43781640b80cf82007d12b66a5611931ad569166b98543e9ffd0d727462a126",
    ),
    (
        2,
        6,
        11595239,
        "84b83ecd8bc06e5b0589cfea3595c820f406d4f30e6df75807085f61500fb189",
    ),
    (
        2,
        7,
        11595240,
        "94acd272b8e635f549b856ad568a47b48a76cdb4fd89d757a7b39bad97f1b92b",
    ),
    (
        2,
        8,
        11595241,
        "98e495fc90501981d9fa7baf588bb1227c3a664ad9406dfbc7618da19ba126e8",
    ),
    (
        3,
        1,
        11595248,
        "bb76f421b059e5dd13376c8e3a192361b8b5a4cf7ca98cf91b52aeedcc9c0400",
    ),
    (
        3,
        2,
        11595249,
        "351ff80b4c80ed044ca34e6d58bb449251f536bfb48801eac610b8b5a79827d5",
    ),
    (
        3,
        3,
        11595250,
        "a87a7f61efe4dcee941a80dba4aaed469be9ffefe7f2688410706b84945aab34",
    ),
    (
        3,
        4,
        11595251,
        "8c137814068ab4639e91998d99d943aa3cb30aa4f515208e500033f0c2e8c83c",
    ),
    (
        3,
        5,
        11595252,
        "f7fc49a00ac918c5c8a8d1587fa98ea44e7f18b0692316439115cc14d47c5848",
    ),
    (
        3,
        6,
        11595253,
        "88923370927d98119f80d347feafb9613cfbf661c50de928b63e3fc83062cf02",
    ),
    (
        3,
        7,
        11595254,
        "909315f776134bf1af51af1de179b01366fc759348565131d0beb892f6a4999b",
    ),
    (
        3,
        8,
        11595255,
        "63714edbb1ee50f571e9b323dfeb89f978468fd6f7531757aa3e4207ac70b633",
    ),
];

pub(super) fn edition(title: &str, year: Option<i32>) -> bool {
    title == "Blood of Zeus" && year == Some(2020)
}

// This is a metadata check. Never resolve or open a path supplied by Plex.
pub(in crate::api) fn identify(item: &Item) -> Option<u32> {
    if !item.guids.is_empty() || item.originally_available_at.is_some() {
        return None;
    }
    let (season, number) = (item.parent_index?, item.index?);
    if item.title != format!("Episode {number}") {
        return None;
    }
    let (_, _, id, expected) = EPISODES
        .iter()
        .find(|(s, n, _, _)| (*s, *n) == (season, number))?;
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
            || !matches!(
                components.next()?,
                "Blood of Zeus (2020) {tvdb-361140}" | "Blood of Zeus (2020) {tvdb-473467}"
            )
        {
            return None;
        }
        let (stem, _) = file.rsplit_once('.')?;
        let rest = stem.strip_prefix(&format!(
            "Blood of Zeus (2020) - S{season:02}E{number:02} - "
        ))?;
        // A release's optional numeric field is never used to infer order.
        let title = match rest.split_once(" - ") {
            Some((v, t)) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => t,
            _ => rest,
        };
        let title = title.split_once('[').map_or(title, |(t, _)| t);
        let normalized = normalize_title(&title.replace('&', " and "));
        if format!("{:x}", Sha256::digest(normalized.as_bytes())) != *expected {
            return None;
        }
    }
    Some(*id)
}

#[test]
fn reviewed_edition_requires_consensus_and_exact_title_position_and_folder() {
    use serde_json::json;
    let fixture="/fixture/Blood of Zeus (2020) {tvdb-361140}/Season 02/Blood of Zeus (2020) - S02E02 - 010 - Weights and Measures [HD].mkv";
    let make = |name: &str| {
        serde_json::from_value::<Item>(json!({"ratingKey":"12","title":"Episode 2","index":2,"parentIndex":2,"Media":[{"Part":[{"file":name}]}]})).unwrap()
    };
    let mut item = make(fixture);
    assert_eq!(identify(&item), Some(11595235));
    assert_eq!(
        identify(&make(
            &fixture.replace("361140", "473467").replace("and", "&")
        )),
        Some(11595235)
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
