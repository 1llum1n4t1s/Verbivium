//! 定期実行: 週 1 回の投稿の検査と、変更のあったタグの版の生成。

use serde::Deserialize;
use serde_json::json;
use verbivium_core::release::{self, Entry, Group, Source, hex};
use verbivium_core::{Pos, Word};
use worker::{D1Database, Env, console_error};

use crate::http::{ApiError, Result, execute, number, random_bytes, row, rows, statement, text};
use crate::write::{NOW, PRECISE_NOW};

pub const WEEKLY: &str = "0 0 * * MON";

#[derive(Deserialize)]
struct Pending {
    id: i64,
}

/// 週次の検査。使う AI は未決なので、判定役が無いうちは何も公開せず「待ち」のまま残す。
/// `AI_CHECK=accept` は手元の動作確認用で、機械検査を通った語をすべて受け入れる。
async fn judge(env: &Env, pending: &[Pending]) -> Vec<i64> {
    let accept_all = env.var("AI_CHECK").is_ok_and(|v| v.to_string() == "accept");
    if accept_all {
        pending.iter().map(|p| p.id).collect()
    } else {
        Vec::new()
    }
}

pub async fn weekly(env: &Env) -> Result<()> {
    let db = env.d1("DB")?;
    // 投稿元を特定する値と、却下した投稿の内容は 90 日で消す
    db.batch(vec![
        statement(&db, "UPDATE submissions SET source_hash = NULL WHERE source_hash IS NOT NULL AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "UPDATE submissions SET reading = '', surface = '', tags = '[]' WHERE status = 'rejected' AND tags <> '[]' AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "UPDATE reports SET source_hash = NULL WHERE source_hash IS NOT NULL AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
    ])
    .await?;
    // 1 人の大量の投稿が他を待たせないよう、投稿元ごとに順番に取る
    let pending: Vec<Pending> = rows(
        &db,
        "SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY source_hash ORDER BY id) AS turn FROM submissions WHERE status = 'queued') ORDER BY turn, id LIMIT 2000",
        &[],
    )
    .await?;
    let accepted = judge(env, &pending).await;
    if accepted.is_empty() {
        return Ok(());
    }
    accept(&db, &accepted).await
}

/// 受け入れた投稿を語とタグに反映する。全部が 1 つのトランザクションになる。
async fn accept(db: &D1Database, ids: &[i64]) -> Result<()> {
    let ids = [text(&json!(ids).to_string())];
    let target = "status = 'queued' AND id IN (SELECT value FROM json_each(?1))";
    let tags_of_target = format!(
        "FROM submissions s, json_each(s.tags) j JOIN tags t ON t.slug = j.value WHERE s.{}",
        target.replace(" AND id ", " AND s.id ")
    );
    let sql = [
        format!(
            "INSERT OR IGNORE INTO words (reading, surface, pos) SELECT reading, surface, pos FROM submissions WHERE {target}"
        ),
        format!(
            "UPDATE submissions SET checked_at = {PRECISE_NOW}, word_id = (SELECT id FROM words w WHERE w.reading = submissions.reading AND w.surface = submissions.surface AND w.pos = submissions.pos) WHERE {target}"
        ),
        format!(
            "UPDATE submissions SET status = 'rejected', reject_code = 'hidden' WHERE {target} AND word_id IN (SELECT id FROM words WHERE hidden_at IS NOT NULL)"
        ),
        // 指定のタグすべてに、すでに入っている語。受け入れて投稿者を記録し、
        // 先の投稿が取り下げられても残るようにする
        format!(
            "UPDATE submissions SET reject_code = 'duplicate' WHERE {target} AND NOT EXISTS (SELECT 1 FROM json_each(submissions.tags) j WHERE NOT EXISTS (SELECT 1 FROM word_tags wt JOIN tags t ON COALESCE(t.alias_of, t.id) = wt.tag_id WHERE t.slug = j.value AND wt.word_id = submissions.word_id AND wt.removed_at IS NULL))"
        ),
        // 新しいタグは、管理者が確認するまで公開しない
        format!(
            "INSERT OR IGNORE INTO tags (slug, name, status, created_at, updated_at) SELECT DISTINCT j.value, j.value, 'pending', {NOW}, {NOW} FROM submissions, json_each(submissions.tags) j WHERE {}",
            target.replace(" AND id ", " AND submissions.id ")
        ),
        format!(
            "INSERT INTO word_sources (word_id, source_id, added_at) SELECT DISTINCT word_id, 1, {NOW} FROM submissions WHERE {target} ON CONFLICT (word_id, source_id) DO UPDATE SET removed_at = NULL, removed_reason = NULL"
        ),
        format!(
            "INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT DISTINCT s.word_id, COALESCE(t.alias_of, t.id), 1, {NOW} {tags_of_target} ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET removed_at = NULL, removed_reason = NULL"
        ),
        format!(
            "UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE id IN (SELECT COALESCE(t.alias_of, t.id) {tags_of_target})"
        ),
        format!("UPDATE submissions SET status = 'accepted' WHERE {target}"),
    ];
    let statements = sql
        .iter()
        .map(|sql| statement(db, sql, &ids))
        .collect::<Result<Vec<_>>>()?;
    db.batch(statements).await?;
    Ok(())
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

const RANK: &str = "CASE s.license_id WHEN 'CC0-1.0' THEN 0 WHEN 'JP-POST' THEN 0 WHEN 'CC-BY-SA-4.0' THEN 1 WHEN 'ODbL-1.0' THEN 2 END";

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
    let mut groups = Vec::new();
    for (rank, group) in [Group::Open, Group::BySa, Group::Odbl]
        .into_iter()
        .enumerate()
    {
        let entries: Vec<Entry> = found
            .iter()
            .filter(|row| row.rank == rank as i64)
            .filter_map(|row| {
                Some(Entry {
                    id: row.id,
                    word: Word {
                        reading: row.reading.clone(),
                        surface: row.surface.clone(),
                        pos: Pos::parse(&row.pos)?,
                    },
                })
            })
            .collect();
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
