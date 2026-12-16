//! 投稿・取り下げ・通報・管理。

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use verbivium_core::release::hex;
use verbivium_core::{MAX_TAGS_PER_WORD, Pos, Word, looks_private, normalize_tag};
use worker::{D1Database, Env, Fetch, Headers, Method, Request, RequestInit, Response};

use crate::http::{
    ApiError, Result, encode, execute, number, private_json, random_bytes, row, rows, statement,
    text,
};

pub const TERMS_VERSION: &str = "2026-12-draft";
/// 匿名の 1 回の送信の上限と、投稿元ごとの 24 時間の上限。
pub const MAX_BATCH: usize = 1000;
const MAX_PER_DAY: i64 = 3000;
const MAX_BODY: usize = 1024 * 1024;

pub const NEXT_CHECK: &str = "strftime('%Y-%m-%dT00:00:00Z','now','+1 day','weekday 1')";
pub const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";
/// 前後を比べる時刻。秒では同じになるので、ミリ秒まで持つ。
pub const PRECISE_NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

async fn body<T: serde::de::DeserializeOwned>(req: &mut Request) -> Result<T> {
    let headers = req.headers();
    let json_type = headers
        .get("Content-Type")?
        .is_some_and(|v| v.split(';').next().unwrap_or_default().trim() == "application/json");
    if !json_type {
        return Err(ApiError::new(
            415,
            "unsupported_media_type",
            "application/json だけを受け付けます",
        ));
    }
    let declared: usize = headers
        .get("Content-Length")?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let too_large = || ApiError::new(413, "invalid_request", "本文が大きすぎます");
    if declared > MAX_BODY {
        return Err(too_large());
    }
    let text = req.text().await?;
    if text.len() > MAX_BODY {
        return Err(too_large());
    }
    serde_json::from_str(&text)
        .map_err(|_| ApiError::new(400, "invalid_request", "本文の形が正しくありません"))
}

fn secret(env: &Env, name: &str) -> Result<String> {
    env.secret(name)
        .map(|s| s.to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::new(503, "unavailable", "この操作はまだ使えません"))
}

/// 投稿元は、IP アドレスそのものではなく鍵付きハッシュで記録する。
pub fn source_hash(req: &Request, env: &Env) -> Result<String> {
    let ip = req.headers().get("CF-Connecting-IP")?.unwrap_or_default();
    let mut mac = Hmac::<Sha256>::new_from_slice(secret(env, "IP_HASH_KEY")?.as_bytes())
        .map_err(|_| ApiError::new(500, "internal", "鍵が使えません"))?;
    mac.update(ip.as_bytes());
    Ok(hex(&mac.finalize().into_bytes()))
}

async fn verify_human(env: &Env, token: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Verdict {
        success: bool,
    }
    let payload = json!({"secret": secret(env, "TURNSTILE_SECRET")?, "response": token});
    let headers = Headers::new();
    headers.set("Content-Type", "application/json")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(text(&payload.to_string())));
    let request = Request::new_with_init(
        "https://challenges.cloudflare.com/turnstile/v0/siteverify",
        &init,
    )?;
    let verdict: Verdict = Fetch::Request(request).send().await?.json().await?;
    if verdict.success {
        Ok(())
    } else {
        Err(ApiError::new(
            403,
            "verification_failed",
            "人の操作の確認に失敗しました。画面を読み直してください",
        ))
    }
}

#[derive(Deserialize)]
struct Submission {
    words: Vec<SubmittedWord>,
    terms_version: String,
    turnstile_token: String,
    #[serde(default)]
    via: String,
}

#[derive(Deserialize)]
struct SubmittedWord {
    reading: String,
    surface: String,
    pos: Pos,
    tags: Vec<String>,
}

#[derive(Serialize)]
struct Stored {
    idx: usize,
    reading: String,
    surface: String,
    pos: &'static str,
    tags: String,
    code: Option<&'static str>,
}

/// 機械検査。使えない語は理由を付けて記録し、内容は残さない。
fn check(index: usize, word: &SubmittedWord) -> Stored {
    let checked = (|| {
        if looks_private(&word.surface) || looks_private(&word.reading) {
            return Err("personal_info");
        }
        let normalized =
            Word::normalized(&word.reading, &word.surface, word.pos).map_err(|_| "invalid_word")?;
        if word.tags.is_empty() || word.tags.len() > MAX_TAGS_PER_WORD {
            return Err("invalid_tags");
        }
        let mut tags = word
            .tags
            .iter()
            .map(|tag| normalize_tag(tag))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| "invalid_tags")?;
        tags.sort();
        tags.dedup();
        Ok((normalized, tags))
    })();
    let (reading, surface, tags, code) = match checked {
        Ok((w, tags)) => (w.reading, w.surface, tags, None),
        Err(code) => (String::new(), String::new(), Vec::new(), Some(code)),
    };
    Stored {
        idx: index,
        reading,
        surface,
        pos: word.pos.as_str(),
        tags: json!(tags).to_string(),
        code,
    }
}

pub async fn submit(req: &mut Request, env: &Env, db: &D1Database) -> Result<Response> {
    let submission: Submission = body(req).await?;
    if submission.terms_version != TERMS_VERSION {
        return Err(ApiError::invalid(
            "規約が更新されました。画面を読み直してください",
        ));
    }
    if submission.words.is_empty() || submission.words.len() > MAX_BATCH {
        return Err(ApiError::invalid(format!(
            "1 回の送信は 1〜{MAX_BATCH} 語です"
        )));
    }
    verify_human(env, &submission.turnstile_token).await?;
    let source = source_hash(req, env)?;
    #[derive(Deserialize)]
    struct Count {
        n: i64,
    }
    let used: Option<Count> = row(
        db,
        "SELECT COUNT(*) AS n FROM submissions WHERE source_hash = ?1 AND created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day')",
        &[text(&source)],
    )
    .await?;
    if used.map_or(0, |c| c.n) + submission.words.len() as i64 > MAX_PER_DAY {
        return Err(ApiError::new(
            429,
            "rate_limited",
            "投稿の上限に達しました。時間を置いてください",
        ));
    }

    let stored: Vec<Stored> = submission
        .words
        .iter()
        .enumerate()
        .map(|(i, w)| check(i, w))
        .collect();
    let batch_id = hex(&random_bytes::<16>()?);
    let token = encode(&random_bytes::<32>()?);
    let via: String = submission
        .via
        .chars()
        .filter(|c| !c.is_control())
        .take(50)
        .collect();
    let items = serde_json::to_string(&stored)
        .map_err(|_| ApiError::new(500, "internal", "保存できません"))?;
    // 1 つの文にまとめるので、全部入るか、何も入らないかになる
    execute(
        db,
        &format!(
            "INSERT INTO submissions (batch_id, idx, source_hash, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, reject_code, via, created_at) \
             SELECT ?1, json_extract(value, '$.idx'), ?2, ?3, json_extract(value, '$.reading'), json_extract(value, '$.surface'), json_extract(value, '$.pos'), json_extract(value, '$.tags'), ?4, \
             CASE WHEN json_extract(value, '$.code') IS NULL THEN 'queued' ELSE 'rejected' END, json_extract(value, '$.code'), ?5, {NOW} FROM json_each(?6)"
        ),
        &[
            text(&batch_id),
            text(&source),
            text(&hex(&Sha256::digest(token.as_bytes()))),
            text(TERMS_VERSION),
            text(&via),
            text(&items),
        ],
    )
    .await?;
    #[derive(Deserialize)]
    struct Next {
        at: String,
    }
    let next: Option<Next> = row(db, &format!("SELECT {NEXT_CHECK} AS at"), &[]).await?;
    let rejected: Vec<Value> = stored
        .iter()
        .filter_map(|s| s.code.map(|code| json!({"index": s.idx, "code": code})))
        .collect();
    private_json(
        201,
        &json!({
            "batch_id": batch_id,
            "withdraw_token": token,
            "queued": stored.len() - rejected.len(),
            "rejected": rejected,
            "next_check_at": next.map(|n| n.at),
        }),
    )
}

#[derive(Deserialize)]
struct StatusRow {
    idx: i64,
    status: String,
    reject_code: Option<String>,
    word_id: Option<i64>,
    created_at: String,
    tag: Option<String>,
    version: Option<i64>,
    next_check_at: String,
}

pub async fn status(db: &D1Database, batch_id: &str) -> Result<Response> {
    // 公開された版は、検査の後に最初に作られた版
    let published = "FROM json_each(s.tags) j JOIN tags t ON t.slug = j.value AND t.status = 'public' JOIN tag_releases r ON r.tag_id = t.id AND r.snapshot_at >= s.checked_at WHERE s.status = 'accepted' ORDER BY r.version LIMIT 1";
    let found: Vec<StatusRow> = rows(
        db,
        &format!("SELECT idx, status, reject_code, word_id, created_at, (SELECT t.slug {published}) AS tag, (SELECT r.version {published}) AS version, {NEXT_CHECK} AS next_check_at FROM submissions s WHERE batch_id = ?1 ORDER BY idx"),
        &[text(batch_id)],
    )
    .await?;
    let first = found.first().ok_or_else(ApiError::not_found)?;
    let (created_at, next_check_at) = (first.created_at.clone(), first.next_check_at.clone());
    let items: Vec<Value> = found
        .into_iter()
        .map(|s| {
            let status = if s.status == "held" {
                "queued"
            } else {
                &s.status
            };
            let mut item = json!({"index": s.idx, "status": status});
            if let Some(code) = s.reject_code {
                item["code"] = json!(code);
            }
            if let (true, Some(id)) = (status == "accepted", s.word_id) {
                item["word_id"] = json!(id.to_string());
            }
            if let (Some(tag), Some(version)) = (s.tag, s.version) {
                item["published"] = json!({"tag": tag, "version": version});
            }
            item
        })
        .collect();
    private_json(
        200,
        &json!({"batch_id": batch_id, "created_at": created_at, "next_check_at": next_check_at, "items": items}),
    )
}

/// 利用者の投稿で付いたタグのうち、残る投稿が無くなったもの。
const ORPHANED: &str = "word_tags.source_id = 1 AND word_tags.removed_at IS NULL \
AND (word_tags.word_id, word_tags.tag_id) IN (SELECT w.word_id, COALESCE(t.alias_of, t.id) FROM submissions w, json_each(w.tags) k JOIN tags t ON t.slug = k.value \
WHERE w.batch_id = ?1 AND w.status = 'withdrawn' AND w.word_id IS NOT NULL) \
AND NOT EXISTS (SELECT 1 FROM submissions s, json_each(s.tags) j JOIN tags g ON g.slug = j.value \
WHERE s.word_id = word_tags.word_id AND s.status = 'accepted' AND COALESCE(g.alias_of, g.id) = word_tags.tag_id)";

pub async fn withdraw(req: &mut Request, db: &D1Database, batch_id: &str) -> Result<Response> {
    let token = req
        .headers()
        .get("Authorization")?
        .and_then(|v| v.strip_prefix("Bearer ").map(str::to_string))
        .unwrap_or_default();
    #[derive(Deserialize)]
    struct Stored {
        withdraw_token_hash: String,
    }
    let stored: Stored = row(
        db,
        "SELECT withdraw_token_hash FROM submissions WHERE batch_id = ?1 LIMIT 1",
        &[text(batch_id)],
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    if stored.withdraw_token_hash != hex(&Sha256::digest(token.as_bytes())) {
        return Err(ApiError::new(
            401,
            "invalid_token",
            "取り下げ用の鍵が違います",
        ));
    }
    #[derive(Deserialize)]
    struct Body {
        items: Option<Vec<i64>>,
    }
    let request: Body = body(req).await?;
    let items = request
        .items
        .map_or_else(|| "null".to_string(), |i| json!(i).to_string());
    let batch = [text(batch_id)];
    db.batch(vec![
        statement(
            db,
            "UPDATE submissions SET status = 'withdrawn' WHERE batch_id = ?1 AND status IN ('queued', 'held', 'accepted') AND (?2 = 'null' OR idx IN (SELECT value FROM json_each(?2)))",
            &[text(batch_id), text(&items)],
        )?,
        statement(
            db,
            &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE {ORPHANED})"),
            &batch,
        )?,
        statement(
            db,
            &format!("UPDATE word_tags SET removed_at = {NOW}, removed_reason = 'withdrawn' WHERE {ORPHANED}"),
            &batch,
        )?,
        statement(
            db,
            &format!(
                "UPDATE word_sources SET removed_at = {NOW}, removed_reason = 'withdrawn' WHERE source_id = 1 AND removed_at IS NULL \
                 AND word_id IN (SELECT word_id FROM submissions WHERE batch_id = ?1 AND status = 'withdrawn' AND word_id IS NOT NULL) \
                 AND NOT EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = word_sources.word_id AND wt.source_id = 1 AND wt.removed_at IS NULL)"
            ),
            &batch,
        )?,
        // 取り下げた内容は残さない（上の文がタグを読むので、最後に消す）
        statement(
            db,
            "UPDATE submissions SET reading = '', surface = '', tags = '[]' WHERE batch_id = ?1 AND status = 'withdrawn'",
            &batch,
        )?,
    ])
    .await?;
    status(db, batch_id).await
}

pub async fn report(req: &mut Request, env: &Env, db: &D1Database) -> Result<Response> {
    #[derive(Deserialize)]
    struct Body {
        word_id: String,
        reason: String,
        turnstile_token: String,
    }
    let report: Body = body(req).await?;
    let word_id: i64 = report
        .word_id
        .parse()
        .map_err(|_| ApiError::invalid("word_id が正しくありません"))?;
    let reason = report.reason.trim();
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(ApiError::invalid("理由は 1〜500 文字で入力してください"));
    }
    verify_human(env, &report.turnstile_token).await?;
    let source = source_hash(req, env)?;
    #[derive(Deserialize)]
    struct Id {
        #[allow(dead_code)]
        id: i64,
    }
    row::<Id>(db, "SELECT id FROM words WHERE id = ?1", &[number(word_id)])
        .await?
        .ok_or_else(ApiError::not_found)?;
    // 同じ投稿元の同じ語への通報は 1 件にする
    execute(
        db,
        &format!("INSERT INTO reports (word_id, reason, source_hash, created_at) SELECT ?1, ?2, ?3, {NOW} WHERE NOT EXISTS (SELECT 1 FROM reports WHERE word_id = ?1 AND source_hash = ?3 AND status = 'open')"),
        &[number(word_id), text(reason), text(&source)],
    )
    .await?;
    private_json(201, &json!({"ok": true}))
}

fn authorize_admin(req: &Request, env: &Env) -> Result<()> {
    let expected = secret(env, "ADMIN_TOKEN")?;
    if expected.len() < 32 {
        return Err(ApiError::new(
            503,
            "unavailable",
            "この操作はまだ使えません",
        ));
    }
    let given = req.headers().get("Authorization")?.unwrap_or_default();
    let given = given.strip_prefix("Bearer ").unwrap_or_default();
    // ハッシュ同士を比べ、一致した長さが時間に出ないようにする
    if Sha256::digest(given.as_bytes()) == Sha256::digest(expected.as_bytes()) {
        Ok(())
    } else {
        Err(ApiError::new(401, "invalid_token", "管理者の鍵が違います"))
    }
}

async fn set_hidden(db: &D1Database, id: &str, hidden: bool) -> Result<Response> {
    let id: i64 = id.parse().map_err(|_| ApiError::not_found())?;
    let value = if hidden { NOW } else { "NULL" };
    db.batch(vec![
        statement(db, &format!("UPDATE words SET hidden_at = {value}, hidden_reason = CASE WHEN ?2 THEN 'report' END WHERE id = ?1"), &[number(id), number(hidden.into())])?,
        statement(db, &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE word_id = ?1)"), &[number(id)])?,
        statement(db, "UPDATE reports SET status = 'closed' WHERE word_id = ?1", &[number(id)])?,
    ])
    .await?;
    private_json(200, &json!({"ok": true}))
}

pub async fn admin(req: &Request, env: &Env, db: &D1Database, path: &[&str]) -> Result<Response> {
    authorize_admin(req, env)?;
    let post = req.method() == Method::Post;
    match path {
        ["pending"] if !post => {
            let tags: Vec<Value> = rows(
                db,
                "SELECT slug, created_at FROM tags WHERE status = 'pending' ORDER BY id LIMIT 200",
                &[],
            )
            .await?;
            let reports: Vec<Value> = rows(db, "SELECT r.word_id, r.reason, r.created_at, w.reading, w.surface FROM reports r JOIN words w ON w.id = r.word_id WHERE r.status = 'open' ORDER BY r.id LIMIT 200", &[]).await?;
            private_json(200, &json!({"tags": tags, "reports": reports}))
        }
        ["tags", slug, "approve"] if post => {
            let slug = crate::http::percent_decode(slug).ok_or_else(ApiError::not_found)?;
            execute(db, &format!("UPDATE tags SET status = 'public', dirty = dirty + 1, updated_at = {NOW} WHERE slug = ?1 AND status = 'pending'"), &[text(&slug)]).await?;
            private_json(200, &json!({"ok": true}))
        }
        ["words", id, "hide"] if post => set_hidden(db, id, true).await,
        ["words", id, "unhide"] if post => set_hidden(db, id, false).await,
        _ => Err(ApiError::not_found()),
    }
}
