use std::collections::VecDeque;

use serde::Deserialize;
use serde_json::json;
use verbivium_core::category::{self, Category, Decision};
use verbivium_core::review::{self, Bundles, Item, Verdict};
use verbivium_core::{Pos, normalize_tag};
use worker::wasm_bindgen::JsValue;
use worker::{D1Database, D1PreparedStatement, Date, Env};

use crate::categories;
use crate::http::{ApiError, Result, execute, number, row, rows, statement, text};
use crate::nuntius::{Failure, Nuntius, Reply};
use crate::reports::{canonical, reports};
use crate::write::{NOW, PRECISE_NOW};

pub const WEEKLY: &str = "0 0 * * MON";
pub const REVIEW: &str = "*/15 * * * *";
const DUE_BEFORE: &str = "strftime('%Y-%m-%dT00:00:00Z','now','-6 days','weekday 1')";
const MAX_CALLS: usize = 50;
const MAX_RUN_MILLIS: u64 = 600_000;
const MAX_FAILURES: i64 = 2;
const MAX_UNUSABLE: usize = 10;
const MAX_WORD_ERRORS: usize = 3;
const MAX_REQUESTS: usize = 10;
const MAX_NAME_ERRORS: usize = 3;
const MAX_CATEGORIES: usize = 300;
const MAX_CREATED_PER_WEEK: usize = 10;
const MAX_ALIASES_PER_WEEK: usize = 30;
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

pub struct Run {
    started: u64,
    calls: usize,
    pub unusable: usize,
    nuntius: Option<Nuntius>,
    answered_by: Option<String>,
}

impl Run {
    fn new() -> Run {
        Run {
            started: Date::now().as_millis(),
            calls: 0,
            unusable: 0,
            nuntius: None,
            answered_by: None,
        }
    }

    pub fn exhausted(&self) -> bool {
        self.calls == MAX_CALLS
            || self.unusable == MAX_UNUSABLE
            || Date::now().as_millis() - self.started > MAX_RUN_MILLIS
    }

    pub async fn ask(
        &mut self,
        env: &Env,
        system: &str,
        message: &str,
    ) -> std::result::Result<Reply, Failure> {
        self.calls += 1;
        let nuntius = match self.nuntius.take() {
            Some(nuntius) => nuntius,
            None => Nuntius::connect(env).await?,
        };
        let reply = self.nuntius.insert(nuntius).chat(system, message).await?;
        self.answered_by = Some(reply.model.clone());
        Ok(reply)
    }
}

pub async fn cleanup(env: &Env) -> Result<()> {
    let db = env.d1("DB")?;
    db.batch(vec![
        statement(&db, "UPDATE submissions SET source_hash = NULL WHERE source_hash IS NOT NULL AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "UPDATE submissions SET reading = '', surface = '', tags = '[]', category_request = NULL, check_result = json_remove(check_result, '$.tags') WHERE status = 'rejected' AND (tags <> '[]' OR category_request IS NOT NULL) AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "UPDATE reports SET source_hash = NULL WHERE source_hash IS NOT NULL AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "DELETE FROM sessions WHERE expires_at <= strftime('%Y-%m-%dT%H:%M:%SZ','now')", &[])?,
    ])
    .await?;
    Ok(())
}

pub async fn review(env: &Env, due_only: bool) -> Result<()> {
    let db = env.d1("DB")?;
    let due = if due_only {
        format!(
            " AND created_at < {DUE_BEFORE} AND COALESCE(json_extract(check_result, '$.at'), '') < {DUE_BEFORE}"
        )
    } else {
        String::new()
    };
    let ai = match env.var("AI_CHECK").map(|v| v.to_string()).as_deref() {
        Ok("nuntius") => true,
        Ok("accept") => false,
        _ => return Ok(()),
    };
    let mut run = Run::new();
    let reported = if ai {
        reports(env, &db, &mut run).await.unwrap_or_else(Some)
    } else {
        None
    };
    let failed = resolve_requests(env, &db, &due, ai, &mut run).await?;
    check_words(env, &db, &due, ai, &mut run).await?;
    reported.or(failed).map_or(Ok(()), Err)
}

async fn check_words(env: &Env, db: &D1Database, due: &str, ai: bool, run: &mut Run) -> Result<()> {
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
        deferred: u8,
    }
    let mut full = is_full(db).await?;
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
    let mut requested = VecDeque::from(requested);
    while let Some(Requested { name, deferred }) = requested.pop_front() {
        if judged == MAX_REQUESTS {
            break;
        }
        if deferred > 0 && full && category::find(&before, &name).is_none() {
            continue;
        }
        judged += 1;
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
            Err(failure) => {
                failed = Some(failure.error);
                errors += 1;
                if errors == MAX_NAME_ERRORS {
                    break;
                }
                if errors == MAX_NAME_ERRORS - 1 {
                    bring_any_forward(&mut requested);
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

fn assign(db: &D1Database, name: &str, slug: &str) -> Result<D1PreparedStatement> {
    statement(
        db,
        &format!(
            "UPDATE submissions SET tags = json_array(?2), check_result = NULL WHERE {REQUESTED} AND EXISTS (SELECT 1 FROM tags WHERE slug = ?2 AND status = 'public' AND alias_of IS NULL)"
        ),
        &[text(name), text(slug)],
    )
}

fn slug_of(name: &str) -> Result<String> {
    normalize_tag(name).map_err(|e| ApiError::new(500, "internal", e))
}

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

async fn create(db: &D1Database, name: &str, parent: Option<i64>) -> Result<bool> {
    let slug = slug_of(name)?;
    let parent = parent.map_or(JsValue::NULL, number);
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

fn anywhere() -> usize {
    Date::now().as_millis() as usize
}

pub fn bring_any_forward<T>(rest: &mut VecDeque<T>) {
    if !rest.is_empty()
        && let Some(chosen) = rest.remove(anywhere() % rest.len())
    {
        rest.push_front(chosen);
    }
}

async fn review_all(env: &Env, db: &D1Database, pending: &[Pending], run: &mut Run) -> Result<()> {
    let categories = categories::load(db).await?.list;
    let items: Vec<Item> = pending.iter().map(|p| p.item(&categories)).collect();
    let labels: Vec<String> = (0..categories.len())
        .map(|i| category::label(&categories, i))
        .collect();
    let mut bundles = Bundles::new(&items, &labels);
    let mut errors = 0;
    let mut failed = None;
    let mut unanswered = Vec::new();
    while let Some(range) = bundles.next() {
        if run.exhausted() {
            break;
        }
        let message = review::user_message(&items[range.clone()], &labels);
        let reply = match run.ask(env, review::SYSTEM, &message).await {
            Ok(reply) => reply,
            Err(failure) => {
                failed = Some(failure.error);
                if !failure.divisible {
                    break;
                }
                errors += 1;
                if range.len() > 1 {
                    bundles.retry_later(range);
                } else {
                    unanswered.push(range.start);
                }
                if errors == MAX_WORD_ERRORS {
                    break;
                }
                if errors == MAX_WORD_ERRORS - 1 {
                    bundles.probe_one(anywhere());
                }
                continue;
            }
        };
        errors = 0;
        let target = &pending[range.clone()];
        match review::parse(
            &reply.text,
            reply.stop_reason.as_deref(),
            target.len(),
            labels.len(),
        ) {
            Some(verdicts) => {
                run.unusable = 0;
                let verdicts: Vec<Option<Verdict>> = verdicts.into_iter().map(Some).collect();
                apply(db, target, &verdicts, &reply.model, &categories).await?;
            }
            None if range.len() > 1 => {
                run.unusable += 1;
                bundles.split(range);
            }
            None => {
                run.unusable += 1;
                apply(db, target, &[None], &reply.model, &categories).await?;
            }
        }
    }
    if let Some(by) = &run.answered_by {
        for index in unanswered {
            apply(
                db,
                std::slice::from_ref(&pending[index]),
                &[None],
                by,
                &categories,
            )
            .await?;
        }
    }
    failed.map_or(Ok(()), Err)
}

async fn apply(
    db: &D1Database,
    target: &[Pending],
    verdicts: &[Option<Verdict>],
    by: &str,
    categories: &[Category],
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
    let mut fixed = Vec::new();
    let mut unfixable = Vec::new();
    let mut moved = Vec::new();
    for (p, verdict) in target.iter().zip(verdicts) {
        let (to, pos) = match *verdict {
            Some(Verdict::FixPos(pos)) => (None, Some(pos)),
            Some(Verdict::Move(to, pos)) => (Some(to), pos),
            _ => continue,
        };
        if pos.is_some() && p.pos == Pos::ShortReading.as_str() {
            unfixable.push(p.id);
            continue;
        }
        if let Some(pos) = pos.filter(|pos| pos.as_str() != p.pos) {
            fixed.push(json!([p.id, pos.as_str(), p.pos]));
        }
        if let Some(to) = to {
            let from: Vec<String> = serde_json::from_str(&p.tags).unwrap_or_default();
            let into = [&categories[to].slug];
            if from.iter().ne(into) {
                moved.push(json!([p.id, into, from]));
            }
        }
        accepted.push(p.id);
    }
    let has_fixed = !fixed.is_empty();
    let fixed = text(&json!(fixed).to_string());
    let has_moved = !moved.is_empty();
    let moved = text(&json!(moved).to_string());
    let changed_ids = "id IN (SELECT json_extract(value, '$[0]') FROM json_each(?1))";
    let changed = |index: u8| {
        format!(
            "(SELECT json_extract(value, '$[{index}]') FROM json_each(?1) WHERE json_extract(value, '$[0]') = submissions.id)"
        )
    };
    if has_fixed {
        statements.push(statement(
            db,
            &format!(
                "UPDATE submissions SET pos = {} WHERE status = 'queued' AND {changed_ids}",
                changed(1)
            ),
            std::slice::from_ref(&fixed),
        )?);
    }
    if has_moved {
        statements.push(statement(
            db,
            &format!(
                "UPDATE submissions SET tags = {} WHERE status = 'queued' AND {changed_ids}",
                changed(1)
            ),
            std::slice::from_ref(&moved),
        )?);
    }
    if !accepted.is_empty() {
        statements.extend(accept(db, &accepted, by)?);
    }
    for (present, rows, column, value) in [
        (has_fixed, &fixed, "pos", changed(2)),
        (has_moved, &moved, "tags", format!("json({})", changed(2))),
    ] {
        if present {
            statements.push(statement(
                db,
                &format!(
                    "UPDATE submissions SET check_result = json_set(COALESCE(check_result, '{{}}'), '$.{column}', {value}) WHERE {changed_ids} AND {column} = {} \
                     AND (status = 'accepted' AND json_extract(check_result, '$.v') = 'ok' OR status = 'rejected' AND reject_code IN ('hidden', 'invalid_category') AND json_extract(check_result, '$.v') IS NULL)",
                    changed(1)
                ),
                std::slice::from_ref(rows),
            )?);
        }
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
        "invalid_category",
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

fn accept(db: &D1Database, ids: &[i64], by: &str) -> Result<Vec<D1PreparedStatement>> {
    let ids = text(&json!(ids).to_string());
    let target = "status = 'queued' AND id IN (SELECT value FROM json_each(?1))";
    let tags_of_target = format!(
        "FROM submissions s, json_each(s.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id IN (COALESCE(t.alias_of, t.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(t.alias_of, t.id))) WHERE s.{}",
        target.replace(" AND id ", " AND s.id ")
    );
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
