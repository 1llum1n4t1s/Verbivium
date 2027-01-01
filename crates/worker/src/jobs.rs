use std::collections::VecDeque;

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
use crate::nuntius::{Failure, Nuntius, Reply};
use crate::write::{NOW, PRECISE_NOW};

pub const WEEKLY: &str = "0 0 * * MON";
pub const REVIEW: &str = "*/15 * * * *";
const DUE_BEFORE: &str = "strftime('%Y-%m-%dT00:00:00Z','now','-6 days','weekday 1')";
const MAX_CALLS: usize = 50;
const MAX_REPORT_CALLS: usize = 10;
const MAX_REPORT_WORDS_PER_DAY: i64 = 100;
const MAX_AUTO_ACTIONS_PER_WEEK: i64 = 30;
const REPORT_FAILURES: i64 = 3;
const REPEAT_DAYS: i64 = 30;
const MAX_REPORT_ERRORS: usize = 3;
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

struct Run {
    started: u64,
    calls: usize,
    unusable: usize,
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

    fn exhausted(&self) -> bool {
        self.calls == MAX_CALLS
            || self.unusable == MAX_UNUSABLE
            || Date::now().as_millis() - self.started > MAX_RUN_MILLIS
    }

    async fn ask(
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
        statement(&db, "UPDATE submissions SET reading = '', surface = '', tags = '[]', category_request = NULL WHERE status = 'rejected' AND (tags <> '[]' OR category_request IS NOT NULL) AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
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

fn bring_any_forward<T>(rest: &mut VecDeque<T>) {
    if !rest.is_empty()
        && let Some(chosen) = rest.remove(anywhere() % rest.len())
    {
        rest.push_front(chosen);
    }
}

async fn review_all(env: &Env, db: &D1Database, pending: &[Pending], run: &mut Run) -> Result<()> {
    let categories = categories::load(db).await?.list;
    let items: Vec<Item> = pending.iter().map(|p| p.item(&categories)).collect();
    let mut bundles = Bundles::new(&items);
    let mut errors = 0;
    let mut failed = None;
    let mut unanswered = Vec::new();
    while let Some(range) = bundles.next() {
        if run.exhausted() {
            break;
        }
        let message = review::user_message(&items[range.clone()]);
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
        match review::parse(&reply.text, reply.stop_reason.as_deref(), target.len()) {
            Some(verdicts) => {
                run.unusable = 0;
                let verdicts: Vec<Option<Verdict>> = verdicts.into_iter().map(Some).collect();
                apply(db, target, &verdicts, &reply.model).await?;
            }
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
    if let Some(by) = &run.answered_by {
        for index in unanswered {
            apply(db, std::slice::from_ref(&pending[index]), &[None], by).await?;
        }
    }
    failed.map_or(Ok(()), Err)
}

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
    let mut fixed = Vec::new();
    let mut unfixable = Vec::new();
    for (p, verdict) in target.iter().zip(verdicts) {
        if let Some(Verdict::FixPos(pos)) = verdict {
            if p.pos == Pos::ShortReading.as_str() {
                unfixable.push(p.id);
            } else {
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

pub fn lineage(table: &str) -> String {
    format!("CASE WHEN {table}.kind = 'category' THEN {table}.tag_id ELSE 0 END")
}

pub fn canonical(tag_id: &str) -> String {
    format!("COALESCE((SELECT alias_of FROM tags WHERE id = {tag_id}), {tag_id})")
}

pub fn scope_out(tag: &str) -> String {
    format!(
        "SELECT t.id FROM tags c JOIN tags t ON t.alias_of IS NULL AND (t.id = COALESCE(c.parent_id, c.id) OR t.parent_id = COALESCE(c.parent_id, c.id)) WHERE c.id = {tag}"
    )
}

const AUTO_ACTIONS_LEFT: &str = "(SELECT COUNT(DISTINCT a.word_id) FROM reports a WHERE a.status = 'accepted' AND json_extract(a.check_result, '$.by') IS NOT 'admin' AND a.checked_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-7 days') AND a.word_id <> reports.word_id)";
const DAY_AGO: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day')";

fn id_list(ids: &[i64]) -> String {
    format!("(SELECT value FROM json_each('{}'))", json!(ids))
}

async fn settle(db: &D1Database) -> Result<()> {
    let open = "status = 'open' AND kind IS NOT NULL";
    let same_group = "d.word_id = reports.word_id AND d.kind = reports.kind AND d.tag_id IS reports.tag_id AND d.id <> reports.id";
    let statements = [
        "UPDATE reports SET status = 'held' WHERE status = 'open' AND kind IS NULL".to_string(),
        format!(
            "UPDATE reports SET status = 'dismissed', checked_at = {NOW}, check_result = json_object('by', 'system', 'v', 'gone') WHERE {open} AND (\
             NOT EXISTS (SELECT 1 FROM words w WHERE w.id = reports.word_id AND w.hidden_at IS NULL) \
             OR NOT EXISTS (SELECT 1 FROM word_sources ws WHERE ws.word_id = reports.word_id AND ws.removed_at IS NULL) \
             OR (kind = 'category' AND NOT EXISTS (SELECT 1 FROM word_tags wt JOIN word_sources ws ON ws.word_id = wt.word_id AND ws.source_id = wt.source_id AND ws.removed_at IS NULL WHERE wt.word_id = reports.word_id AND wt.removed_at IS NULL AND {} = reports.tag_id)))",
            canonical("wt.tag_id")
        ),
        format!(
            "UPDATE reports SET status = 'held', checked_at = {NOW}, check_result = json_object('by', 'system', 'v', 'admin') WHERE {open} AND EXISTS (SELECT 1 FROM reports d WHERE d.word_id = reports.word_id AND d.id <> reports.id AND {} = {} AND (d.status = 'closed' OR (d.status IN ('accepted', 'dismissed') AND json_extract(d.check_result, '$.by') = 'admin')))",
            lineage("d"),
            lineage("reports")
        ),
        format!(
            "UPDATE reports SET status = 'held', checked_at = {NOW}, check_result = json_object('by', 'system', 'v', 'joined') WHERE {open} AND EXISTS (SELECT 1 FROM reports d WHERE {same_group} AND d.status = 'held')"
        ),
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

async fn reports(env: &Env, db: &D1Database, run: &mut Run) -> Result<Option<ApiError>> {
    #[derive(Deserialize)]
    struct Candidate {
        word_id: i64,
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
    let mut candidates = VecDeque::from(candidates);
    while let Some(candidate) = candidates.pop_front() {
        if calls == MAX_REPORT_CALLS || run.exhausted() {
            break;
        }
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
                if errors == MAX_REPORT_ERRORS - 1 {
                    bring_any_forward(&mut candidates);
                }
            }
        }
    }
    Ok(failed)
}

enum Judged {
    Skipped,
    Asked,
    Failed(ApiError),
}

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
    let categories: Vec<Named> = rows(
        db,
        "SELECT DISTINCT t.id, t.name, t.parent_id, p.name AS parent_name FROM word_tags wt JOIN tags a ON a.id = wt.tag_id JOIN tags t ON t.id = COALESCE(a.alias_of, a.id) LEFT JOIN tags p ON p.id = t.parent_id WHERE wt.word_id = ?1 AND wt.removed_at IS NULL AND t.status = 'public' ORDER BY t.id",
        &[number(word)],
    )
    .await?;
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
        Err(failure) => return Ok(Judged::Failed(failure.error)),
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
                "UPDATE word_tags SET removed_at = COALESCE(removed_at, {NOW}), removed_reason = 'report' WHERE word_id = {word} AND removed_reason IS NOT 'report' AND {} IN ({scope})",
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
    claimed: String,
}

const CLAIMED_BY_ME: &str = "id = ?1 AND release_attempted_at = ?4";

#[derive(Deserialize)]
struct Row {
    id: i64,
    reading: String,
    surface: String,
    pos: String,
    rank: Option<i64>,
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
    let mut ranked: [Vec<Entry>; Group::ALL.len()] = Default::default();
    for row in found {
        let (Some(bucket), Some(pos)) = (
            row.rank.and_then(|rank| ranked.get_mut(rank as usize)),
            Pos::parse(&row.pos),
        ) else {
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
        &format!("UPDATE tags SET dirty = dirty - ?2, fingerprint = ?3 WHERE {CLAIMED_BY_ME}"),
        &[
            number(tag.id),
            number(tag.dirty),
            text(&fingerprint),
            text(&tag.claimed),
        ],
    )?;
    if fingerprint == tag.fingerprint {
        done.run().await?;
        return Ok(());
    }
    let version = tag.latest.unwrap_or(0) + 1;
    let bucket = env.bucket("FILES")?;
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
            &format!("INSERT INTO tag_releases (tag_id, version, previous_version, created_at, snapshot_at) SELECT ?1, ?2, NULLIF(?2 - 1, 0), {NOW}, ?3 FROM tags WHERE {CLAIMED_BY_ME}"),
            &[number(tag.id), number(version), text(&snapshot), text(&tag.claimed)],
        )?,
        statement(
            db,
            &format!("INSERT INTO release_files (tag_id, version, license_group, format, part, word_count, bytes, sha256, r2_key, excluded) \
             SELECT ?1, ?2, json_extract(value, '$.g'), json_extract(value, '$.f'), json_extract(value, '$.p'), json_extract(value, '$.n'), json_extract(value, '$.b'), json_extract(value, '$.h'), json_extract(value, '$.k'), json_extract(value, '$.x') FROM json_each(?3) \
             WHERE EXISTS (SELECT 1 FROM tags WHERE {CLAIMED_BY_ME})"),
            &[number(tag.id), number(version), text(&json!(records).to_string()), text(&tag.claimed)],
        )?,
        done,
    ])
    .await?;
    Ok(())
}

pub async fn releases(env: &Env) -> Result<()> {
    let db = env.d1("DB")?;
    #[derive(Deserialize)]
    struct Id {
        id: i64,
    }
    let waiting: Vec<Id> = rows(
        &db,
        "SELECT id FROM tags WHERE status = 'public' AND alias_of IS NULL AND dirty > 0 ORDER BY COALESCE(release_attempted_at, ''), updated_at, id LIMIT 3",
        &[],
    )
    .await?;
    for Id { id } in waiting {
        let claimed: Option<DirtyTag> = row(
            &db,
            &format!("UPDATE tags SET release_attempted_at = MAX({PRECISE_NOW}, COALESCE(strftime('%Y-%m-%dT%H:%M:%fZ', release_attempted_at, '+0.001 seconds'), '')) WHERE id = ?1 AND status = 'public' AND alias_of IS NULL AND dirty > 0 RETURNING id, slug, dirty, fingerprint, release_attempted_at AS claimed, (SELECT MAX(version) FROM tag_releases r WHERE r.tag_id = tags.id) AS latest"),
            &[number(id)],
        )
        .await?;
        let Some(tag) = claimed else {
            continue;
        };
        if let Err(error) = publish(env, &db, tag).await {
            console_error!("版を作れません: tag {id}: {error:?}");
        }
    }
    Ok(())
}
