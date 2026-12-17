//! ログインした利用者の、登録した単語とアカウント。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use worker::{D1Database, Request, Response};

use crate::auth::{self, User};
use crate::http::{
    ApiError, Result, decode_cursor, encode, number, private_json, row, rows, statement, text,
};
use crate::write;

pub async fn get(req: &Request, db: &D1Database, path: &[&str]) -> Result<Response> {
    if path.is_empty() {
        let me = match auth::current(req, db).await? {
            Some(user) => {
                json!({"logged_in": true, "created_at": user.created_at, "user_key": user.key()})
            }
            None => json!({"logged_in": false}),
        };
        return private_json(200, &me);
    }
    let user = auth::require(req, db).await?;
    match path {
        ["submissions"] => list(req, db, &user).await,
        ["submissions", batch] => {
            owned(db, &user, batch).await?;
            private_json(200, &detail(db, batch).await?)
        }
        _ => Err(ApiError::not_found()),
    }
}

/// 一覧で 1 回に返す受付の数。
const PAGE: usize = 100;

/// 受付を見分けるためのタグの数の上限と、タグを探す語の数（受付の先頭から）。
const TAGS_PER_BATCH: usize = 20;
const TAG_WORDS: usize = 1000;

fn json_list<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> std::result::Result<Vec<String>, D::Error> {
    let list = String::deserialize(value)?;
    serde_json::from_str(&list).map_err(serde::de::Error::custom)
}

/// 受付ごとの件数を新しい順に返す。`before` に前の応答の `next` を入れると続きになる。
/// 保留は、公開の状態の API に合わせて検査待ちに数える。
async fn list(req: &Request, db: &D1Database, user: &User) -> Result<Response> {
    #[derive(Deserialize, Serialize)]
    struct Batch {
        /// 受付の最初の行の id。続きの起点で、そのままは返さない。
        #[serde(skip_serializing)]
        first_id: i64,
        batch_id: String,
        created_at: String,
        total: i64,
        queued: i64,
        accepted: i64,
        rejected: i64,
        withdrawn: i64,
        /// 先頭の 3 語の表記。内容を消した語は含めない。
        #[serde(deserialize_with = "json_list")]
        words: Vec<String>,
        #[serde(default, skip_deserializing)]
        tags: Vec<String>,
    }
    let before = req
        .url()?
        .query_pairs()
        .find_map(|(key, value)| (key == "before").then(|| value.into_owned()))
        .map(|cursor| {
            decode_cursor(&cursor)?
                .parse::<i64>()
                .map_err(|_| ApiError::invalid("before が正しくありません"))
        })
        .transpose()?;
    // 次があるかを知るために、1 件多く読む。語は受付ごとに索引の順で 3 つ見つけたら止まる
    let mut items: Vec<Batch> = rows(
        db,
        "SELECT *, (SELECT json_group_array(surface) FROM (SELECT w.surface FROM submissions w WHERE w.batch_id = b.batch_id AND w.surface <> '' ORDER BY w.idx LIMIT 3)) AS words FROM (\
         SELECT MIN(id) AS first_id, batch_id, MIN(created_at) AS created_at, COUNT(*) AS total, SUM(status IN ('queued', 'held')) AS queued, SUM(status = 'accepted') AS accepted, \
         SUM(status = 'rejected') AS rejected, SUM(status = 'withdrawn') AS withdrawn FROM submissions WHERE user_id = ?1 GROUP BY batch_id HAVING MIN(id) < ?2 ORDER BY first_id DESC LIMIT ?3\
         ) b ORDER BY first_id DESC",
        &[
            text(&user.id),
            number(before.unwrap_or(i64::MAX)),
            number(PAGE as i64 + 1),
        ],
    )
    .await?;
    let more = items.len() > PAGE;
    items.truncate(PAGE);
    // タグは、ページの受付をまとめて 1 回で読む（受付の数だけ問い合わせない）
    #[derive(Deserialize)]
    struct Tag {
        batch_id: String,
        tag: String,
    }
    let batches: Vec<&str> = items.iter().map(|batch| batch.batch_id.as_str()).collect();
    let tags: Vec<Tag> = rows(
        db,
        "SELECT batch_id, tag FROM (SELECT batch_id, tag, ROW_NUMBER() OVER (PARTITION BY batch_id ORDER BY tag) AS n FROM (\
         SELECT DISTINCT s.batch_id, j.value AS tag FROM submissions s, json_each(s.tags) j WHERE s.batch_id IN (SELECT value FROM json_each(?1)) AND s.idx < ?3\
         )) WHERE n <= ?2",
        &[
            text(&json!(batches).to_string()),
            number(TAGS_PER_BATCH as i64),
            number(TAG_WORDS as i64),
        ],
    )
    .await?;
    let mut by_batch: HashMap<String, Vec<String>> = HashMap::new();
    for found in tags {
        by_batch.entry(found.batch_id).or_default().push(found.tag);
    }
    for batch in &mut items {
        batch.tags = by_batch.remove(&batch.batch_id).unwrap_or_default();
    }
    let next = items
        .last()
        .filter(|_| more)
        .map(|batch| encode(batch.first_id.to_string().as_bytes()));
    private_json(200, &json!({"items": items, "next": next}))
}

/// 他人の受付は、無いものとして扱う。
async fn owned(db: &D1Database, user: &User, batch: &str) -> Result<()> {
    row::<Value>(
        db,
        "SELECT 1 AS found FROM submissions WHERE batch_id = ?1 AND user_id = ?2 LIMIT 1",
        &[text(batch), text(&user.id)],
    )
    .await?
    .map(|_| ())
    .ok_or_else(ApiError::not_found)
}

/// 公開の状態の API の項目に、本人だけが読める内容を足す。
async fn detail(db: &D1Database, batch: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Content {
        reading: String,
        surface: String,
        pos: String,
        tags: String,
        category_request: Option<String>,
    }
    let mut status = write::status_value(db, batch).await?;
    let contents: Vec<Content> = rows(
        db,
        "SELECT reading, surface, pos, tags, category_request FROM submissions WHERE batch_id = ?1 ORDER BY idx",
        &[text(batch)],
    )
    .await?;
    if let Some(items) = status["items"].as_array_mut() {
        for (item, content) in items.iter_mut().zip(contents) {
            item["reading"] = json!(content.reading);
            item["surface"] = json!(content.surface);
            item["pos"] = json!(content.pos);
            item["tags"] = serde_json::from_str(&content.tags).unwrap_or_else(|_| json!([]));
            item["category_request"] = json!(content.category_request);
        }
    }
    Ok(status)
}

pub async fn withdraw(req: &mut Request, db: &D1Database, batch: &str) -> Result<Response> {
    let user = auth::require(req, db).await?;
    owned(db, &user, batch).await?;
    let items = write::withdraw_items(req).await?;
    write::withdraw_batch(db, batch, items).await?;
    private_json(200, &detail(db, batch).await?)
}

/// アカウントを消す。登録した語は、持ち主の無い登録として残る。
pub async fn delete(req: &Request, db: &D1Database) -> Result<Response> {
    let user = auth::require(req, db).await?;
    let id = [text(&user.id)];
    db.batch(vec![
        statement(
            db,
            "UPDATE submissions SET user_id = NULL WHERE user_id = ?1",
            &id,
        )?,
        statement(db, "DELETE FROM sessions WHERE user_id = ?1", &id)?,
        statement(db, "DELETE FROM users WHERE id = ?1", &id)?,
    ])
    .await?;
    auth::signed_out(req)
}
