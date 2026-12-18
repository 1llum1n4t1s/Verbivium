//! 投稿・取り下げ・通報・管理。

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use verbivium_core::category::{self, Category};
use verbivium_core::release::hex;
use verbivium_core::{Pos, Word, looks_private, normalize_tag};
use worker::{D1Database, Env, Fetch, Headers, Method, Request, RequestInit, Response};

use crate::auth;
use crate::categories;
use crate::http::{
    ApiError, Result, execute, number, private_json, random_bytes, row, rows, statement, text,
};

/// ログインして登録した行の `withdraw_token_hash`。鍵は発行しない。
const ACCOUNT: &str = "account";

pub const TERMS_VERSION: &str = "2026-12-18.2";
/// 1 回の送信の上限と、利用者ごと・投稿元ごとの 24 時間の上限。
pub const MAX_BATCH: usize = 50_000;
const MAX_PER_DAY: i64 = 100_000;
const MAX_BODY: usize = 1024 * 1024;
/// 送信だけは、上限の語数が入る大きさまで受ける。
const MAX_SUBMISSION_BODY: usize = 10 * MAX_BODY;
/// INSERT 1 文に入れる語数と大きさ。D1 の束縛値は 2 MB まで。
const CHUNK_WORDS: usize = 1000;
const CHUNK_BYTES: usize = 1_500_000;

pub const NEXT_CHECK: &str = "strftime('%Y-%m-%dT00:00:00Z','now','+1 day','weekday 1')";
pub const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";
/// 前後を比べる時刻。秒では同じになるので、ミリ秒まで持つ。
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
    /// カテゴリの slug か、一覧に無いときの希望の名前の、どちらか一方。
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

/// 入れるカテゴリの slug か、まだ一覧に無い希望の名前を返す。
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

/// 機械検査。使えない語は理由を付けて記録し、内容は残さない。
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
        // カテゴリは 1 つ。決まっていなければ空の配列
        tags: json!(slug.into_iter().collect::<Vec<_>>()).to_string(),
        request,
        code,
    }
}

/// INSERT 1 文ずつに渡す JSON の配列に分ける。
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
    // 1 つの batch にまとめるので、全部入るか、何も入らないかになる。
    // ログインの確認の後にアカウントが消えていたら、持ち主のいない行を作らない。
    // 1 日の上限も同じ文で確かめ、同時に送って超えられないようにする
    let recent = "created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day') AND batch_id <> ?1";
    let room = MAX_PER_DAY - submission.words.len() as i64;
    let insert = format!(
        "INSERT INTO submissions (batch_id, idx, source_hash, withdraw_token_hash, reading, surface, pos, tags, category_request, terms_version, status, reject_code, via, created_at, user_id) \
         SELECT ?1, json_extract(value, '$.idx'), ?2, '{ACCOUNT}', json_extract(value, '$.reading'), json_extract(value, '$.surface'), json_extract(value, '$.pos'), json_extract(value, '$.tags'), json_extract(value, '$.request'), ?3, \
         CASE WHEN json_extract(value, '$.code') IS NULL THEN 'queued' ELSE 'rejected' END, json_extract(value, '$.code'), ?4, {NOW}, ?6 FROM json_each(?5) \
         WHERE EXISTS (SELECT 1 FROM users WHERE id = ?6) \
         AND (SELECT COUNT(*) FROM submissions WHERE source_hash = ?2 AND {recent}) <= {room} \
         AND (SELECT COUNT(*) FROM submissions WHERE user_id = ?6 AND {recent}) <= {room}"
    );
    let statements = chunks(&stored)?
        .iter()
        .map(|items| {
            statement(
                db,
                &insert,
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
        // アカウントが残っていれば、止めたのは 1 日の上限
        auth::require(req, db).await?;
        return Err(ApiError::new(
            429,
            "rate_limited",
            "投稿の上限に達しました。時間を置いてください",
        ));
    }
    let next = next_check(db).await?;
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

/// 次に投稿を検査する時刻。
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
    // 公開された版は、検査の後に最初に作られた版。別名に投稿した語は、統合先の版のうち、
    // その語が統合先に入っていたものを選ぶ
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

/// 利用者の投稿で付いたタグのうち、残る投稿が無くなったもの。
/// 別名は統合先と同じタグとして数えるので、残してある別名の行も一緒に消える。
/// 子に入れた投稿は親にも入っているので、どちらの側も親まで含めて数える。
const ORPHANED: &str = "word_tags.source_id = 1 AND word_tags.removed_at IS NULL \
AND word_tags.word_id IN (SELECT word_id FROM submissions WHERE batch_id = ?1) \
AND (word_tags.word_id, (SELECT COALESCE(alias_of, id) FROM tags WHERE id = word_tags.tag_id)) IN (SELECT w.word_id, c.id FROM submissions w, json_each(w.tags) k JOIN tags t ON t.slug = k.value \
JOIN tags c ON c.id IN (COALESCE(t.alias_of, t.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(t.alias_of, t.id))) \
WHERE w.batch_id = ?1 AND w.status = 'withdrawn' AND w.word_id IS NOT NULL) \
AND NOT EXISTS (SELECT 1 FROM submissions s, json_each(s.tags) j JOIN tags g ON g.slug = j.value \
WHERE s.word_id = word_tags.word_id AND s.status = 'accepted' AND (SELECT COALESCE(alias_of, id) FROM tags WHERE id = word_tags.tag_id) IN (COALESCE(g.alias_of, g.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(g.alias_of, g.id))))";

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
    // ログインして登録した分は、アカウントを消した後も鍵では取り下げられない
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

/// 取り下げる語の番号。省くと全部。
pub async fn withdraw_items(req: &mut Request) -> Result<Option<Vec<i64>>> {
    #[derive(Deserialize)]
    struct Body {
        items: Option<Vec<i64>>,
    }
    Ok(body::<Body>(req, MAX_BODY).await?.items)
}

/// 取り下げる権限は、呼ぶ側が確かめる。
pub async fn withdraw_batch(
    db: &D1Database,
    batch_id: &str,
    items: Option<Vec<i64>>,
) -> Result<()> {
    let items = items.map_or_else(|| "null".to_string(), |i| json!(i).to_string());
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
        reason: String,
        turnstile_token: String,
    }
    let report: Body = body(req, MAX_BODY).await?;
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

/// タグを別のタグの別名にする。元の `word_tags` は消さず、統合先へ写す。写した行の
/// `added_at` は元タグの `merged_at` と同じにするので、戻すときに見分けられる。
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
            // 親の辞書の行は付け替えないので、上下関係が変わる統合はできない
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

/// `source` を `target` の別名にする。どの文も両方がまだ別名でないことを条件にするので、
/// 同時に呼ばれても一度しか反映されない。
async fn merge(db: &D1Database, source: i64, target: i64) -> Result<()> {
    // 取込は元の slug の行だけを更新するので、写した行が古いまま残ってしまう
    let imported: Option<Value> = row(
        db,
        "SELECT 1 AS found FROM word_tags WHERE tag_id = ?1 AND source_id <> 1 LIMIT 1",
        &[number(source)],
    )
    .await?;
    if imported.is_some() {
        return Err(ApiError::invalid("取込元の語があるタグは統合できません"));
    }
    // 確かめた後に子が作られた統合元も、反映しない
    const FREE: &str = "(SELECT COUNT(*) FROM tags WHERE id IN (?1, ?2) AND alias_of IS NULL) = 2 \
                        AND NOT EXISTS (SELECT 1 FROM tags WHERE parent_id = ?1 AND alias_of IS NULL)";
    let both = [number(source), number(target)];
    let statements = [
        format!("UPDATE tags SET merged_at = {PRECISE_NOW} WHERE id = ?1 AND {FREE}"),
        // 統合先で消えていた行は戻す。生きている行は変えない
        format!(
            "INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT word_id, ?2, source_id, (SELECT merged_at FROM tags WHERE id = ?1) FROM word_tags WHERE tag_id = ?1 AND removed_at IS NULL AND {FREE} \
             ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET added_at = CASE WHEN word_tags.removed_at IS NULL THEN word_tags.added_at ELSE excluded.added_at END, removed_at = NULL, removed_reason = NULL"
        ),
        format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id = ?2 AND {FREE}"),
        // 別名は 1 段しかたどらないので、元タグの別名は統合先へ付け替える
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
            // カテゴリが決まっていない希望の名前。held は、判定が出ずに保留したもの
            let requests: Vec<Value> = rows(
                db,
                "SELECT category_request AS name, SUM(status = 'queued') AS queued, SUM(status = 'held') AS held FROM submissions WHERE category_request IS NOT NULL AND tags = '[]' AND status IN ('queued', 'held') GROUP BY category_request ORDER BY MIN(id) LIMIT 200",
                &[],
            )
            .await?;
            let reports: Vec<Value> = rows(db, "SELECT r.word_id, r.reason, r.created_at, w.reading, w.surface FROM reports r JOIN words w ON w.id = r.word_id WHERE r.status = 'open' ORDER BY r.id LIMIT 200", &[]).await?;
            private_json(200, &json!({"requests": requests, "reports": reports}))
        }
        // 区切りの月曜を待たずに、待ちの投稿を今すぐ検査する
        ["review"] if post => {
            crate::jobs::review(env, false).await?;
            let counts: Vec<Value> = rows(
                db,
                "SELECT status, COUNT(*) AS n FROM submissions GROUP BY status",
                &[],
            )
            .await?;
            private_json(200, &json!({"submissions": counts}))
        }
        ["tags", slug, "alias"] if post => {
            let slug = crate::http::percent_decode(slug).ok_or_else(ApiError::not_found)?;
            alias(req, db, &slug).await
        }
        ["words", id, "hide"] if post => set_hidden(db, id, true).await,
        ["words", id, "unhide"] if post => set_hidden(db, id, false).await,
        _ => Err(ApiError::not_found()),
    }
}
