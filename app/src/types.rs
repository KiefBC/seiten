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
pub struct AlternateOrder {
    pub year: i32,
    pub tvdb: String,
    pub tmdb: String,
    pub local: (i32, i32),
    pub maze: (i32, i32),
    pub previous: i32,
    pub next: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClassificationPreview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate: Option<AlternateOrder>,
    pub slug: Option<String>,
    pub checked: Option<String>,
    pub number: Option<i32>,
    pub last: Option<i32>,
    pub maze: Option<String>,
    pub raw: Option<String>,
    pub proposed: Option<EpisodeType>,
    pub strict: bool,
    pub supported: bool,
    pub aired: bool,
    pub addition: bool,
    pub discrepancy: bool,
    pub cached: bool,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LabelReview {
    #[serde(default)]
    pub accepted: Option<String>,
    pub accepted_evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<ClassificationPreview>,
    #[serde(default)]
    pub dismissed: bool,
    #[serde(default)]
    pub undo: bool,
    #[serde(default)]
    pub file_title_identified: bool,
    pub token: Option<String>,
    pub automatic: EpisodeType,
    pub manual: Option<EpisodeType>,
    pub conflict: Option<LabelConflict>,
    pub stale: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LabelConflict {
    pub explanation: String,
    pub guide: String,
    pub dissent: String,
}

impl LabelReview {
    pub fn alternate_pending(&self) -> bool {
        self.can_accept() && self.preview.as_ref().is_some_and(|p| p.alternate.is_some())
    }

    pub fn can_accept(&self) -> bool {
        !self.stale
            && !self.dismissed
            && self.manual.is_none()
            && self.conflict.is_none()
            && self.accepted.is_none()
            && self.preview.as_ref().is_some_and(|p| {
                !p.cached && p.proposed.is_some_and(|k| k != self.automatic) && p.supported
            })
    }

    pub fn pending(&self) -> bool {
        self.stale || (!self.dismissed && self.manual.is_none() && self.conflict.is_some())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Episode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_review: Option<LabelReview>,
    pub season: Option<i32>,
    pub number: Option<i32>,
    pub absolute: Option<i32>,
    /// Plex supplied a unique public episode ID. This says nothing about guide order.
    #[serde(default)]
    pub plex_identified: bool,
    /// Reviewed secondary guide used when no primary guide is linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification_source: Option<String>,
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
    #[serde(default)]
    pub identity_reviews: usize,
    #[serde(default)]
    pub dismissed_labels: usize,
    #[serde(default)]
    pub accepted_labels: usize,
    #[serde(default)]
    pub preview_additions: usize,
    #[serde(default)]
    pub preview_discrepancies: usize,
    #[serde(default)]
    pub alternate_orders: usize,
    #[serde(default)]
    pub pending_labels: usize,
    #[serde(default)]
    pub manual_labels: usize,
    #[serde(default)]
    pub unknown_labels: usize,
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
    pub sonarr_enabled: bool,
    pub rescan_enabled: bool,
    pub home_ttl_seconds: u64,
    pub tag_ttl_seconds: u64,
}

/// Only safe aggregate counts and the administrator's short root identifier
/// cross the server boundary. Pending files are included in the path counts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sea_orm::FromQueryResult))]
pub struct RootStatus {
    pub id: String,
    pub state: String,
    pub last_success: Option<i64>,
    pub last_folder_check: Option<i64>,
    pub change_queue: i64,
    pub change_errors: i64,
    pub videos: i64,
    pub subtitles: i64,
    pub bytes: i64,
    pub pending: i64,
    pub suspect: i64,
    pub missing: i64,
    pub discovered: i64,
    pub probing: bool,
    pub analyzed: i64,
    pub probe_queue: i64,
    pub probe_errors: i64,
    pub hashing: bool,
    pub ed2k: bool,
    pub settled: i64,
    pub settled_bytes: i64,
    pub verified: i64,
    pub verified_bytes: i64,
    pub distinct_content: i64,
    pub compatible: i64,
    pub hash_queue: i64,
    pub hash_bytes: i64,
    pub hash_paused: i64,
    pub hash_errors: i64,
    pub hash_conflicts: i64,
    pub hash_retries: i64,
    pub reading_bytes: i64,
    pub bytes_per_second: i64,
    pub due_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sea_orm::FromQueryResult))]
pub struct MediaTrack {
    pub stream_index: i64,
    pub kind: String,
    pub codec: Option<String>,
    pub codec_profile: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub pixel_format: Option<String>,
    pub bit_depth: Option<i64>,
    pub depth_inferred: Option<bool>,
    pub primaries: Option<String>,
    pub transfer: Option<String>,
    pub matrix: Option<String>,
    pub hdr_metadata: Option<String>,
    pub channels: Option<i64>,
    pub layout: Option<String>,
    pub language_tag: Option<String>,
    pub language: Option<String>,
    pub is_default: Option<bool>,
    pub forced: Option<bool>,
    pub commentary: Option<bool>,
    pub title_hint: Option<String>,
}

pub const MEDIA_PAGE: u32 = 8;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaDetails {
    pub label: String,
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    pub size: i64,
    pub issue: Option<String>,
    pub tracks: Vec<MediaTrack>,
    pub sidecars: i64,
    pub ambiguous: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum HashAction {
    Start,
    Force,
    Pause,
    Resume,
    Retry,
    Cancel,
}

#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditFilter {
    #[default]
    All,
    Reported,
    Reviewed,
    Conflict,
    Ambiguous,
    Incomplete,
    Unlinked,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LinkAction {
    Accept(i64),
    Reject(i64),
    Assign(Vec<String>),
    Undo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Review {
    pub content: String,
    pub token: String,
    pub action: LinkAction,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaAudit {
    pub configured: bool,
    pub checked_at: Option<i64>,
    pub unavailable: bool,
    pub locations: usize,
    pub unique: usize,
    pub denominator: usize,
    pub reported: usize,
    pub reviewed: usize,
    pub unlinked: usize,
    pub incomplete: usize,
    pub alternate_versions: usize,
    pub editions: usize,
    pub repeated: usize,
    /// Multiple Plex references can point at the same observed video path.
    pub matched: usize,
    pub matched_paths: usize,
    pub unverified_paths: usize,
    pub stale_references: usize,
    pub unsupported: usize,
    pub unmatched: usize,
    pub ambiguous: usize,
    pub conflicts: usize,
    pub stale: usize,
    pub total: usize,
    pub rows: Vec<AuditRow>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuditRow {
    pub id: String,
    pub token: String,
    pub copies: usize,
    pub locations: Vec<String>,
    pub bytes: i64,
    pub status: AuditFilter,
    pub decision: String,
    pub reviewed_stories: Vec<String>,
    pub options: Vec<AuditOption>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditOption {
    pub ordinal: i64,
    pub label: String,
    pub stories: Vec<String>,
    pub part: i64,
    pub parts: i64,
    pub eligible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnlistedKind {
    Episode,
    Special,
    Extra,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnlistedFilter {
    All,
    Pending,
    Reviewed,
    Kind(UnlistedKind),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnlistedReview {
    pub location: String,
    pub token: String,
    pub category: Option<UnlistedKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnlistedRow {
    pub location: String,
    pub token: String,
    pub label: String,
    pub show_hint: Option<String>,
    pub bytes: i64,
    pub suggestion: UnlistedKind,
    pub reason: String,
    pub category: Option<UnlistedKind>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct UnlistedPage {
    pub current: bool,
    pub total: usize,
    pub reviewed: usize,
    pub bytes: i64,
    pub held: i64,
    pub unresolved: i64,
    pub page: u32,
    pub matches: usize,
    pub rows: Vec<UnlistedRow>,
}

impl UnlistedKind {
    pub const ALL: [Self; 4] = [Self::Episode, Self::Special, Self::Extra, Self::Unknown];
    pub fn code(self) -> &'static str {
        match self {
            Self::Episode => "episode",
            Self::Special => "special",
            Self::Extra => "extra",
            Self::Unknown => "unknown",
        }
    }
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct IdentityReview {
    pub title: String,
    pub explanation: String,
    pub token: String,
    pub records: Vec<(String, String)>,
    pub choices: Vec<String>,
    pub accepted: Option<String>,
    pub dismissed: bool,
    pub manual_series: bool,
    pub manual_episode: bool,
    pub stale: bool,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct IdentityPreview {
    pub reviews: Vec<IdentityReview>,
    pub series: Vec<(String, String)>,
    pub observed: usize,
    pub messages: Vec<String>,
    pub providers: Vec<(String, String)>,
    pub episodes: Vec<String>,
}
