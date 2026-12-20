//! 定期実行: 投稿の検査、指摘の判定、週 1 回の掃除、変更のあったタグの版の生成。

use serde::Deserialize;
use serde_json::json;
use verbivium_core::category::{self, Category, Decision};
use verbivium_core::release::{self, Entry, Group, Source, hex};
use verbivium_core::report::{self, Claim, Code, Kind, Label, Point, Subject};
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
/// 1 回の実行で AI を呼ぶ回数と、新しい呼び出しを始めてよい時間の上限。指摘に使えるのは `MAX_REPORT_CALLS` まで。
/// 1 回の呼び出しの判定を書く文は 20 未満、希望の名前は全部で 100 未満なので、D1 の 1 実行 1,000 問い合わせに収まる。
const MAX_CALLS: usize = 50;
/// 1 回の実行で指摘を判定する語の数（呼び出しは 1 語に 1 回）。
const MAX_REPORT_CALLS: usize = 10;
/// 24 時間に AI へ尋ねる語の数。超えた分は、open のまま次に回す。
const MAX_REPORT_WORDS_PER_DAY: i64 = 100;
/// 7 日間に AI が非公開にする・カテゴリから外す語の数。超えた分は、保留にして運営者が見る。
const MAX_AUTO_ACTIONS_PER_WEEK: i64 = 30;
/// 指摘の判定が出なかった回数がこれに達したら、保留にする。
const REPORT_FAILURES: i64 = 3;
/// AI が keep と判定した指摘と同じ組は、この日数の間は尋ねずに退ける。
const REPEAT_DAYS: i64 = 30;
/// 指摘の呼び出しにこの回数だけ続けて失敗したら、その回の指摘の処理は打ち切る。
const MAX_REPORT_ERRORS: usize = 3;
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
    // 公開中の語への指摘を先に判定する（AI を使うときだけ。使わなければ open のまま）
    // 指摘の処理で D1 が失敗しても、投稿の検査は流し、失敗は最後に返す
    let reported = if ai {
        reports(env, &db, &mut run).await.unwrap_or_else(Some)
    } else {
        None
    };
    // カテゴリが決まった語は、同じ回で検査する。希望の名前の呼び出しに失敗があっても語は検査し、
    // 失敗は最後に返す
    let failed = resolve_requests(env, &db, &due, ai, &mut run).await?;
    check_words(env, &db, &due, ai, &mut run).await?;
    reported.or(failed).map_or(Ok(()), Err)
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
                 AND (status = 'accepted' AND json_extract(check_result, '$.v') = 'ok' OR status = 'rejected' AND reject_code IN ('hidden', 'invalid_category') AND check_result IS NULL)",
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
    // 利用者の指摘でカテゴリから外した（語, カテゴリ）は、投稿でも戻さない。別名の行は同じカテゴリとして見る
    let reported = format!(
        "EXISTS (SELECT 1 FROM word_tags r WHERE r.word_id = s.word_id AND r.removed_reason = 'report' AND {} = c.id)",
        canonical("r.tag_id")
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
        format!(
            "UPDATE submissions SET status = 'rejected', reject_code = 'invalid_category' WHERE {target} AND EXISTS (SELECT 1 {tags_of_target} AND s.id = submissions.id AND {reported})"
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
            "INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT DISTINCT s.word_id, c.id, 1, {NOW} {tags_of_target} AND NOT {reported} ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET removed_at = NULL, removed_reason = NULL WHERE word_tags.removed_reason IS NOT 'report'"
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

/// 指摘の処理の系統。非公開は語ごとに 1 つ、カテゴリは（語, カテゴリ）ごとに 1 つ。
/// 管理者の判定や、同じ判定の繰り返しは、系統ごとに見る。
pub fn lineage(table: &str) -> String {
    format!("CASE WHEN {table}.kind = 'category' THEN {table}.tag_id ELSE 0 END")
}

/// タグの行 `tag_id`（別名でもよい）が指す、別名でないタグの id。
pub fn canonical(tag_id: &str) -> String {
    format!("COALESCE((SELECT alias_of FROM tags WHERE id = {tag_id}), {tag_id})")
}

/// `out` で外す範囲。指摘されたカテゴリ `tag`（別名でない id）の、最上位のカテゴリと、その子すべて。
pub fn scope_out(tag: &str) -> String {
    format!(
        "SELECT t.id FROM tags c JOIN tags t ON t.alias_of IS NULL AND (t.id = COALESCE(c.parent_id, c.id) OR t.parent_id = COALESCE(c.parent_id, c.id)) WHERE c.id = {tag}"
    )
}

/// 7 日間に AI が処理した語の数が上限に達していない。処理する語自身は数えない。
const AUTO_ACTIONS_LEFT: &str = "(SELECT COUNT(DISTINCT a.word_id) FROM reports a WHERE a.status = 'accepted' AND json_extract(a.check_result, '$.by') IS NOT 'admin' AND a.checked_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-7 days') AND a.word_id <> reports.word_id)";
const DAY_AGO: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day')";

/// 指摘の id を SQL の中の配列にする。数だけなので、そのまま文に入れてよい。
fn id_list(ids: &[i64]) -> String {
    format!("(SELECT value FROM json_each('{}'))", json!(ids))
}

/// AI に尋ねる前に、SQL だけで決まる指摘を片付ける。
async fn settle(db: &D1Database) -> Result<()> {
    let open = "status = 'open' AND kind IS NOT NULL";
    let same_group = "d.word_id = reports.word_id AND d.kind = reports.kind AND d.tag_id IS reports.tag_id AND d.id <> reports.id";
    let statements = [
        // 種類の無い指摘（種類を持たない古い Worker が入れたもの）は、AI に渡さず運営者が見る
        "UPDATE reports SET status = 'held' WHERE status = 'open' AND kind IS NULL".to_string(),
        // 語が非公開、出典がすべて消えた、カテゴリに入っていない
        format!(
            "UPDATE reports SET status = 'dismissed', checked_at = {NOW}, check_result = json_object('by', 'system', 'v', 'gone') WHERE {open} AND (\
             NOT EXISTS (SELECT 1 FROM words w WHERE w.id = reports.word_id AND w.hidden_at IS NULL) \
             OR NOT EXISTS (SELECT 1 FROM word_sources ws WHERE ws.word_id = reports.word_id AND ws.removed_at IS NULL) \
             OR (kind = 'category' AND NOT EXISTS (SELECT 1 FROM word_tags wt JOIN word_sources ws ON ws.word_id = wt.word_id AND ws.source_id = wt.source_id AND ws.removed_at IS NULL WHERE wt.word_id = reports.word_id AND wt.removed_at IS NULL AND {} = reports.tag_id)))",
            canonical("wt.tag_id")
        ),
        // 管理者が判定した系統は、AI に渡さず運営者が見る
        format!(
            "UPDATE reports SET status = 'held', checked_at = {NOW}, check_result = json_object('by', 'system', 'v', 'admin') WHERE {open} AND EXISTS (SELECT 1 FROM reports d WHERE d.word_id = reports.word_id AND d.id <> reports.id AND {} = {} AND (d.status = 'closed' OR (d.status IN ('accepted', 'dismissed') AND json_extract(d.check_result, '$.by') = 'admin')))",
            lineage("d"),
            lineage("reports")
        ),
        // 同じ組に保留があれば、そこに合流する
        format!(
            "UPDATE reports SET status = 'held', checked_at = {NOW}, check_result = json_object('by', 'system', 'v', 'joined') WHERE {open} AND EXISTS (SELECT 1 FROM reports d WHERE {same_group} AND d.status = 'held')"
        ),
        // 同じ組を AI が最近 keep と判定していれば、尋ねずに退ける
        format!(
            "UPDATE reports SET status = 'dismissed', checked_at = {NOW}, check_result = json_object('by', 'system', 'v', 'repeat') WHERE {open} AND EXISTS (SELECT 1 FROM reports d WHERE {same_group} AND d.status = 'dismissed' AND json_extract(d.check_result, '$.v') = 'keep' AND json_extract(d.check_result, '$.by') IS NOT 'admin' AND d.checked_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-{REPEAT_DAYS} days'))"
        ),
    ]
    .iter()
    .map(|sql| statement(db, sql, &[]))
    .collect::<Result<Vec<_>>>()?;
    db.batch(statements).await?;
    Ok(())
}

/// 公開中の語への指摘を、語ごとに AI で判定して処理する。
/// 呼び出しに失敗した語は何も変えずに残し、返すのは最後の失敗。
async fn reports(env: &Env, db: &D1Database, run: &mut Run) -> Result<Option<ApiError>> {
    #[derive(Deserialize)]
    struct Candidate {
        word_id: i64,
        /// 24 時間以内に尋ねた語なら 1。
        asked: i64,
    }
    #[derive(Deserialize)]
    struct Count {
        n: i64,
    }
    settle(db).await?;
    let candidates: Vec<Candidate> = rows(
        db,
        &format!("SELECT o.word_id, EXISTS (SELECT 1 FROM reports a WHERE a.word_id = o.word_id AND json_extract(a.check_result, '$.ask') > {DAY_AGO}) AS asked FROM reports o WHERE o.status = 'open' AND o.kind IS NOT NULL GROUP BY o.word_id ORDER BY MIN(o.id) LIMIT 200"),
        &[],
    )
    .await?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut today = row::<Count>(
        db,
        &format!("SELECT COUNT(DISTINCT word_id) AS n FROM reports WHERE json_extract(check_result, '$.ask') > {DAY_AGO}"),
        &[],
    )
    .await?
    .map_or(0, |c| c.n);
    let mut calls = 0;
    let mut errors = 0;
    let mut failed = None;
    for candidate in candidates {
        if calls == MAX_REPORT_CALLS || run.exhausted() {
            break;
        }
        // 1 日の上限を超えた分は、open のまま次に回す。すでに尋ねた語は数えない
        if candidate.asked == 0 && today >= MAX_REPORT_WORDS_PER_DAY {
            continue;
        }
        match judge(env, db, run, candidate.word_id).await? {
            Judged::Skipped => {}
            Judged::Asked => {
                calls += 1;
                errors = 0;
                today += i64::from(candidate.asked == 0);
            }
            Judged::Failed(error) => {
                calls += 1;
                errors += 1;
                failed = Some(error);
                if errors == MAX_REPORT_ERRORS {
                    break;
                }
            }
        }
    }
    Ok(failed)
}

enum Judged {
    /// 尋ねる点が無かった。
    Skipped,
    Asked,
    /// 通信、認証、上限などの失敗。行は何も変えない。
    Failed(ApiError),
}

/// 1 つの語への open な指摘をまとめて 1 回尋ね、結果を書き込む。
async fn judge(env: &Env, db: &D1Database, run: &mut Run, word: i64) -> Result<Judged> {
    #[derive(Deserialize)]
    struct Found {
        reading: String,
        surface: String,
        pos: String,
    }
    #[derive(Deserialize)]
    struct Open {
        id: i64,
        kind: String,
        tag_id: Option<i64>,
        reason: String,
    }
    #[derive(Deserialize)]
    struct Named {
        id: i64,
        name: String,
        parent_id: Option<i64>,
        parent_name: Option<String>,
    }
    let label = |tag: &Named| Label {
        text: match &tag.parent_name {
            Some(parent) => format!("{parent} › {}", tag.name),
            None => tag.name.clone(),
        },
        child: tag.parent_id.is_some(),
    };
    let Some(found) = row::<Found>(
        db,
        "SELECT reading, surface, pos FROM words WHERE id = ?1 AND hidden_at IS NULL",
        &[number(word)],
    )
    .await?
    else {
        return Ok(Judged::Skipped);
    };
    let open: Vec<Open> = rows(
        db,
        "SELECT id, kind, tag_id, reason FROM reports WHERE word_id = ?1 AND status = 'open' AND kind IS NOT NULL ORDER BY id LIMIT 500",
        &[number(word)],
    )
    .await?;
    let claims: Vec<Claim> = open
        .into_iter()
        .filter_map(|o| {
            Some(Claim {
                id: o.id,
                kind: Kind::parse(&o.kind)?,
                tag: o.tag_id,
                detail: o.reason,
            })
        })
        .collect();
    // 語が今入っている、公開カテゴリ
    let categories: Vec<Named> = rows(
        db,
        "SELECT DISTINCT t.id, t.name, t.parent_id, p.name AS parent_name FROM word_tags wt JOIN tags a ON a.id = wt.tag_id JOIN tags t ON t.id = COALESCE(a.alias_of, a.id) LEFT JOIN tags p ON p.id = t.parent_id WHERE wt.word_id = ?1 AND wt.removed_at IS NULL AND t.status = 'public' ORDER BY t.id",
        &[number(word)],
    )
    .await?;
    // 入っていないカテゴリの点は尋ねない（open のまま、次の回に「gone」で片付く）
    let groups: Vec<report::Group> = report::group(&claims)
        .into_iter()
        .filter(|g| g.kind != Kind::Category || categories.iter().any(|c| Some(c.id) == g.tag))
        .collect();
    if groups.is_empty() {
        return Ok(Judged::Skipped);
    }
    let points: Vec<Point> = groups
        .iter()
        .map(|g| Point {
            kind: g.kind,
            category: g
                .tag
                .and_then(|tag| categories.iter().find(|c| c.id == tag))
                .map(label),
            details: g.details.clone(),
        })
        .collect();
    let subject = Subject {
        reading: found.reading,
        surface: found.surface,
        pos: found.pos,
    };
    let names: Vec<String> = categories.iter().map(|c| label(c).text).collect();
    let message = report::user_message(&subject, &names, &points);
    let reply = match run.ask(env, report::SYSTEM, &message).await {
        Ok(reply) => reply,
        Err(error) => return Ok(Judged::Failed(error)),
    };
    match report::parse(&reply.text, reply.stop_reason.as_deref(), &points) {
        Some(codes) => {
            run.unusable = 0;
            db.batch(verdict_statements(db, word, &groups, &codes, &reply.model)?)
                .await?;
        }
        None => {
            run.unusable += 1;
            let ids: Vec<i64> = groups.iter().flat_map(|g| g.ids.iter().copied()).collect();
            db.batch(unusable_statements(db, &ids, &reply.model)?)
                .await?;
        }
    }
    Ok(Judged::Asked)
}

/// 判定が出なかった指摘。回数を数え、続けば保留にする。応答の本文は残さない。
fn unusable_statements(db: &D1Database, ids: &[i64], by: &str) -> Result<Vec<D1PreparedStatement>> {
    let target = format!("status = 'open' AND id IN {}", id_list(ids));
    Ok(vec![
        statement(
            db,
            &format!(
                "UPDATE reports SET check_result = json_object('fail', COALESCE(json_extract(check_result, '$.fail'), 0) + 1, 'ask', {NOW}) WHERE {target}"
            ),
            &[],
        )?,
        statement(
            db,
            &format!(
                "UPDATE reports SET status = 'held', checked_at = {NOW}, check_result = json_object('by', ?1, 'v', 'failed', 'fail', json_extract(check_result, '$.fail'), 'ask', json_extract(check_result, '$.ask')) WHERE {target} AND json_extract(check_result, '$.fail') >= {REPORT_FAILURES}"
            ),
            &[text(by)],
        )?,
    ])
}

/// 非公開・カテゴリから外す処理で、変える行がすべて利用者の投稿でないもの。
fn changes_other_sources(code: Code) -> String {
    match code {
        Code::Hide => "EXISTS (SELECT 1 FROM word_sources ws WHERE ws.word_id = reports.word_id AND ws.removed_at IS NULL AND ws.source_id <> 1)".to_string(),
        Code::Out => format!(
            "EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = reports.word_id AND wt.removed_at IS NULL AND wt.source_id <> 1 AND {} IN ({}))",
            canonical("wt.tag_id"),
            scope_out("reports.tag_id")
        ),
        _ => format!(
            "EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = reports.word_id AND wt.removed_at IS NULL AND wt.source_id <> 1 AND {} = reports.tag_id)",
            canonical("wt.tag_id")
        ),
    }
}

/// 1 つの語の判定を書き込む文。1 回の batch に入れて、全部を 1 つのトランザクションにする。
/// 非公開・カテゴリから外す処理は、判定の記録を先に書き、語の更新はその記録を条件にする。
/// 条件（利用者の投稿だけを変える、7 日間の上限）を満たさなければ、保留にして運営者が見る。
fn verdict_statements(
    db: &D1Database,
    word: i64,
    groups: &[report::Group],
    codes: &[Code],
    by: &str,
) -> Result<Vec<D1PreparedStatement>> {
    let ids_of = |wanted: Code| -> Vec<i64> {
        groups
            .iter()
            .zip(codes)
            .filter(|(_, code)| **code == wanted)
            .flat_map(|(group, _)| group.ids.iter().copied())
            .collect()
    };
    let by = [text(by)];
    let mut statements = Vec::new();
    for (code, status) in [(Code::Keep, "dismissed"), (Code::Hold, "held")] {
        let ids = ids_of(code);
        if !ids.is_empty() {
            statements.push(statement(
                db,
                &format!("UPDATE reports SET status = '{status}', checked_at = {NOW}, check_result = json_object('by', ?1, 'v', '{}', 'ask', {NOW}) WHERE status = 'open' AND id IN {}", code.as_str(), id_list(&ids)),
                &by,
            )?);
        }
    }
    let mut accepted = Vec::new();
    for code in [Code::Hide, Code::Out, Code::Parent] {
        let ids = ids_of(code);
        if ids.is_empty() {
            continue;
        }
        let v = code.as_str();
        let target = format!("status = 'open' AND id IN {}", id_list(&ids));
        let record = |status: &str, mark: &str, condition: &str| {
            statement(
                db,
                &format!(
                    "UPDATE reports SET status = '{status}', checked_at = {NOW}, check_result = json_object('by', ?1, 'v', '{v}', 'ask', {NOW}{mark}) WHERE {target}{condition}"
                ),
                &by,
            )
        };
        let source = changes_other_sources(code);
        // 外す範囲に、管理者が判定した別の系統があれば、AI は当てずに運営者が見る
        let admin_in_scope = if code == Code::Out {
            format!(
                "EXISTS (SELECT 1 FROM reports d WHERE d.word_id = reports.word_id AND d.kind = 'category' AND d.id <> reports.id AND d.status IN ('accepted', 'dismissed') AND json_extract(d.check_result, '$.by') = 'admin' AND d.tag_id IN ({}))",
                scope_out("reports.tag_id")
            )
        } else {
            "0".to_string()
        };
        statements.push(record(
            "accepted",
            "",
            &format!(" AND NOT {source} AND NOT {admin_in_scope} AND {AUTO_ACTIONS_LEFT} < {MAX_AUTO_ACTIONS_PER_WEEK}"),
        )?);
        if code == Code::Out {
            statements.push(statement(
                db,
                &format!("UPDATE reports SET status = 'held', checked_at = {NOW}, check_result = json_object('by', ?1, 'v', 'admin', 'ask', {NOW}) WHERE {target} AND {admin_in_scope}"),
                &by,
            )?);
        }
        // 条件を満たさなかった理由を残す
        statements.push(record("held", ", 'source', 1", &format!(" AND {source}"))?);
        statements.push(record("held", ", 'limit', 1", "")?);
        accepted.push((code, ids));
    }
    let record_of = |code: Code, ids: &[i64]| {
        format!(
            "EXISTS (SELECT 1 FROM reports a WHERE a.id IN {} AND a.status = 'accepted' AND json_extract(a.check_result, '$.v') = '{}')",
            id_list(ids),
            code.as_str()
        )
    };
    if let Some((_, ids)) = accepted.iter().find(|(code, _)| *code == Code::Hide) {
        let accepted_hide = record_of(Code::Hide, ids);
        statements.push(statement(
            db,
            &format!("UPDATE words SET hidden_at = {NOW}, hidden_reason = 'report' WHERE id = {word} AND hidden_at IS NULL AND {accepted_hide}"),
            &[],
        )?);
        statements.push(statement(
            db,
            &format!("UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT tag_id FROM word_tags WHERE word_id = {word}) AND {accepted_hide}"),
            &[],
        )?);
    }
    let removed: Vec<i64> = accepted
        .iter()
        .filter(|(code, _)| *code != Code::Hide)
        .flat_map(|(_, ids)| ids.iter().copied())
        .collect();
    if !removed.is_empty() {
        let scope = removal_scope(&removed);
        statements.extend(removal_statements(db, word, &scope)?);
    }
    Ok(statements)
}

/// 判定が済んだ指摘 `ids` のうち、`accepted` になったものが外す範囲（tags.id）。
/// `parent` は子だけ、`out` は最上位のカテゴリとその子すべて。
fn removal_scope(ids: &[i64]) -> String {
    let accepted = format!(
        "FROM reports a WHERE a.id IN {} AND a.status = 'accepted' AND json_extract(a.check_result, '$.v')",
        id_list(ids)
    );
    format!(
        "SELECT a.tag_id {accepted} = 'parent' UNION SELECT t.id FROM reports a JOIN tags c ON c.id = a.tag_id JOIN tags t ON t.alias_of IS NULL AND (t.id = COALESCE(c.parent_id, c.id) OR t.parent_id = COALESCE(c.parent_id, c.id)) WHERE a.id IN {} AND a.status = 'accepted' AND json_extract(a.check_result, '$.v') = 'out'",
        id_list(ids)
    )
}

/// 語を `scope` のカテゴリから外す。外す前に、生きた行のあるカテゴリの dirty を増やす。
/// 別名の行も、正本が同じなら外す。
pub fn removal_statements(
    db: &D1Database,
    word: i64,
    scope: &str,
) -> Result<Vec<D1PreparedStatement>> {
    Ok(vec![
        statement(
            db,
            &format!(
                "UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN ({scope}) AND EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = {word} AND wt.removed_at IS NULL AND {} = tags.id)",
                canonical("wt.tag_id")
            ),
            &[],
        )?,
        statement(
            db,
            &format!(
                "UPDATE word_tags SET removed_at = {NOW}, removed_reason = 'report' WHERE word_id = {word} AND removed_at IS NULL AND {} IN ({scope})",
                canonical("word_tags.tag_id")
            ),
            &[],
        )?,
    ])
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
