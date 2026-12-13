use serde::{Deserialize, Serialize};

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
