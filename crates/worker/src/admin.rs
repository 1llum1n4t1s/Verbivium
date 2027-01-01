use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use verbivium_core::report::Code;
use worker::{D1Database, Env, Method, Request, Response};

use crate::http::{ApiError, Result, number, private_json, row, rows, statement, text};
use crate::reports::{canonical, lineage, removal_statements, scope_out};
use crate::write::{MAX_BODY, NOW, PRECISE_NOW, accepted_post, accepted_post_in, body, secret};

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
    #[derive(Deserialize)]
    struct Word {
        id: i64,
    }
    let id: i64 = id.parse().map_err(|_| ApiError::not_found())?;
    let word: Option<Word> = row(db, "SELECT id FROM words WHERE id = ?1", &[number(id)]).await?;
    let id = word.ok_or_else(ApiError::not_found)?.id;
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
    const MERGED: &str = "(SELECT id FROM tags WHERE id IN (?1, ?2) OR alias_of IN (?1, ?2))";
    const AFFECTED: &str = "(SELECT id FROM tags WHERE id IN (?1, ?2) OR alias_of IN (?1, ?2) OR parent_id = ?2 OR alias_of IN (SELECT id FROM tags WHERE parent_id = ?2))";
    let reported = format!(
        "(SELECT word_id FROM word_tags WHERE removed_reason = 'report' AND tag_id IN {MERGED})"
    );
    let both = [number(source), number(target)];
    let statements = [
        format!("UPDATE tags SET merged_at = {PRECISE_NOW} WHERE id = ?1 AND {FREE}"),
        format!(
            "UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE parent_id = ?2 AND alias_of IS NULL AND id IN (SELECT tag_id FROM word_tags WHERE removed_at IS NULL AND word_id IN {reported}) AND {FREE}"
        ),
        format!(
            "UPDATE word_tags SET removed_at = COALESCE(removed_at, (SELECT merged_at FROM tags WHERE id = ?1)), removed_reason = 'report' WHERE tag_id IN {AFFECTED} AND removed_reason IS NOT 'report' AND word_id IN {reported} AND {FREE}"
        ),
        format!(
            "INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT word_id, ?2, source_id, (SELECT merged_at FROM tags WHERE id = ?1) FROM word_tags WHERE tag_id = ?1 AND removed_at IS NULL AND {FREE} \
             ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET added_at = CASE WHEN word_tags.removed_at IS NULL THEN word_tags.added_at ELSE excluded.added_at END, removed_at = NULL, removed_reason = NULL"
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
