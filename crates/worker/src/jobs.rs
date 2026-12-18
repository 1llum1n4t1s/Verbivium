//! 定期実行: 投稿の検査、週 1 回の掃除、変更のあったタグの版の生成。

use serde::Deserialize;
use serde_json::json;
use verbivium_core::category::{self, Category, Decision};
use verbivium_core::release::{self, Entry, Group, Source, hex};
use verbivium_core::review::{self, Bundles, Item, Verdict};
use verbivium_core::{Pos, Word, normalize_tag};
use worker::wasm_bindgen::JsValue;
use worker::{D1Database, D1PreparedStatement, Date, Env, console_error};

use crate::categories;
use crate::http::{ApiError, Result, execute, number, random_bytes, row, rows, statement, text};
use crate::nuntius::{Nuntius, Reply};
use crate::write::{NOW, PRECISE_NOW};

pub const WEEKLY: &str = "0 0 * * MON";
/// 検査の定期実行。間隔は、1 回の実行が終わるまでの時間（下の上限と呼び出しの時間切れ）より長くして、重ならないようにする。
pub const REVIEW: &str = "*/15 * * * *";
/// 定期の検査の対象は、直近の月曜 0 時（UTC）より前の投稿。週 1 回の区切りはそのままに、残りは次の回へ続ける。
const DUE_BEFORE: &str = "strftime('%Y-%m-%dT00:00:00Z','now','-6 days','weekday 1')";
/// 1 回の実行で AI を呼ぶ回数と、新しい呼び出しを始めてよい時間の上限。
/// 1 回の呼び出しの判定を書く文は 20 未満、希望の名前は全部で 100 未満なので、D1 の 1 実行 1,000 問い合わせに収まる。
const MAX_CALLS: usize = 50;
const MAX_RUN_MILLIS: u64 = 600_000;
/// この回数だけ判定が出なかった語は、保留にする。
const MAX_FAILURES: i64 = 2;
/// 使えない出力がこの回数だけ続いたら、AI の不調とみて、その回は打ち切る。
/// 1 語だけが原因なら、100 語から 1 語まで分ける 7 回で抜ける。
const MAX_UNUSABLE: usize = 10;
/// 1 回の実行で判定する希望の名前の数。
const MAX_REQUESTS: usize = 10;
/// この回数だけ続けて呼び出しに失敗したら、中継の不調とみて、その回の希望の名前の判定は打ち切る。
const MAX_NAME_ERRORS: usize = 3;
/// 公開カテゴリの総数と、AI が 7 日間に作る数の上限。別名は数えない。
const MAX_CATEGORIES: usize = 300;
const MAX_CREATED_PER_WEEK: usize = 10;
/// AI が 7 日間に作る別名の上限。別名の名前は利用者が付けたものが、そのまま公開される。
const MAX_ALIASES_PER_WEEK: usize = 30;
/// ある希望の名前を送った、カテゴリ決定待ちの投稿。?1 は名前。
const REQUESTED: &str = "status = 'queued' AND tags = '[]' AND category_request = ?1";

#[derive(Deserialize)]
struct Pending {
    id: i64,
    reading: String,
    surface: String,
    pos: String,
    tags: String,
}

impl Pending {
    fn item(&self, categories: &[Category]) -> Item {
        let slugs: Vec<String> = serde_json::from_str(&self.tags).unwrap_or_default();
        // カテゴリになる前の投稿は、slug が複数ある
        let mut names: Vec<String> = slugs
            .iter()
            .filter_map(|slug| category::by_slug(categories, slug))
            .map(|i| category::label(categories, i))
            .collect();
        names.sort();
        names.dedup();
        Item {
            reading: self.reading.clone(),
            surface: self.surface.clone(),
            pos: self.pos.clone(),
            category: names.join("、"),
        }
    }
}

/// 1 回の実行で使った分。希望の名前の判定と語の検査で共有する。
struct Run {
    started: u64,
    calls: usize,
    unusable: usize,
    nuntius: Option<Nuntius>,
}

impl Run {
    fn new() -> Run {
        Run {
            started: Date::now().as_millis(),
            calls: 0,
            unusable: 0,
            nuntius: None,
        }
    }

    fn exhausted(&self) -> bool {
        self.calls == MAX_CALLS
            || self.unusable == MAX_UNUSABLE
            || Date::now().as_millis() - self.started > MAX_RUN_MILLIS
    }

    /// 認証は、初めて尋ねるときに受ける。
    async fn ask(&mut self, env: &Env, system: &str, message: &str) -> Result<Reply> {
        self.calls += 1;
        let nuntius = match self.nuntius.take() {
            Some(nuntius) => nuntius,
            None => Nuntius::connect(env).await?,
        };
        self.nuntius.insert(nuntius).chat(system, message).await
    }
}

pub async fn cleanup(env: &Env) -> Result<()> {
    let db = env.d1("DB")?;
    // 投稿元を特定する値と、却下した投稿の内容は 90 日で消す
    db.batch(vec![
        statement(&db, "UPDATE submissions SET source_hash = NULL WHERE source_hash IS NOT NULL AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "UPDATE submissions SET reading = '', surface = '', tags = '[]', category_request = NULL WHERE status = 'rejected' AND (tags <> '[]' OR category_request IS NOT NULL) AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "UPDATE reports SET source_hash = NULL WHERE source_hash IS NOT NULL AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "DELETE FROM sessions WHERE expires_at <= strftime('%Y-%m-%dT%H:%M:%SZ','now')", &[])?,
    ])
    .await?;
    Ok(())
}

/// 待ちの投稿を検査する。`due_only` なら、区切りを過ぎた投稿だけを扱う。
pub async fn review(env: &Env, due_only: bool) -> Result<()> {
    let db = env.d1("DB")?;
    // 判定が出なかった語は、次の月曜の区切りの後にもう一度尋ねる（短い不調で保留にしない）
    let due = if due_only {
        format!(
            " AND created_at < {DUE_BEFORE} AND COALESCE(json_extract(check_result, '$.at'), '') < {DUE_BEFORE}"
        )
    } else {
        String::new()
    };
    // AI_CHECK は、nuntius なら AI で検査、accept は手元の確認用で全部受け入れ、他は「待ち」のまま
    let ai = match env.var("AI_CHECK").map(|v| v.to_string()).as_deref() {
        Ok("nuntius") => true,
        Ok("accept") => false,
        _ => return Ok(()),
    };
    let mut run = Run::new();
    // カテゴリが決まった語は、同じ回で検査する。希望の名前の呼び出しに失敗があっても語は検査し、
    // 失敗は最後に返す
    let failed = resolve_requests(env, &db, &due, ai, &mut run).await?;
    check_words(env, &db, &due, ai, &mut run).await?;
    failed.map_or(Ok(()), Err)
}

/// カテゴリの決まっている待ちの語を検査する。
async fn check_words(env: &Env, db: &D1Database, due: &str, ai: bool, run: &mut Run) -> Result<()> {
    // 1 人の大量の投稿が他を待たせないよう、利用者（匿名は投稿元）ごとに順番に取る。
    // カテゴリが決まっていない語と、公開カテゴリでない slug を持つ語は残す
    let pending: Vec<Pending> = rows(
        db,
        &format!("SELECT id, reading, surface, pos, tags FROM (SELECT id, reading, surface, pos, tags, ROW_NUMBER() OVER (PARTITION BY COALESCE(user_id, source_hash) ORDER BY id) AS turn FROM submissions WHERE status = 'queued'{due} AND tags <> '[]' AND NOT EXISTS (SELECT 1 FROM json_each(submissions.tags) j WHERE NOT EXISTS (SELECT 1 FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = j.value AND c.status = 'public'))) ORDER BY turn, id LIMIT 5000"),
        &[],
    )
    .await?;
    if pending.is_empty() {
        return Ok(());
    }
    if ai {
        review_all(env, db, &pending, run).await
    } else {
        let ids: Vec<i64> = pending.iter().map(|p| p.id).collect();
        db.batch(accept(db, &ids, "accept")?).await?;
        Ok(())
    }
}

/// 「その他」で送られた希望の名前のカテゴリを決める。1 回の呼び出しには名前を 1 つだけ入れる。
/// 呼び出しに失敗した名前は待ちのまま残して次の名前へ進み、返すのは最後の失敗。
async fn resolve_requests(
    env: &Env,
    db: &D1Database,
    due: &str,
    ai: bool,
    run: &mut Run,
) -> Result<Option<ApiError>> {
    #[derive(Deserialize)]
    struct Requested {
        name: String,
        /// 作成の上限で回した印があれば 1。
        deferred: u8,
    }
    let mut full = is_full(db).await?;
    // 一度に読む名前は絞る。上限に達している間は、まだ尋ねていない名前を先にして、後ろに埋もれないようにする
    let fresh_first = if full { "deferred, " } else { "" };
    let requested: Vec<Requested> = rows(
        db,
        &format!("SELECT category_request AS name, MAX(json_extract(check_result, '$.defer') IS NOT NULL) AS deferred FROM submissions WHERE status = 'queued' AND tags = '[]' AND category_request IS NOT NULL{due} GROUP BY category_request ORDER BY {fresh_first}COUNT(DISTINCT COALESCE(user_id, source_hash)) DESC, COUNT(*) DESC, MIN(id) LIMIT 1000"),
        &[],
    )
    .await?;
    let before = categories::load(db).await?.list;
    let mut judged = 0;
    let mut errors = 0;
    let mut failed = None;
    for Requested { name, deferred } in requested {
        if judged == MAX_REQUESTS {
            break;
        }
        // 上限に達している間は、回した名前を尋ね直さない。今あるものと同じ名前だけは入れる
        if deferred > 0 && full && category::find(&before, &name).is_none() {
            continue;
        }
        judged += 1;
        // 前の名前で作ったカテゴリに寄せられるように、毎回読み直す
        let categories = categories::load(db).await?;
        let list = &categories.list;
        if let Some(index) = category::find(list, &name) {
            db.batch(vec![assign(db, &name, &list[index].slug)?])
                .await?;
            continue;
        }
        if !ai {
            full = create(db, &name, None).await?;
            continue;
        }
        if run.exhausted() {
            break;
        }
        let message = category::user_message(list, &name);
        let reply = match run.ask(env, category::SYSTEM, &message).await {
            Ok(reply) => reply,
            // 通信、認証、上限などの失敗は、判定が出なかった回数に数えず、何も変えない
            Err(error) => {
                failed = Some(error);
                errors += 1;
                if errors == MAX_NAME_ERRORS {
                    break;
                }
                continue;
            }
        };
        errors = 0;
        let decision = category::parse(&reply.text, reply.stop_reason.as_deref(), list);
        run.unusable = match decision {
            Some(_) => 0,
            None => run.unusable + 1,
        };
        match decision {
            Some(Decision::Same(index)) => {
                same(db, &name, categories.ids[index], &list[index].slug).await?
            }
            Some(Decision::Child(index)) => {
                full = create(db, &name, Some(categories.ids[index])).await?
            }
            Some(Decision::New) => full = create(db, &name, None).await?,
            Some(Decision::Bad) => {
                execute(
                    db,
                    &format!("UPDATE submissions SET status = 'rejected', reject_code = 'invalid_category', checked_at = {PRECISE_NOW}, check_result = json_object('by', ?2, 'v', 'bad_category') WHERE {REQUESTED}"),
                    &[text(&name), text(&reply.model)],
                )
                .await?
            }
            None => unresolved(db, &name, &reply.model).await?,
        }
    }
    Ok(failed)
}

/// 希望の名前の投稿を `slug` のカテゴリに入れる。
fn assign(db: &D1Database, name: &str, slug: &str) -> Result<D1PreparedStatement> {
    statement(
        db,
        &format!(
            "UPDATE submissions SET tags = json_array(?2), check_result = NULL WHERE {REQUESTED} AND EXISTS (SELECT 1 FROM tags WHERE slug = ?2 AND status = 'public' AND alias_of IS NULL)"
        ),
        &[text(name), text(slug)],
    )
}

/// 希望の名前の slug。`normalize_name` を通った名前なので作れる。
fn slug_of(name: &str) -> Result<String> {
    normalize_tag(name).map_err(|e| ApiError::new(500, "internal", e))
}

/// 同じ意味のカテゴリがあるので、そこに入れる。希望の名前は、上限の範囲で別名にする。
async fn same(db: &D1Database, name: &str, id: i64, slug: &str) -> Result<()> {
    let alias = statement(
        db,
        &format!(
            "INSERT INTO tags (slug, name, status, alias_of, created_by, created_at, updated_at) SELECT ?1, ?2, 'public', ?3, 'ai', {NOW}, {NOW} WHERE EXISTS (SELECT 1 FROM tags WHERE id = ?3 AND alias_of IS NULL) \
             AND (SELECT COUNT(*) FROM tags WHERE created_by = 'ai' AND alias_of IS NOT NULL AND created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-7 days')) < {MAX_ALIASES_PER_WEEK} \
             ON CONFLICT (slug) DO NOTHING"
        ),
        &[text(&slug_of(name)?), text(name), number(id)],
    )?;
    db.batch(vec![alias, assign(db, name, slug)?]).await?;
    Ok(())
}

/// カテゴリを作れる条件。公開カテゴリの総数と、AI が 7 日間に作った数の、どちらにも空きがある。
fn room() -> String {
    format!(
        "(SELECT COUNT(*) FROM tags WHERE status = 'public' AND alias_of IS NULL) < {MAX_CATEGORIES} \
         AND (SELECT COUNT(*) FROM tags WHERE created_by = 'ai' AND alias_of IS NULL AND created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-7 days')) < {MAX_CREATED_PER_WEEK}"
    )
}

async fn is_full(db: &D1Database) -> Result<bool> {
    #[derive(Deserialize)]
    struct Limit {
        reached: u8,
    }
    let limit: Option<Limit> = row(db, &format!("SELECT NOT ({}) AS reached", room()), &[]).await?;
    Ok(limit.is_some_and(|l| l.reached > 0))
}

/// カテゴリを作って投稿を入れる。上限に当たって作れなければ、翌週に回す。
/// 返すのは、この後の作成が上限に当たるか。
async fn create(db: &D1Database, name: &str, parent: Option<i64>) -> Result<bool> {
    let slug = slug_of(name)?;
    let parent = parent.map_or(JsValue::NULL, number);
    // 承認前のまま残っていた同じ slug の行は公開にする。語のある行は、親の行が足りなくなるので子にしない
    let insert = statement(
        db,
        &format!(
            "INSERT INTO tags (slug, name, status, parent_id, created_by, created_at, updated_at) SELECT ?1, ?2, 'public', ?3, 'ai', {NOW}, {NOW} \
             WHERE {} \
             AND (?3 IS NULL OR EXISTS (SELECT 1 FROM tags WHERE id = ?3 AND parent_id IS NULL AND alias_of IS NULL AND status = 'public')) \
             ON CONFLICT (slug) DO UPDATE SET name = excluded.name, status = 'public', created_by = 'ai', created_at = excluded.created_at, updated_at = excluded.updated_at, dirty = tags.dirty + 1, \
             parent_id = CASE WHEN EXISTS (SELECT 1 FROM word_tags wt WHERE wt.tag_id = tags.id AND wt.removed_at IS NULL) THEN NULL ELSE excluded.parent_id END \
             WHERE tags.status = 'pending' AND tags.alias_of IS NULL",
            room()
        ),
        &[text(&slug), text(name), parent],
    )?;
    let defer = statement(
        db,
        &format!(
            "UPDATE submissions SET check_result = json_set(COALESCE(check_result, '{{}}'), '$.defer', 'limit', '$.at', {NOW}) WHERE {REQUESTED}"
        ),
        &[text(name)],
    )?;
    db.batch(vec![insert, assign(db, name, &slug)?, defer])
        .await?;
    is_full(db).await
}

/// 判定が出なかった希望の名前。次の月曜の後に尋ね直し、続けば保留にする。
async fn unresolved(db: &D1Database, name: &str, by: &str) -> Result<()> {
    db.batch(vec![
        statement(
            db,
            &format!("UPDATE submissions SET check_result = json_object('cfail', COALESCE(json_extract(check_result, '$.cfail'), 0) + 1, 'at', {NOW}) WHERE {REQUESTED}"),
            &[text(name)],
        )?,
        statement(
            db,
            &format!("UPDATE submissions SET status = 'held', checked_at = {PRECISE_NOW}, check_result = json_object('by', ?2, 'v', 'category_failed') WHERE {REQUESTED} AND json_extract(check_result, '$.cfail') >= ?3"),
            &[text(name), text(by), number(MAX_FAILURES)],
        )?,
    ])
    .await?;
    Ok(())
}

/// 束ごとに尋ねて、その都度書き込む。途中で失敗しても、済んだ判定は残る。
async fn review_all(env: &Env, db: &D1Database, pending: &[Pending], run: &mut Run) -> Result<()> {
    let categories = categories::load(db).await?.list;
    let items: Vec<Item> = pending.iter().map(|p| p.item(&categories)).collect();
    let mut bundles = Bundles::new(&items);
    while let Some(range) = bundles.next() {
        if run.exhausted() {
            break;
        }
        let message = review::user_message(&items[range.clone()]);
        let reply = run.ask(env, review::SYSTEM, &message).await?;
        let target = &pending[range.clone()];
        match review::parse(&reply.text, reply.stop_reason.as_deref(), target.len()) {
            Some(verdicts) => {
                run.unusable = 0;
                let verdicts: Vec<Option<Verdict>> = verdicts.into_iter().map(Some).collect();
                apply(db, target, &verdicts, &reply.model).await?;
            }
            // 出力が使えないときは半分に分けて尋ね直す
            None if range.len() > 1 => {
                run.unusable += 1;
                bundles.split(range);
            }
            None => {
                run.unusable += 1;
                apply(db, target, &[None], &reply.model).await?;
            }
        }
    }
    Ok(())
}

/// 1 回分の判定を書き込む。取り下げられた投稿は「待ち」でないので変わらない。
async fn apply(
    db: &D1Database,
    target: &[Pending],
    verdicts: &[Option<Verdict>],
    by: &str,
) -> Result<()> {
    let ids_of = |wanted: Option<Verdict>| -> Vec<i64> {
        target
            .iter()
            .zip(verdicts)
            .filter(|(_, v)| **v == wanted)
            .map(|(p, _)| p.id)
            .collect()
    };
    let queued = "status = 'queued' AND id IN (SELECT value FROM json_each(?1))";
    let list = |ids: &[i64]| text(&json!(ids).to_string());
    let mut statements = Vec::new();

    let mut accepted = ids_of(Some(Verdict::Accept));
    // 品詞だけが違う語は、直して受け入れる。読みを検査していない short-reading の語は直さずに却下する
    let mut fixed = Vec::new();
    let mut unfixable = Vec::new();
    for (p, verdict) in target.iter().zip(verdicts) {
        if let Some(Verdict::FixPos(pos)) = verdict {
            if p.pos == Pos::ShortReading.as_str() {
                unfixable.push(p.id);
            } else {
                // 同じ品詞のままの「直し」は、そのまま受け入れる
                if pos.as_str() != p.pos {
                    fixed.push(json!([p.id, pos.as_str(), p.pos]));
                }
                accepted.push(p.id);
            }
        }
    }
    let has_fixed = !fixed.is_empty();
    let fixed = text(&json!(fixed).to_string());
    let fixed_ids = "id IN (SELECT json_extract(value, '$[0]') FROM json_each(?1))";
    let fixed_pos = |index: u8| {
        format!(
            "(SELECT json_extract(value, '$[{index}]') FROM json_each(?1) WHERE json_extract(value, '$[0]') = submissions.id)"
        )
    };
    if has_fixed {
        statements.push(statement(
            db,
            &format!(
                "UPDATE submissions SET pos = {} WHERE status = 'queued' AND {fixed_ids}",
                fixed_pos(1)
            ),
            std::slice::from_ref(&fixed),
        )?);
    }
    if !accepted.is_empty() {
        statements.extend(accept(db, &accepted, by)?);
    }
    if has_fixed {
        // 投稿された品詞を判定の記録に残す。非公開の語に当たって却下された行にも残す。
        // 品詞を直した行だけに絞り、別の実行が先に判定した行には書かない
        statements.push(statement(
            db,
            &format!(
                "UPDATE submissions SET check_result = json_set(COALESCE(check_result, '{{}}'), '$.pos', {}) WHERE {fixed_ids} AND pos = {} \
                 AND (status = 'accepted' AND json_extract(check_result, '$.v') = 'ok' OR status = 'rejected' AND reject_code = 'hidden' AND check_result IS NULL)",
                fixed_pos(2),
                fixed_pos(1)
            ),
            &[fixed],
        )?);
    }
    if !unfixable.is_empty() {
        statements.push(statement(
            db,
            &format!("UPDATE submissions SET status = 'rejected', reject_code = 'invalid_pos', checked_at = {PRECISE_NOW}, check_result = json_object('by', ?2, 'v', 'invalid_pos') WHERE {queued}"),
            &[list(&unfixable), text(by)],
        )?);
    }
    let held = ids_of(Some(Verdict::Hold));
    if !held.is_empty() {
        statements.push(statement(
            db,
            &format!("UPDATE submissions SET status = 'held', checked_at = {PRECISE_NOW}, check_result = json_object('by', ?2, 'v', 'hold') WHERE {queued}"),
            &[list(&held), text(by)],
        )?);
    }
    for code in [
        "invalid_reading",
        "invalid_pos",
        "personal_info",
        "inappropriate",
    ] {
        let rejected = ids_of(Some(Verdict::Reject(code)));
        if !rejected.is_empty() {
            statements.push(statement(
                db,
                &format!("UPDATE submissions SET status = 'rejected', reject_code = ?3, checked_at = {PRECISE_NOW}, check_result = json_object('by', ?2, 'v', ?3) WHERE {queued}"),
                &[list(&rejected), text(by), text(code)],
            )?);
        }
    }
    let missing = ids_of(None);
    if !missing.is_empty() {
        statements.push(statement(
            db,
            &format!("UPDATE submissions SET check_result = json_object('fail', COALESCE(json_extract(check_result, '$.fail'), 0) + 1, 'at', {NOW}) WHERE {queued}"),
            &[list(&missing)],
        )?);
        statements.push(statement(
            db,
            &format!("UPDATE submissions SET status = 'held', checked_at = {PRECISE_NOW}, check_result = json_object('by', ?2, 'v', 'failed') WHERE {queued} AND json_extract(check_result, '$.fail') >= ?3"),
            &[list(&missing), text(by), number(MAX_FAILURES)],
        )?);
    }
    db.batch(statements).await?;
    Ok(())
}

/// 受け入れた投稿を語とタグに反映する文。1 回の batch に入れて、全部を 1 つのトランザクションにする。
fn accept(db: &D1Database, ids: &[i64], by: &str) -> Result<Vec<D1PreparedStatement>> {
    let ids = text(&json!(ids).to_string());
    let target = "status = 'queued' AND id IN (SELECT value FROM json_each(?1))";
    // 子のカテゴリの語は、親の辞書にも入れる
    let tags_of_target = format!(
        "FROM submissions s, json_each(s.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id IN (COALESCE(t.alias_of, t.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(t.alias_of, t.id))) WHERE s.{}",
        target.replace(" AND id ", " AND s.id ")
    );
    let sql = [
        format!(
            "INSERT OR IGNORE INTO words (reading, surface, pos) SELECT reading, surface, pos FROM submissions WHERE {target}"
        ),
        format!(
            "UPDATE submissions SET checked_at = {PRECISE_NOW}, check_result = NULL, word_id = (SELECT id FROM words w WHERE w.reading = submissions.reading AND w.surface = submissions.surface AND w.pos = submissions.pos) WHERE {target}"
        ),
        format!(
            "UPDATE submissions SET status = 'rejected', reject_code = 'hidden' WHERE {target} AND word_id IN (SELECT id FROM words WHERE hidden_at IS NOT NULL)"
        ),
        // 指定のタグすべてに、すでに入っている語。受け入れて投稿者を記録し、
        // 先の投稿が取り下げられても残るようにする
        format!(
            "UPDATE submissions SET reject_code = 'duplicate' WHERE {target} AND NOT EXISTS (SELECT 1 FROM json_each(submissions.tags) j WHERE NOT EXISTS (SELECT 1 FROM word_tags wt JOIN tags t ON COALESCE(t.alias_of, t.id) = wt.tag_id WHERE t.slug = j.value AND wt.word_id = submissions.word_id AND wt.removed_at IS NULL))"
        ),
        format!(
            "INSERT INTO word_sources (word_id, source_id, added_at) SELECT DISTINCT word_id, 1, {NOW} FROM submissions WHERE {target} ON CONFLICT (word_id, source_id) DO UPDATE SET removed_at = NULL, removed_reason = NULL"
        ),
        format!(
            "INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT DISTINCT s.word_id, c.id, 1, {NOW} {tags_of_target} ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET removed_at = NULL, removed_reason = NULL"
        ),
        format!(
            "UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT c.id {tags_of_target})"
        ),
        format!("UPDATE submissions SET status = 'accepted' WHERE {target}"),
    ];
    // 判定役の記録は、状態を変える前に入れる
    let record = statement(
        db,
        &format!(
            "UPDATE submissions SET check_result = json_object('by', ?2, 'v', 'ok') WHERE {target}"
        ),
        &[ids.clone(), text(by)],
    )?;
    let mut statements = sql
        .iter()
        .map(|sql| statement(db, sql, std::slice::from_ref(&ids)))
        .collect::<Result<Vec<_>>>()?;
    statements.insert(statements.len() - 1, record);
    Ok(statements)
}

#[derive(Deserialize)]
struct DirtyTag {
    id: i64,
    slug: String,
    dirty: i64,
    fingerprint: String,
    latest: Option<i64>,
}

#[derive(Deserialize)]
struct Row {
    id: i64,
    reading: String,
    surface: String,
    pos: String,
    rank: i64,
}

const MEMBERS: &str = "FROM word_tags wt JOIN words w ON w.id = wt.word_id \
JOIN word_sources ws ON ws.word_id = w.id AND ws.source_id = wt.source_id AND ws.removed_at IS NULL \
JOIN sources s ON s.id = ws.source_id \
WHERE wt.tag_id = ?1 AND wt.removed_at IS NULL AND w.hidden_at IS NULL";

const RANK: &str = "CASE s.license_id WHEN 'CC0-1.0' THEN 0 WHEN 'JP-POST' THEN 0 WHEN 'CC-BY-SA-4.0' THEN 1 WHEN 'ODbL-1.0' THEN 2 WHEN 'GPL-2.0-only' THEN 3 END";

struct Members {
    group: Group,
    entries: Vec<Entry>,
    sources: Vec<Source>,
}

async fn members(db: &D1Database, tag: i64) -> Result<Vec<Members>> {
    let found: Vec<Row> = rows(
        db,
        &format!("SELECT w.id AS id, w.reading, w.surface, w.pos, MIN({RANK}) AS rank {MEMBERS} GROUP BY w.id ORDER BY w.reading, w.surface, w.pos"),
        &[number(tag)],
    )
    .await?;
    let sources: Vec<Source> = rows(
        db,
        &format!("SELECT DISTINCT s.name, s.url, s.license_id, s.attribution, s.notice {MEMBERS} ORDER BY s.name"),
        &[number(tag)],
    )
    .await?;
    // 大きいタグでメモリを使い切らないよう、行は複製せずに振り分ける
    let mut ranked: [Vec<Entry>; Group::ALL.len()] = Default::default();
    for row in found {
        let (Some(bucket), Some(pos)) = (ranked.get_mut(row.rank as usize), Pos::parse(&row.pos))
        else {
            continue;
        };
        bucket.push(Entry {
            id: row.id,
            word: Word {
                reading: row.reading,
                surface: row.surface,
                pos,
            },
        });
    }
    let mut groups = Vec::new();
    for (entries, group) in ranked.into_iter().zip(Group::ALL) {
        if !entries.is_empty() {
            let sources = sources
                .iter()
                .filter(|s| Group::of_license(&s.license_id) == Some(group))
                .cloned()
                .collect();
            groups.push(Members {
                group,
                entries,
                sources,
            });
        }
    }
    Ok(groups)
}

async fn publish(env: &Env, db: &D1Database, tag: DirtyTag) -> Result<()> {
    #[derive(Deserialize)]
    struct Time {
        at: String,
    }
    let snapshot: Option<Time> = row(db, &format!("SELECT {PRECISE_NOW} AS at"), &[]).await?;
    let snapshot = snapshot.map(|t| t.at).unwrap_or_default();
    let groups = members(db, tag.id).await?;
    let fingerprint: String = groups
        .iter()
        .map(|m| {
            format!(
                "{}:{};",
                m.group.as_str(),
                release::fingerprint(&m.entries, &m.sources)
            )
        })
        .collect();
    let done = statement(
        db,
        "UPDATE tags SET dirty = dirty - ?2, fingerprint = ?3 WHERE id = ?1",
        &[number(tag.id), number(tag.dirty), text(&fingerprint)],
    )?;
    if fingerprint == tag.fingerprint {
        done.run().await?;
        return Ok(());
    }
    let version = tag.latest.unwrap_or(0) + 1;
    let bucket = env.bucket("FILES")?;
    // 実行が重なっても、記録済みの版のファイルを上書きしない
    let nonce = hex(&random_bytes::<8>()?);
    let mut records = Vec::new();
    for members in &groups {
        let files = release::build(&tag.slug, version, &members.entries, &members.sources)
            .map_err(|_| ApiError::new(500, "internal", "ZIP を作れません"))?;
        for file in files {
            let key = format!(
                "t{}/v{version}/{nonce}/{}-{}-{}.zip",
                tag.id,
                members.group.as_str(),
                file.format,
                file.part
            );
            let size = file.bytes.len();
            bucket.put(&key, file.bytes).execute().await?;
            records.push(json!({
                "g": members.group.as_str(), "f": file.format, "p": file.part, "n": file.word_count,
                "b": size, "h": file.sha256, "k": key, "x": json!(file.excluded).to_string(),
            }));
        }
    }
    db.batch(vec![
        statement(
            db,
            &format!("INSERT INTO tag_releases (tag_id, version, previous_version, created_at, snapshot_at) VALUES (?1, ?2, NULLIF(?2 - 1, 0), {NOW}, ?3)"),
            &[number(tag.id), number(version), text(&snapshot)],
        )?,
        statement(
            db,
            "INSERT INTO release_files (tag_id, version, license_group, format, part, word_count, bytes, sha256, r2_key, excluded) \
             SELECT ?1, ?2, json_extract(value, '$.g'), json_extract(value, '$.f'), json_extract(value, '$.p'), json_extract(value, '$.n'), json_extract(value, '$.b'), json_extract(value, '$.h'), json_extract(value, '$.k'), json_extract(value, '$.x') FROM json_each(?3)",
            &[number(tag.id), number(version), text(&json!(records).to_string())],
        )?,
        done,
    ])
    .await?;
    Ok(())
}

pub async fn releases(env: &Env) -> Result<()> {
    let db = env.d1("DB")?;
    // 1 回で作る数を絞り、残りは次の回に回す
    let tags: Vec<DirtyTag> = rows(
        &db,
        "SELECT id, slug, dirty, fingerprint, (SELECT MAX(version) FROM tag_releases r WHERE r.tag_id = t.id) AS latest FROM tags t WHERE status = 'public' AND alias_of IS NULL AND dirty > 0 ORDER BY COALESCE(release_attempted_at, ''), updated_at, id LIMIT 3",
        &[],
    )
    .await?;
    for tag in tags {
        let id = tag.id;
        execute(
            &db,
            &format!("UPDATE tags SET release_attempted_at = {PRECISE_NOW} WHERE id = ?1"),
            &[number(id)],
        )
        .await?;
        // 1 つの失敗で、他のタグを止めない
        if let Err(error) = publish(env, &db, tag).await {
            console_error!("版を作れません: tag {id}: {error:?}");
        }
    }
    Ok(())
}
