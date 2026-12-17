//! 定期実行: 投稿の検査、週 1 回の掃除、変更のあったタグの版の生成。

use serde::Deserialize;
use serde_json::json;
use verbivium_core::release::{self, Entry, Group, Source, hex};
use verbivium_core::review::{self, Bundles, Item, Verdict};
use verbivium_core::{Pos, Word};
use worker::{D1Database, D1PreparedStatement, Date, Env, console_error};

use crate::http::{ApiError, Result, execute, number, random_bytes, row, rows, statement, text};
use crate::nuntius::Nuntius;
use crate::write::{NOW, PRECISE_NOW};

pub const WEEKLY: &str = "0 0 * * MON";
/// 検査の定期実行。間隔は、1 回の実行が終わるまでの時間（下の上限と呼び出しの時間切れ）より長くして、重ならないようにする。
pub const REVIEW: &str = "*/15 * * * *";
/// 定期の検査の対象は、直近の月曜 0 時（UTC）より前の投稿。週 1 回の区切りはそのままに、残りは次の回へ続ける。
const DUE_BEFORE: &str = "strftime('%Y-%m-%dT00:00:00Z','now','-6 days','weekday 1')";
/// 1 回の実行で AI を呼ぶ回数と、新しい呼び出しを始めてよい時間の上限。
/// 1 回の呼び出しの判定を書く文は 20 未満なので、D1 の 1 実行 1,000 問い合わせに収まる。
const MAX_CALLS: usize = 50;
const MAX_RUN_MILLIS: u64 = 600_000;
/// この回数だけ判定が出なかった語は、保留にする。
const MAX_FAILURES: i64 = 2;
/// 使えない出力がこの回数だけ続いたら、AI の不調とみて、その回は打ち切る。
/// 1 語だけが原因なら、100 語から 1 語まで分ける 7 回で抜ける。
const MAX_UNUSABLE: usize = 10;

#[derive(Deserialize)]
struct Pending {
    id: i64,
    reading: String,
    surface: String,
    pos: String,
    tags: String,
}

impl Pending {
    fn item(&self) -> Item {
        Item {
            reading: self.reading.clone(),
            surface: self.surface.clone(),
            pos: self.pos.clone(),
            tags: serde_json::from_str(&self.tags).unwrap_or_default(),
        }
    }
}

pub async fn cleanup(env: &Env) -> Result<()> {
    let db = env.d1("DB")?;
    // 投稿元を特定する値と、却下した投稿の内容は 90 日で消す
    db.batch(vec![
        statement(&db, "UPDATE submissions SET source_hash = NULL WHERE source_hash IS NOT NULL AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
        statement(&db, "UPDATE submissions SET reading = '', surface = '', tags = '[]' WHERE status = 'rejected' AND tags <> '[]' AND created_at < strftime('%Y-%m-%dT%H:%M:%SZ','now','-90 days')", &[])?,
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
    // 1 人の大量の投稿が他を待たせないよう、利用者（匿名は投稿元）ごとに順番に取る
    let pending: Vec<Pending> = rows(
        &db,
        &format!("SELECT id, reading, surface, pos, tags FROM (SELECT id, reading, surface, pos, tags, ROW_NUMBER() OVER (PARTITION BY COALESCE(user_id, source_hash) ORDER BY id) AS turn FROM submissions WHERE status = 'queued'{due}) ORDER BY turn, id LIMIT 5000"),
        &[],
    )
    .await?;
    if pending.is_empty() {
        return Ok(());
    }
    // AI_CHECK は、nuntius なら AI で検査、accept は手元の確認用で全部受け入れ、他は「待ち」のまま
    match env.var("AI_CHECK").map(|v| v.to_string()).as_deref() {
        Ok("nuntius") => review_all(env, &db, &pending).await,
        Ok("accept") => {
            let ids: Vec<i64> = pending.iter().map(|p| p.id).collect();
            db.batch(accept(&db, &ids, "accept")?).await?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// 束ごとに尋ねて、その都度書き込む。途中で失敗しても、済んだ判定は残る。
async fn review_all(env: &Env, db: &D1Database, pending: &[Pending]) -> Result<()> {
    let items: Vec<Item> = pending.iter().map(Pending::item).collect();
    let mut bundles = Bundles::new(&items);
    let mut nuntius = Nuntius::connect(env).await?;
    let started = Date::now().as_millis();
    let mut calls = 0;
    let mut unusable = 0;
    while let Some(range) = bundles.next() {
        if calls == MAX_CALLS
            || unusable == MAX_UNUSABLE
            || Date::now().as_millis() - started > MAX_RUN_MILLIS
        {
            break;
        }
        calls += 1;
        let message = review::user_message(&items[range.clone()]);
        let reply = nuntius.chat(review::SYSTEM, &message).await?;
        let target = &pending[range.clone()];
        match review::parse(&reply.text, reply.stop_reason.as_deref(), target.len()) {
            Some(verdicts) => {
                unusable = 0;
                let verdicts: Vec<Option<Verdict>> = verdicts.into_iter().map(Some).collect();
                apply(db, target, &verdicts, &reply.model).await?;
            }
            // 出力が使えないときは半分に分けて尋ね直す
            None if range.len() > 1 => {
                unusable += 1;
                bundles.split(range);
            }
            None => {
                unusable += 1;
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

    let accepted = ids_of(Some(Verdict::Accept));
    if !accepted.is_empty() {
        statements.extend(accept(db, &accepted, by)?);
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
    let tags_of_target = format!(
        "FROM submissions s, json_each(s.tags) j JOIN tags t ON t.slug = j.value WHERE s.{}",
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
