use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use verbivium_core::category::{self, Category};
use verbivium_core::release::hex;
use verbivium_core::report::{self, Code, Kind};
use verbivium_core::{Pos, Word, looks_private, normalize_tag};
use worker::wasm_bindgen::JsValue;
use worker::{D1Database, Env, Fetch, Headers, Method, Request, RequestInit, Response};

use crate::auth;
use crate::categories;
use crate::http::{
    ApiError, Result, number, private_json, random_bytes, row, rows, statement, text,
};
use crate::jobs::{canonical, lineage, removal_statements, scope_out};

const ACCOUNT: &str = "account";

pub const TERMS_VERSION: &str = "2026-12-20.1";
const MAX_REPORTS_PER_DAY: i64 = 20;
const REPORT_REPEAT_DAYS: i64 = 30;
pub const MAX_BATCH: usize = 50_000;
const MAX_PER_DAY: i64 = 100_000;
const MAX_BODY: usize = 1024 * 1024;
const MAX_SUBMISSION_BODY: usize = 10 * MAX_BODY;
const CHUNK_WORDS: usize = 1000;
const CHUNK_BYTES: usize = 1_500_000;

pub const NEXT_CHECK: &str = "strftime('%Y-%m-%dT00:00:00Z','now','+1 day','weekday 1')";
pub const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";
pub const PRECISE_NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

async fn body<T: serde::de::DeserializeOwned>(req: &mut Request, limit: usize) -> Result<T> {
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
    if declared > limit {
        return Err(too_large());
    }
    let text = req.text().await?;
    if text.len() > limit {
        return Err(too_large());
    }
    serde_json::from_str(&text)
        .map_err(|_| ApiError::new(400, "invalid_request", "本文の形が正しくありません"))
}

pub fn secret(env: &Env, name: &str) -> Result<String> {
    env.secret(name)
        .map(|s| s.to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::new(503, "unavailable", "この操作はまだ使えません"))
}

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
    category: Option<String>,
    category_request: Option<String>,
}

#[derive(Serialize)]
struct Stored {
    idx: usize,
    reading: String,
    surface: String,
    pos: &'static str,
    tags: String,
    request: Option<String>,
    code: Option<&'static str>,
}

fn chosen(
    word: &SubmittedWord,
    categories: &[Category],
) -> std::result::Result<(Option<String>, Option<String>), &'static str> {
    let (index, request) = match (&word.category, &word.category_request) {
        (Some(slug), None) => {
            let index = normalize_tag(slug)
                .ok()
                .and_then(|slug| category::by_slug(categories, &slug))
                .ok_or("invalid_category")?;
            (Some(index), None)
        }
        (None, Some(name)) => {
            if looks_private(name) {
                return Err("personal_info");
            }
            let name = category::normalize_name(name).map_err(|_| "invalid_category")?;
            match category::find(categories, &name) {
                Some(index) => (Some(index), None),
                None => (None, Some(name)),
            }
        }
        _ => return Err("invalid_category"),
    };
    Ok((index.map(|i| categories[i].slug.clone()), request))
}

fn check(index: usize, word: &SubmittedWord, categories: &[Category]) -> Stored {
    let checked = (|| {
        if looks_private(&word.surface) || looks_private(&word.reading) {
            return Err("personal_info");
        }
        let normalized =
            Word::normalized(&word.reading, &word.surface, word.pos).map_err(|_| "invalid_word")?;
        Ok((normalized, chosen(word, categories)?))
    })();
    let (reading, surface, slug, request, code) = match checked {
        Ok((w, (slug, request))) => (w.reading, w.surface, slug, request, None),
        Err(code) => (String::new(), String::new(), None, None, Some(code)),
    };
    Stored {
        idx: index,
        reading,
        surface,
        pos: word.pos.as_str(),
        tags: json!(slug.into_iter().collect::<Vec<_>>()).to_string(),
        request,
        code,
    }
}

fn chunks(stored: &[Stored]) -> Result<Vec<String>> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut words = 0;
    for item in stored {
        let item = serde_json::to_string(item)
            .map_err(|_| ApiError::new(500, "internal", "保存できません"))?;
        if words == CHUNK_WORDS || current.len() + item.len() > CHUNK_BYTES {
            chunks.push(format!("[{current}]"));
            current.clear();
            words = 0;
        }
        if words > 0 {
            current.push(',');
        }
        current.push_str(&item);
        words += 1;
    }
    chunks.push(format!("[{current}]"));
    Ok(chunks)
}

pub async fn submit(req: &mut Request, env: &Env, db: &D1Database) -> Result<Response> {
    let user = auth::require(req, db).await?;
    let submission: Submission = body(req, MAX_SUBMISSION_BODY).await?;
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
    let categories = categories::load(db).await?.list;
    let stored: Vec<Stored> = submission
        .words
        .iter()
        .enumerate()
        .map(|(i, w)| check(i, w, &categories))
        .collect();
    let batch_id = hex(&random_bytes::<16>()?);
    let via: String = submission
        .via
        .chars()
        .filter(|c| !c.is_control())
        .take(50)
        .collect();
    let recent = "created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day') AND batch_id <> ?1";
    let room = MAX_PER_DAY - submission.words.len() as i64;
    let insert = format!(
        "INSERT INTO submissions (batch_id, idx, source_hash, withdraw_token_hash, reading, surface, pos, tags, category_request, terms_version, status, reject_code, via, created_at, user_id) \
         SELECT ?1, json_extract(value, '$.idx'), ?2, '{ACCOUNT}', json_extract(value, '$.reading'), json_extract(value, '$.surface'), json_extract(value, '$.pos'), json_extract(value, '$.tags'), json_extract(value, '$.request'), ?3, \
         CASE WHEN json_extract(value, '$.code') IS NULL THEN 'queued' ELSE 'rejected' END, json_extract(value, '$.code'), ?4, {NOW}, ?6 FROM json_each(?5) "
    );
    let first = format!(
        "{insert}WHERE EXISTS (SELECT 1 FROM users WHERE id = ?6) \
         AND (SELECT COUNT(*) FROM submissions WHERE source_hash = ?2 AND {recent}) <= {room} \
         AND (SELECT COUNT(*) FROM submissions WHERE user_id = ?6 AND {recent}) <= {room}"
    );
    let rest = format!("{insert}WHERE EXISTS (SELECT 1 FROM submissions WHERE batch_id = ?1)");
    let next = next_check(db).await?;
    let statements = chunks(&stored)?
        .iter()
        .enumerate()
        .map(|(i, items)| {
            statement(
                db,
                if i == 0 { &first } else { &rest },
                &[
                    text(&batch_id),
                    text(&source),
                    text(TERMS_VERSION),
                    text(&via),
                    text(items),
                    text(&user.id),
                ],
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let inserted = db.batch(statements).await?;
    let changed = match inserted.first() {
        Some(first) => first.meta()?.and_then(|meta| meta.changes),
        None => None,
    };
    if changed.unwrap_or(0) == 0 {
        auth::require(req, db).await?;
        return Err(ApiError::new(
            429,
            "rate_limited",
            "投稿の上限に達しました。時間を置いてください",
        ));
    }
    let rejected: Vec<Value> = stored
        .iter()
        .filter_map(|s| s.code.map(|code| json!({"index": s.idx, "code": code})))
        .collect();
    private_json(
        201,
        &json!({
            "batch_id": batch_id,
            "queued": stored.len() - rejected.len(),
            "rejected": rejected,
            "next_check_at": next,
        }),
    )
}

pub async fn next_check(db: &D1Database) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Next {
        at: String,
    }
    let next: Option<Next> = row(db, &format!("SELECT {NEXT_CHECK} AS at"), &[]).await?;
    Ok(next.map(|n| n.at))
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
    private_json(200, &status_value(db, batch_id).await?)
}

pub async fn status_value(db: &D1Database, batch_id: &str) -> Result<Value> {
    let published = "FROM json_each(s.tags) j JOIN tags a ON a.slug = j.value JOIN tags t ON t.id = COALESCE(a.alias_of, a.id) AND t.status = 'public' JOIN tag_releases r ON r.tag_id = t.id AND r.snapshot_at >= s.checked_at \
WHERE s.status = 'accepted' AND (a.alias_of IS NULL OR EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = s.word_id AND wt.tag_id = t.id AND substr(wt.added_at, 1, 19) <= substr(r.snapshot_at, 1, 19))) ORDER BY r.version LIMIT 1";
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
    Ok(
        json!({"batch_id": batch_id, "created_at": created_at, "next_check_at": next_check_at, "items": items}),
    )
}

fn orphaned() -> String {
    format!(
        "word_tags.source_id = 1 AND word_tags.removed_at IS NULL \
         AND word_tags.word_id IN (SELECT word_id FROM submissions WHERE batch_id = ?1) \
         AND (word_tags.word_id, (SELECT COALESCE(alias_of, id) FROM tags WHERE id = word_tags.tag_id)) IN (SELECT w.word_id, c.id FROM submissions w, json_each(w.tags) k JOIN tags t ON t.slug = k.value \
         JOIN tags c ON c.id IN (COALESCE(t.alias_of, t.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(t.alias_of, t.id))) \
         WHERE w.batch_id = ?1 AND w.status = 'withdrawn' AND w.word_id IS NOT NULL) \
         AND NOT {}",
        accepted_post_in("word_tags.word_id", &canonical("word_tags.tag_id"))
    )
}

fn accepted_post_in(word: &str, tag: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM submissions s, json_each(s.tags) j JOIN tags g ON g.slug = j.value \
         WHERE s.word_id = {word} AND s.status = 'accepted' AND {tag} IN (COALESCE(g.alias_of, g.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(g.alias_of, g.id))))"
    )
}

fn accepted_post(word: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM submissions s WHERE s.word_id = {word} AND s.status = 'accepted')"
    )
}

pub async fn withdraw(req: &mut Request, db: &D1Database, batch_id: &str) -> Result<Response> {
    let token = req
        .headers()
        .get("Authorization")?
        .and_then(|v| v.strip_prefix("Bearer ").map(str::to_string))
        .unwrap_or_default();
    #[derive(Deserialize)]
    struct Stored {
        user_id: Option<String>,
        withdraw_token_hash: String,
    }
    let stored: Stored = row(
        db,
        "SELECT user_id, withdraw_token_hash FROM submissions WHERE batch_id = ?1 LIMIT 1",
        &[text(batch_id)],
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    if stored.user_id.is_some()
        || stored.withdraw_token_hash == ACCOUNT
        || stored.withdraw_token_hash != hex(&Sha256::digest(token.as_bytes()))
    {
        return Err(ApiError::new(
            401,
            "invalid_token",
            "取り下げ用の鍵が違います",
        ));
    }
    let items = withdraw_items(req).await?;
    withdraw_batch(db, batch_id, items).await?;
    status(db, batch_id).await
}

pub async fn withdraw_items(req: &mut Request) -> Result<Option<Vec<i64>>> {
    #[derive(Deserialize)]
    struct Body {
        items: Option<Vec<i64>>,
    }
    Ok(body::<Body>(req, MAX_BODY).await?.items)
}

pub async fn withdraw_batch(
    db: &D1Database,
    batch_id: &str,
    items: Option<Vec<i64>>,
) -> Result<()> {
    let items = items.map_or_else(|| "null".to_string(), |i| json!(i).to_string());
    let batch = [text(batch_id)];
    let orphaned = orphaned();
    db.batch(vec![
        statement(
            db,
            "UPDATE submissions SET status = 'withdrawn' WHERE batch_id = ?1 AND status IN ('queued', 'held', 'accepted') AND (?2 = 'null' OR idx IN (SELECT value FROM json_each(?2)))",
            &[text(batch_id), text(&items)],
        )?,
        statement(
            db,
            &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE {orphaned})"),
            &batch,
        )?,
        statement(
            db,
            &format!("UPDATE word_tags SET removed_at = {NOW}, removed_reason = 'withdrawn' WHERE {orphaned}"),
            &batch,
        )?,
        statement(
            db,
            &format!(
                "UPDATE word_sources SET removed_at = {NOW}, removed_reason = 'withdrawn' WHERE source_id = 1 AND removed_at IS NULL \
                 AND word_id IN (SELECT word_id FROM submissions WHERE batch_id = ?1 AND status = 'withdrawn' AND word_id IS NOT NULL) \
                 AND NOT EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = word_sources.word_id AND wt.source_id = 1 AND wt.removed_at IS NULL) \
                 AND NOT {}",
                accepted_post("word_sources.word_id")
            ),
            &batch,
        )?,
        statement(
            db,
            "UPDATE submissions SET reading = '', surface = '', tags = '[]', category_request = NULL WHERE batch_id = ?1 AND status = 'withdrawn'",
            &batch,
        )?,
    ])
    .await?;
    Ok(())
}

pub async fn report(req: &mut Request, env: &Env, db: &D1Database) -> Result<Response> {
    #[derive(Deserialize)]
    struct Body {
        word_id: String,
        kind: Option<String>,
        tag: Option<String>,
        detail: Option<String>,
        reason: Option<String>,
        turnstile_token: String,
    }
    let report: Body = body(req, MAX_BODY).await?;
    let word_id: i64 = report
        .word_id
        .parse()
        .map_err(|_| ApiError::invalid("word_id が正しくありません"))?;
    let (kind, detail, status) = match (&report.kind, &report.reason) {
        (Some(kind), _) => {
            let kind = Kind::parse(kind)
                .ok_or_else(|| ApiError::invalid("指摘の種類が正しくありません"))?;
            let detail = report.detail.as_deref().unwrap_or_default().trim();
            if detail.chars().count() > report::MAX_INPUT_DETAIL {
                return Err(ApiError::invalid("くわしい内容は 480 文字までです"));
            }
            if kind == Kind::Other && detail.is_empty() {
                return Err(ApiError::invalid(
                    "「その他」はくわしい内容を入力してください",
                ));
            }
            (Some(kind), detail.to_string(), "open")
        }
        (None, Some(reason)) => {
            let reason = reason.trim();
            if reason.is_empty() || reason.chars().count() > 500 {
                return Err(ApiError::invalid("理由は 1〜500 文字で入力してください"));
            }
            (None, reason.to_string(), "held")
        }
        (None, None) => return Err(ApiError::invalid("指摘の種類を選んでください")),
    };
    let tag = match kind {
        Some(Kind::Category) => Some(
            report
                .tag
                .as_deref()
                .map(str::trim)
                .filter(|slug| !slug.is_empty())
                .ok_or_else(|| ApiError::invalid("どのカテゴリについての指摘か選んでください"))?,
        ),
        _ => None,
    };
    verify_human(env, &report.turnstile_token).await?;
    let source = source_hash(req, env)?;
    #[derive(Deserialize)]
    struct Id {
        id: i64,
    }
    row::<Id>(db, "SELECT id FROM words WHERE id = ?1", &[number(word_id)])
        .await?
        .ok_or_else(ApiError::not_found)?;
    let tag_id = match tag {
        Some(slug) => {
            let not_in = || ApiError::invalid("この語はそのカテゴリに入っていません");
            let slug = normalize_tag(slug).map_err(|_| not_in())?;
            let found: Id = row(
                db,
                &format!("SELECT c.id AS id FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = ?1 AND c.status = 'public' AND EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = ?2 AND wt.removed_at IS NULL AND {} = c.id)", canonical("wt.tag_id")),
                &[text(&slug), number(word_id)],
            )
            .await?
            .ok_or_else(not_in)?;
            Some(found.id)
        }
        None => None,
    };
    let day = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day')";
    let inserted = statement(
        db,
        &format!("INSERT INTO reports (word_id, kind, tag_id, reason, source_hash, status, created_at) SELECT ?1, ?2, {tag_now}, ?4, ?5, ?6, {NOW} \
                  WHERE (SELECT COUNT(*) FROM reports WHERE source_hash = ?5 AND created_at > {day}) < {MAX_REPORTS_PER_DAY} \
                  AND NOT EXISTS (SELECT 1 FROM reports WHERE word_id = ?1 AND source_hash = ?5 AND kind IS ?2 AND tag_id IS {tag_now} AND (status IN ('open', 'held') OR created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-{REPORT_REPEAT_DAYS} days')))", tag_now = canonical("?3")),
        &[
            number(word_id),
            kind.map_or(JsValue::NULL, |kind| text(kind.as_str())),
            tag_id.map_or(JsValue::NULL, number),
            text(&detail),
            text(&source),
            text(status),
        ],
    )?
    .run()
    .await?;
    if inserted.meta()?.and_then(|meta| meta.changes).unwrap_or(0) == 0 {
        #[derive(Deserialize)]
        struct Count {
            n: i64,
        }
        let recent: Option<Count> = row(
            db,
            &format!(
                "SELECT COUNT(*) AS n FROM reports WHERE source_hash = ?1 AND created_at > {day}"
            ),
            &[text(&source)],
        )
        .await?;
        if recent.is_some_and(|c| c.n >= MAX_REPORTS_PER_DAY) {
            return Err(ApiError::new(
                429,
                "rate_limited",
                "指摘の上限に達しました。時間を置いてください",
            ));
        }
    }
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
    if Sha256::digest(given.as_bytes()) == Sha256::digest(expected.as_bytes()) {
        Ok(())
    } else {
        Err(ApiError::new(401, "invalid_token", "管理者の鍵が違います"))
    }
}

const PREVIOUS_AI: &str = "CASE WHEN json_extract(check_result, '$.by') = 'admin' THEN json_extract(check_result, '$.ai') ELSE json_extract(check_result, '$.v') END";

fn admin_record(action: &str) -> String {
    format!(
        "CASE WHEN {PREVIOUS_AI} IS NULL THEN json_object('by', 'admin', 'v', '{action}') ELSE json_object('by', 'admin', 'v', '{action}', 'ai', {PREVIOUS_AI}) END"
    )
}

async fn set_hidden(db: &D1Database, id: &str, hidden: bool) -> Result<Response> {
    let id: i64 = id.parse().map_err(|_| ApiError::not_found())?;
    let value = if hidden { NOW } else { "NULL" };
    let mut statements = vec![
        statement(
            db,
            &format!(
                "UPDATE words SET hidden_at = {value}, hidden_reason = CASE WHEN ?2 THEN 'report' END WHERE id = ?1"
            ),
            &[number(id), number(hidden.into())],
        )?,
        statement(
            db,
            &format!(
                "UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE word_id = ?1)"
            ),
            &[number(id)],
        )?,
    ];
    if !hidden {
        statements.push(statement(
            db,
            &format!("UPDATE reports SET status = 'dismissed', checked_at = {NOW}, check_result = {} WHERE word_id = ?1 AND status = 'accepted' AND json_extract(check_result, '$.v') = 'hide'", admin_record("keep")),
            &[number(id)],
        )?);
    }
    statements.push(statement(
        db,
        "UPDATE reports SET status = 'closed' WHERE word_id = ?1 AND status IN ('open', 'held')",
        &[number(id)],
    )?);
    db.batch(statements).await?;
    private_json(200, &json!({"ok": true}))
}

async fn alias(req: &mut Request, db: &D1Database, slug: &str) -> Result<Response> {
    #[derive(Deserialize)]
    struct Body {
        to: String,
    }
    #[derive(Deserialize)]
    struct Tag {
        id: i64,
        status: String,
        alias_of: Option<i64>,
        parent_id: Option<i64>,
    }
    let to = body::<Body>(req, MAX_BODY).await?.to;
    let find = "SELECT id, status, alias_of, parent_id FROM tags WHERE slug = ?1";
    let source: Tag = row(db, find, &[text(slug)])
        .await?
        .ok_or_else(ApiError::not_found)?;
    let target: Tag = row(db, find, &[text(&to)])
        .await?
        .ok_or_else(|| ApiError::invalid("統合先のタグがありません"))?;
    if source.id == target.id {
        return Err(ApiError::invalid("同じタグには統合できません"));
    }
    if target.alias_of.is_some() {
        return Err(ApiError::invalid("別名は統合先にできません"));
    }
    if target.status != "public" {
        return Err(ApiError::invalid("公開していないタグは統合先にできません"));
    }
    match source.alias_of {
        Some(current) if current == target.id => {}
        Some(_) => return Err(ApiError::invalid("すでに別のタグへ統合しています")),
        None => {
            let child: Option<Value> = row(
                db,
                "SELECT 1 AS found FROM tags WHERE parent_id = ?1 AND alias_of IS NULL LIMIT 1",
                &[number(source.id)],
            )
            .await?;
            if child.is_some() {
                return Err(ApiError::invalid("子のあるタグは統合できません"));
            }
            if source.parent_id != target.parent_id {
                return Err(ApiError::invalid("親が違うタグには統合できません"));
            }
            merge(db, source.id, target.id).await?
        }
    }
    #[derive(Deserialize)]
    struct Slug {
        slug: String,
    }
    let aliases: Vec<Slug> = rows(
        db,
        "SELECT slug FROM tags WHERE alias_of = ?1 ORDER BY slug",
        &[number(target.id)],
    )
    .await?;
    let aliases: Vec<String> = aliases.into_iter().map(|tag| tag.slug).collect();
    private_json(200, &json!({"ok": true, "to": to, "aliases": aliases}))
}

async fn merge(db: &D1Database, source: i64, target: i64) -> Result<()> {
    let imported: Option<Value> = row(
        db,
        "SELECT 1 AS found FROM word_tags WHERE tag_id = ?1 AND source_id <> 1 LIMIT 1",
        &[number(source)],
    )
    .await?;
    if imported.is_some() {
        return Err(ApiError::invalid("取込元の語があるタグは統合できません"));
    }
    const FREE: &str = "(SELECT COUNT(*) FROM tags WHERE id IN (?1, ?2) AND alias_of IS NULL) = 2 \
                        AND NOT EXISTS (SELECT 1 FROM tags WHERE parent_id = ?1 AND alias_of IS NULL)";
    let both = [number(source), number(target)];
    let statements = [
        format!("UPDATE tags SET merged_at = {PRECISE_NOW} WHERE id = ?1 AND {FREE}"),
        format!(
            "INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT word_id, ?2, source_id, (SELECT merged_at FROM tags WHERE id = ?1) FROM word_tags WHERE tag_id = ?1 AND removed_at IS NULL AND {FREE} \
             AND NOT EXISTS (SELECT 1 FROM word_tags r WHERE r.word_id = word_tags.word_id AND r.removed_reason = 'report' AND {} = ?2) \
             ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET added_at = CASE WHEN word_tags.removed_at IS NULL THEN word_tags.added_at ELSE excluded.added_at END, removed_at = NULL, removed_reason = NULL WHERE word_tags.removed_reason IS NOT 'report'",
            canonical("r.tag_id")
        ),
        format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id = ?2 AND {FREE}"),
        format!("UPDATE reports SET tag_id = ?2 WHERE (tag_id = ?1 OR tag_id IN (SELECT id FROM tags WHERE alias_of = ?1)) AND {FREE}"),
        format!("UPDATE tags SET alias_of = ?2 WHERE alias_of = ?1 AND {FREE}"),
        format!("UPDATE tags SET alias_of = ?2 WHERE id = ?1 AND {FREE}"),
    ]
    .iter()
    .map(|sql| statement(db, sql, &both))
    .collect::<Result<Vec<_>>>()?;
    db.batch(statements).await?;
    #[derive(Deserialize)]
    struct Now {
        alias_of: Option<i64>,
    }
    let now: Option<Now> = row(
        db,
        "SELECT alias_of FROM tags WHERE id = ?1",
        &[number(source)],
    )
    .await?;
    if now.and_then(|tag| tag.alias_of) != Some(target) {
        return Err(ApiError::invalid("同時に別の統合がありました"));
    }
    Ok(())
}

async fn reports_of(db: &D1Database, filter: &str, order: &str) -> Result<Vec<Value>> {
    #[derive(Deserialize)]
    struct Found {
        id: i64,
        word_id: i64,
        reading: String,
        surface: String,
        pos: String,
        hidden: i64,
        kind: Option<String>,
        tag: Option<String>,
        reason: String,
        status: String,
        check_result: Option<String>,
        created_at: String,
        checked_at: Option<String>,
    }
    let found: Vec<Found> = rows(
        db,
        &format!("SELECT r.id, r.word_id, w.reading, w.surface, w.pos, w.hidden_at IS NOT NULL AS hidden, r.kind, t.slug AS tag, r.reason, r.status, r.check_result, r.created_at, r.checked_at FROM reports r JOIN words w ON w.id = r.word_id LEFT JOIN tags t ON t.id = r.tag_id WHERE {filter} ORDER BY {order} LIMIT 200"),
        &[],
    )
    .await?;
    Ok(found
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "word_id": r.word_id,
                "reading": r.reading,
                "surface": r.surface,
                "pos": r.pos,
                "hidden": r.hidden != 0,
                "kind": r.kind,
                "tag": r.tag,
                "reason": r.reason,
                "status": r.status,
                "check_result": r.check_result.and_then(|text| serde_json::from_str::<Value>(&text).ok()),
                "created_at": r.created_at,
                "checked_at": r.checked_at,
            })
        })
        .collect())
}

async fn decide(req: &mut Request, db: &D1Database, id: &str) -> Result<Response> {
    #[derive(Deserialize)]
    struct Body {
        action: String,
    }
    #[derive(Deserialize)]
    struct Target {
        word_id: i64,
        kind: Option<String>,
        tag_id: Option<i64>,
        parent_id: Option<i64>,
    }
    let id: i64 = id.parse().map_err(|_| ApiError::not_found())?;
    let action = body::<Body>(req, MAX_BODY).await?.action;
    let code = [Code::Keep, Code::Hide, Code::Out, Code::Parent]
        .into_iter()
        .find(|code| code.as_str() == action)
        .ok_or_else(|| ApiError::invalid("action が正しくありません"))?;
    let target: Target = row(
        db,
        "SELECT r.word_id, r.kind, r.tag_id, t.parent_id FROM reports r LEFT JOIN tags t ON t.id = r.tag_id WHERE r.id = ?1",
        &[number(id)],
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    let tag = target
        .tag_id
        .filter(|_| target.kind.as_deref() == Some("category"));
    match (code, tag) {
        (Code::Out | Code::Parent, None) => {
            return Err(ApiError::invalid("カテゴリの指摘にだけ使える操作です"));
        }
        (Code::Parent, Some(_)) if target.parent_id.is_none() => {
            return Err(ApiError::invalid("子のカテゴリの指摘にだけ使える操作です"));
        }
        _ => {}
    }
    let word = target.word_id;
    let lin = tag.unwrap_or(0);
    let lineage_of = |table: &str| format!("{} = {lin}", lineage(table));
    let applied = |v: &str| {
        format!(
            "EXISTS (SELECT 1 FROM reports a WHERE a.word_id = {word} AND {} AND a.status = 'accepted' AND json_extract(a.check_result, '$.v') = '{v}')",
            lineage_of("a")
        )
    };
    let word_id = word.to_string();
    let held_by_other = |tag: i64, tag_of: &str| {
        format!(
            "NOT EXISTS (SELECT 1 FROM reports o WHERE o.word_id = {word} AND o.kind = 'category' AND o.tag_id <> {tag} AND o.status = 'accepted' AND ((json_extract(o.check_result, '$.v') = 'parent' AND {tag_of} = o.tag_id) OR (json_extract(o.check_result, '$.v') = 'out' AND {tag_of} IN ({}))))",
            scope_out("o.tag_id")
        )
    };
    let removals = |tag: i64| {
        [
            ("out", scope_out(&tag.to_string())),
            ("parent", format!("SELECT {tag}")),
        ]
    };
    let row_tag = canonical("word_tags.tag_id");
    let supported = |table: &str, tag_of: &str| {
        format!(
            "CASE WHEN {table}.source_id = 1 THEN {} ELSE EXISTS (SELECT 1 FROM word_sources live WHERE live.word_id = {word} AND live.source_id = {table}.source_id AND live.removed_at IS NULL) END",
            accepted_post_in(&word_id, tag_of)
        )
    };
    let same_tag = target.tag_id.map_or("tag_id IS NULL".to_string(), |tag| {
        format!("tag_id = {tag}")
    });
    let mut statements = vec![statement(
        db,
        &format!(
            "SELECT json(CASE WHEN EXISTS (SELECT 1 FROM reports WHERE id = {id} AND {same_tag}) THEN '1' ELSE 'moved' END)"
        ),
        &[],
    )?];
    let hidden_by_report = format!(
        "EXISTS (SELECT 1 FROM words WHERE id = {word} AND hidden_at IS NOT NULL AND hidden_reason = 'report')"
    );
    let hidden_by_other = format!(
        "EXISTS (SELECT 1 FROM reports o WHERE o.word_id = {word} AND {} <> {lin} AND o.status = 'accepted' AND json_extract(o.check_result, '$.v') = 'hide')",
        lineage("o")
    );
    statements.push(statement(
        db,
        &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE word_id = {word}) AND {hidden_by_report} AND NOT {hidden_by_other} AND {}", applied("hide")),
        &[],
    )?);
    statements.push(statement(
        db,
        &format!("UPDATE words SET hidden_at = NULL, hidden_reason = NULL WHERE id = {word} AND hidden_reason = 'report' AND NOT {hidden_by_other} AND {}", applied("hide")),
        &[],
    )?);
    if let Some(tag) = tag {
        for (v, scope) in removals(tag) {
            statements.push(statement(
                db,
                &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN ({scope}) AND EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = {word} AND wt.removed_reason = 'report' AND wt.removed_at IS NOT NULL AND {} = tags.id AND {}) AND {} AND {}", canonical("wt.tag_id"), supported("wt", "tags.id"), held_by_other(tag, "tags.id"), applied(v)),
                &[],
            )?);
            statements.push(statement(
                db,
                &format!("UPDATE word_tags SET removed_at = NULL, removed_reason = NULL WHERE word_id = {word} AND removed_reason = 'report' AND {row_tag} IN ({scope}) AND {} AND {} AND {}", supported("word_tags", &row_tag), held_by_other(tag, &row_tag), applied(v)),
                &[],
            )?);
            statements.push(statement(
                db,
                &format!("INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT word_tags.word_id, merged.alias_of, word_tags.source_id, {NOW} FROM word_tags JOIN tags merged ON merged.id = word_tags.tag_id WHERE word_tags.word_id = {word} AND word_tags.source_id = 1 AND word_tags.removed_at IS NULL AND merged.alias_of IN ({scope}) AND {} AND {} AND {} \
                          ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET added_at = excluded.added_at, removed_at = NULL, removed_reason = NULL WHERE word_tags.removed_at IS NOT NULL", accepted_post_in(&word_id, "merged.alias_of"), held_by_other(tag, "merged.alias_of"), applied(v)),
                &[],
            )?);
        }
    }
    match (code, tag) {
        (Code::Hide, _) => {
            statements.push(statement(
                db,
                &format!("UPDATE words SET hidden_at = {NOW}, hidden_reason = 'report' WHERE id = {word} AND hidden_at IS NULL"),
                &[],
            )?);
            statements.push(statement(
                db,
                &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE word_id = {word})"),
                &[],
            )?);
        }
        (Code::Out, Some(tag)) => {
            statements.extend(removal_statements(db, word, &scope_out(&tag.to_string()))?);
        }
        (Code::Parent, Some(tag)) => {
            statements.extend(removal_statements(db, word, &format!("SELECT {tag}"))?);
        }
        _ => {}
    }
    if let Some(tag) = tag {
        let removed_now = match code {
            Code::Out => scope_out(&tag.to_string()),
            Code::Parent => format!("SELECT {tag}"),
            _ => "SELECT 0 WHERE 0".to_string(),
        };
        let lifted = removals(tag)
            .map(|(v, scope)| format!("({row_tag} IN ({scope}) AND {})", applied(v)))
            .join(" OR ");
        statements.push(statement(
            db,
            &format!("UPDATE word_tags SET removed_reason = CASE WHEN source_id = 1 THEN 'withdrawn' ELSE 'source_removed' END WHERE word_id = {word} AND removed_reason = 'report' AND removed_at IS NOT NULL AND NOT {} AND {row_tag} NOT IN ({removed_now}) AND {} AND ({lifted})", supported("word_tags", &row_tag), held_by_other(tag, &row_tag)),
            &[],
        )?);
    }
    let unsourced = format!(
        "EXISTS (SELECT 1 FROM word_sources WHERE word_id = {word} AND source_id = 1 AND removed_at IS NOT NULL) AND {}",
        accepted_post(&word_id)
    );
    let live_rows =
        format!("FROM word_tags WHERE word_id = {word} AND source_id = 1 AND removed_at IS NULL");
    statements.push(statement(
        db,
        &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT {row_tag} {live_rows}) AND {unsourced}"),
        &[],
    )?);
    statements.push(statement(
        db,
        &format!("UPDATE word_sources SET removed_at = NULL, removed_reason = NULL WHERE word_id = {word} AND source_id = 1 AND EXISTS (SELECT 1 {live_rows}) AND {}", accepted_post(&word_id)),
        &[],
    )?);
    let status = if code == Code::Keep {
        "dismissed"
    } else {
        "accepted"
    };
    statements.push(statement(
        db,
        &format!("UPDATE reports SET status = '{status}', checked_at = {NOW}, check_result = {} WHERE id = {id} OR (word_id = {word} AND {} AND status IN ('open', 'held', 'accepted', 'dismissed'))", admin_record(code.as_str()), lineage_of("reports")),
        &[],
    )?);
    db.batch(statements).await?;
    private_json(200, &json!({"ok": true, "status": status}))
}

pub async fn admin(
    req: &mut Request,
    env: &Env,
    db: &D1Database,
    path: &[&str],
) -> Result<Response> {
    authorize_admin(req, env)?;
    let post = req.method() == Method::Post;
    match path {
        ["pending"] if !post => {
            let requests: Vec<Value> = rows(
                db,
                "SELECT category_request AS name, SUM(status = 'queued') AS queued, SUM(status = 'held') AS held FROM submissions WHERE category_request IS NOT NULL AND tags = '[]' AND status IN ('queued', 'held') GROUP BY category_request ORDER BY MIN(id) LIMIT 200",
                &[],
            )
            .await?;
            let reports = reports_of(
                db,
                "r.status IN ('open', 'held')",
                "(r.status = 'held') DESC, r.id",
            )
            .await?;
            let actions = reports_of(
                db,
                "r.status = 'accepted' AND json_extract(r.check_result, '$.by') IS NOT 'admin' AND r.checked_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-7 days')",
                "r.checked_at DESC, r.id DESC",
            )
            .await?;
            private_json(
                200,
                &json!({"requests": requests, "reports": reports, "actions": actions}),
            )
        }
        ["review"] if post => {
            crate::jobs::review(env, false).await?;
            let counts: Vec<Value> = rows(
                db,
                "SELECT status, COUNT(*) AS n FROM submissions GROUP BY status",
                &[],
            )
            .await?;
            let reports: Vec<Value> = rows(
                db,
                "SELECT status, COUNT(*) AS n FROM reports GROUP BY status",
                &[],
            )
            .await?;
            private_json(200, &json!({"submissions": counts, "reports": reports}))
        }
        ["reports", id, "decide"] if post => decide(req, db, id).await,
        ["tags", slug, "alias"] if post => {
            let slug = crate::http::percent_decode(slug).ok_or_else(ApiError::not_found)?;
            alias(req, db, &slug).await
        }
        ["words", id, "hide"] if post => set_hidden(db, id, true).await,
        ["words", id, "unhide"] if post => set_hidden(db, id, false).await,
        _ => Err(ApiError::not_found()),
    }
}
