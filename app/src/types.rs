use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Represents a type of episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EpisodeType {
    Canon,
    Filler,
    Mixed,
    AnimeCanon,
    Unknown,
}

#[cfg(feature = "ssr")]
impl From<EpisodeType> for ::entity::episode::EpisodeType {
    fn from(ep_type: EpisodeType) -> Self {
        match ep_type {
            EpisodeType::Canon => ::entity::episode::EpisodeType::Canon,
            EpisodeType::Filler => ::entity::episode::EpisodeType::Filler,
            EpisodeType::Mixed => ::entity::episode::EpisodeType::MixedCanon,
            EpisodeType::AnimeCanon => ::entity::episode::EpisodeType::AnimeCanon,
            _ => ::entity::episode::EpisodeType::Unknown,
        }
    }
}

impl EpisodeType {
    pub fn group(self) -> Self {
        if self == Self::AnimeCanon {
            Self::Canon
        } else {
            self
        }
    }

    pub fn collection_eligible(self, season: Option<i32>) -> bool {
        season != Some(0) && matches!(self.group(), Self::Canon | Self::Mixed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Canon => "Canon",
            Self::AnimeCanon => "Anime canon",
            Self::Mixed => "Mixed",
            Self::Filler => "Filler",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Episode {
    pub season: Option<i32>,
    pub number: Option<i32>,
    pub absolute: Option<i32>,
    /// Plex supplied a unique public episode ID. This says nothing about guide order.
    #[serde(default)]
    pub plex_identified: bool,
    /// An unconfirmed AniDB series and episode, independent of guide order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anidb_hint: Option<(i32, i32)>,
    pub title: String,
    pub kind: EpisodeType,
    pub airdate: Option<NaiveDate>,
    pub minutes: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<MediaFile>,
}

/// One playable part of a Plex episode. Server paths stay private.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MediaFile {
    pub name: Option<String>,
    pub details: Vec<(String, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SeasonGuide {
    pub season: i32,
    pub slug: String,
    pub title: String,
    pub first: i32,
    pub last: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpisodeReview {
    pub token: String,
    pub season: i32,
    pub number: i32,
    pub target: i32,
    pub title: String,
    pub guide_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_at: Option<i32>,
    pub date: NaiveDate,
    pub guide_date: NaiveDate,
    pub kind: EpisodeType,
    pub exception: bool,
    pub approved: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    /// Suggested primary AniDB ID and corroborating TVDB series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anidb_link: Option<(i32, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_order: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<EpisodeReview>,
    #[serde(default)]
    pub season_guides: Vec<SeasonGuide>,
    #[serde(default)]
    pub suggestion: Option<(i32, String)>,
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub guide_art: Option<String>,
    pub slug: Option<String>,
    pub total: usize,
    pub eligible: usize,
    pub plex: bool,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Library {
    pub shows: Vec<Summary>,
    pub configured: bool,
    pub synced: Option<String>,
    pub job: Job,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub running: bool,
    pub error: bool,
    pub message: String,
}

/// Public configuration only. Connection credentials stay on the server.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub plex_configured: bool,
    pub webhook_enabled: bool,
    pub home_ttl_seconds: u64,
    pub tag_ttl_seconds: u64,
}
