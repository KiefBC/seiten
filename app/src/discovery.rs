use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalendarRange {
    Week(chrono::NaiveDate),
    Premieres,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Broadcast {
    pub id: u32,
    pub library_id: String,
    pub season: Option<u32>,
    pub premiere: bool,
    pub finale: bool,
    pub when: Airtime,
}

// An announced date with no airtime has no timezone to convert.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Airtime {
    Episode {
        number: u32,
        at: chrono::DateTime<chrono::Utc>,
    },
    Premiere(chrono::NaiveDate),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Discovery {
    pub upcoming: Vec<Pick>,
    pub recommendations: Vec<Pick>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pick {
    pub id: u32,
    pub title: String,
    pub image: Option<String>,
    pub score: Option<u8>,
    pub reason: String,
    pub airing: Option<(u32, i64)>,
    pub library_id: Option<String>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct ShowInfo {
    pub links: Vec<(String, String)>,
    pub score: Option<u8>,
    pub image: Option<String>,
    pub genres: Vec<String>,
    pub studio: Option<String>,
    pub description: Option<String>,
}
