use ::entity::prelude::*;
use sea_orm::{DatabaseConnection, DbErr, EntityTrait};

pub fn normalize_title(title: &str) -> String {
    title
        .to_lowercase()
        .replace('×', "x")
        .replace(['’', '\''], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) async fn catalog(db: &DatabaseConnection) -> Result<super::matching::Catalog, DbErr> {
    use ::entity::anidb_title::Column;
    use sea_orm::QuerySelect;
    let mut catalog = super::matching::Catalog::default();
    let titles = AnidbTitle::find()
        .select_only()
        .columns([Column::AnimeId, Column::Title, Column::TitleType])
        .into_tuple::<(i32, String, TitleType)>()
        .all(db)
        .await?;
    for (id, name, kind) in titles {
        if kind == TitleType::Short {
            catalog.add_short(&name, id);
        } else {
            catalog.add_title(&name, id);
        }
    }
    Ok(catalog)
}
