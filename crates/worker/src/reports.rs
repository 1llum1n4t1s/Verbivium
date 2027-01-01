use std::collections::VecDeque;

use serde::Deserialize;
use serde_json::json;
use verbivium_core::report::{self, Claim, Code, Kind, Label, Point, Subject};
use worker::{D1Database, D1PreparedStatement, Env};

use crate::http::{ApiError, Result, number, row, rows, statement, text};
use crate::jobs::{Run, bring_any_forward};
use crate::write::NOW;

const MAX_REPORT_CALLS: usize = 10;
const MAX_REPORT_WORDS_PER_DAY: i64 = 100;
const MAX_AUTO_ACTIONS_PER_WEEK: i64 = 30;
const REPORT_FAILURES: i64 = 3;
const REPEAT_DAYS: i64 = 30;
const MAX_REPORT_ERRORS: usize = 3;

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

pub async fn reports(env: &Env, db: &D1Database, run: &mut Run) -> Result<Option<ApiError>> {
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
