//! 公開中のカテゴリ（tags の行）の一覧。

use serde::Deserialize;
use verbivium_core::category::{Alias, Category};
use worker::D1Database;

use crate::http::{Result, rows};

pub struct Categories {
    pub list: Vec<Category>,
    /// `list` と同じ順の tags.id。
    pub ids: Vec<i64>,
}

pub async fn load(db: &D1Database) -> Result<Categories> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        slug: String,
        name: String,
        alias_of: Option<i64>,
        parent_id: Option<i64>,
    }
    // 別名は、統合先が公開なら使える
    let found: Vec<Row> = rows(
        db,
        "SELECT t.id, t.slug, t.name, t.alias_of, t.parent_id FROM tags t LEFT JOIN tags c ON c.id = t.alias_of \
         WHERE CASE WHEN t.alias_of IS NULL THEN t.status ELSE c.status END = 'public' ORDER BY t.id",
        &[],
    )
    .await?;
    let (aliases, canonical): (Vec<Row>, Vec<Row>) =
        found.into_iter().partition(|row| row.alias_of.is_some());
    let ids: Vec<i64> = canonical.iter().map(|row| row.id).collect();
    let position = |id: i64| ids.binary_search(&id).ok();
    let mut list: Vec<Category> = canonical
        .into_iter()
        .map(|row| Category {
            slug: row.slug,
            name: row.name,
            parent: row.parent_id.and_then(position),
            aliases: Vec::new(),
        })
        .collect();
    for alias in aliases {
        if let Some(index) = alias.alias_of.and_then(position) {
            list[index].aliases.push(Alias {
                slug: alias.slug,
                name: alias.name,
            });
        }
    }
    Ok(Categories { list, ids })
}
