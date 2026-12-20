//! 投稿・取り下げ・指摘・管理。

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

/// ログインして登録した行の `withdraw_token_hash`。鍵は発行しない。
const ACCOUNT: &str = "account";

pub const TERMS_VERSION: &str = "2026-12-20.1";
/// 1 つの投稿元からの指摘は、24 時間でこの件数まで。
const MAX_REPORTS_PER_DAY: i64 = 20;
/// 同じ指摘は、この日数の間は 1 件にする（open か held の間は、期間を問わない）。
const REPORT_REPEAT_DAYS: i64 = 30;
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

/// 語への指摘を受ける。AI が判定して処理する（`jobs::reports`）。
pub async fn report(req: &mut Request, env: &Env, db: &D1Database) -> Result<Response> {
    #[derive(Deserialize)]
    struct Body {
        word_id: String,
        kind: Option<String>,
        /// 画面の「カテゴリが違う」で選んだカテゴリの slug。
        tag: Option<String>,
        /// くわしい内容。「その他」では必須。
        detail: Option<String>,
        /// 古い画面（キャッシュに残った main.js）の形。
        reason: Option<String>,
        turnstile_token: String,
    }
    let report: Body = body(req, MAX_BODY).await?;
    let word_id: i64 = report
        .word_id
        .parse()
        .map_err(|_| ApiError::invalid("word_id が正しくありません"))?;
    // 古い形は、AI に渡さず運営者が見る（held）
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
    // category 以外の種類に付いた tag は捨てる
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
    // 別名の slug は正本に直す。公開中で、その語が今入っているカテゴリだけ指摘できる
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
    // 同じ投稿元の指摘は 24 時間で上限まで。同じ（語, 種類, カテゴリ）は、検査中か保留の間と、30 日以内は入れない。
    // どちらも INSERT の条件に入れ、同時に送っても超えないようにする
    let day = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day')";
    let inserted = statement(
        db,
        &format!("INSERT INTO reports (word_id, kind, tag_id, reason, source_hash, status, created_at) SELECT ?1, ?2, ?3, ?4, ?5, ?6, {NOW} \
                  WHERE (SELECT COUNT(*) FROM reports WHERE source_hash = ?5 AND created_at > {day}) < {MAX_REPORTS_PER_DAY} \
                  AND NOT EXISTS (SELECT 1 FROM reports WHERE word_id = ?1 AND source_hash = ?5 AND kind IS ?2 AND tag_id IS ?3 AND (status IN ('open', 'held') OR created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-{REPORT_REPEAT_DAYS} days')))"),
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
        // 入らなかったのが上限なら断り、重複なら受け付けたことにする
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
    // ハッシュ同士を比べ、一致した長さが時間に出ないようにする
    if Sha256::digest(given.as_bytes()) == Sha256::digest(expected.as_bytes()) {
        Ok(())
    } else {
        Err(ApiError::new(401, "invalid_token", "管理者の鍵が違います"))
    }
}

/// 管理者が上書きする前の、AI の判定（`v`）。すでに管理者が判定した行は、そのときの記録を引き継ぐ。
const PREVIOUS_AI: &str = "CASE WHEN json_extract(check_result, '$.by') = 'admin' THEN json_extract(check_result, '$.ai') ELSE json_extract(check_result, '$.v') END";

/// 管理者が判定した行の記録。`v` は当てた処理で、戻すときの範囲の手がかりになる。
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
        // AI や管理者が非公開にした語を公開に戻したので、その判定は覆した記録にする
        statements.push(statement(
            db,
            &format!("UPDATE reports SET status = 'dismissed', checked_at = {NOW}, check_result = {} WHERE word_id = ?1 AND status = 'accepted' AND json_extract(check_result, '$.v') = 'hide'", admin_record("keep")),
            &[number(id)],
        )?);
    }
    // AI が処理した記録は上書きしない
    statements.push(statement(
        db,
        "UPDATE reports SET status = 'closed' WHERE word_id = ?1 AND status IN ('open', 'held')",
        &[number(id)],
    )?);
    db.batch(statements).await?;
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
        // 統合先で消えていた行は戻す。生きている行は変えない。利用者の指摘で外した（語, 統合先）は戻さない
        format!(
            "INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT word_id, ?2, source_id, (SELECT merged_at FROM tags WHERE id = ?1) FROM word_tags WHERE tag_id = ?1 AND removed_at IS NULL AND {FREE} \
             AND NOT EXISTS (SELECT 1 FROM word_tags r WHERE r.word_id = word_tags.word_id AND r.removed_reason = 'report' AND {} = ?2) \
             ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET added_at = CASE WHEN word_tags.removed_at IS NULL THEN word_tags.added_at ELSE excluded.added_at END, removed_at = NULL, removed_reason = NULL WHERE word_tags.removed_reason IS NOT 'report'",
            canonical("r.tag_id")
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

/// 管理の一覧に出す指摘。最大 200 件。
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

/// 指摘の処理を管理者が決める。その系統（非公開は語、カテゴリは語とカテゴリ）で当てた処理を戻し、
/// 選んだ処理を当て、系統の指摘に管理者の判定を残す。何度呼んでも同じ結果になる。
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
        /// 指摘されたカテゴリの親。子でなければ無い。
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
    // この系統で、すでにその処理が当たっている
    let applied = |v: &str| {
        format!(
            "EXISTS (SELECT 1 FROM reports a WHERE a.word_id = {word} AND {} AND a.status = 'accepted' AND json_extract(a.check_result, '$.v') = '{v}')",
            lineage_of("a")
        )
    };
    let mut statements = Vec::new();
    // 非公開を戻す
    let hidden_by_report = format!(
        "EXISTS (SELECT 1 FROM words WHERE id = {word} AND hidden_at IS NOT NULL AND hidden_reason = 'report')"
    );
    statements.push(statement(
        db,
        &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE word_id = {word}) AND {hidden_by_report} AND {}", applied("hide")),
        &[],
    )?);
    statements.push(statement(
        db,
        &format!("UPDATE words SET hidden_at = NULL, hidden_reason = NULL WHERE id = {word} AND hidden_reason = 'report' AND {}", applied("hide")),
        &[],
    )?);
    // 外したカテゴリを戻す。当てた処理ごとに、その範囲の report の行だけ
    // ほかの系統で accepted のまま、そのカテゴリを外している範囲は、戻さない
    if let Some(tag) = tag {
        let held_by_other = |tag_of: &str| {
            format!(
                "NOT EXISTS (SELECT 1 FROM reports o WHERE o.word_id = {word} AND o.kind = 'category' AND o.tag_id <> {tag} AND o.status = 'accepted' AND ((json_extract(o.check_result, '$.v') = 'parent' AND {tag_of} = o.tag_id) OR (json_extract(o.check_result, '$.v') = 'out' AND {tag_of} IN ({}))))",
                scope_out("o.tag_id")
            )
        };
        for (v, scope) in [
            ("out", scope_out(&tag.to_string())),
            ("parent", format!("SELECT {tag}")),
        ] {
            statements.push(statement(
                db,
                &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN ({scope}) AND EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = {word} AND wt.removed_reason = 'report' AND wt.removed_at IS NOT NULL AND {} = tags.id) AND {} AND {}", canonical("wt.tag_id"), held_by_other("tags.id"), applied(v)),
                &[],
            )?);
            statements.push(statement(
                db,
                &format!("UPDATE word_tags SET removed_at = NULL, removed_reason = NULL WHERE word_id = {word} AND removed_reason = 'report' AND {} IN ({scope}) AND {} AND {}", canonical("word_tags.tag_id"), held_by_other(&canonical("word_tags.tag_id")), applied(v)),
                &[],
            )?);
        }
    }
    // 選んだ処理を当てる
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
    // 系統の指摘に、管理者の判定を残す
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
            // カテゴリが決まっていない希望の名前。held は、判定が出ずに保留したもの
            let requests: Vec<Value> = rows(
                db,
                "SELECT category_request AS name, SUM(status = 'queued') AS queued, SUM(status = 'held') AS held FROM submissions WHERE category_request IS NOT NULL AND tags = '[]' AND status IN ('queued', 'held') GROUP BY category_request ORDER BY MIN(id) LIMIT 200",
                &[],
            )
            .await?;
            // 指摘は、運営者が見るもの（検査待ちと保留。保留が先）と、AI が 7 日以内に処理したもの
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
        // 区切りの月曜を待たずに、待ちの投稿と指摘を今すぐ検査する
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
