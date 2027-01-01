use serde::Deserialize;
use serde_json::json;
use verbivium_core::release::{self, Entry, Group, Source, hex};
use verbivium_core::{Pos, Word};
use worker::{D1Database, Env, console_error};

use crate::http::{ApiError, Result, number, random_bytes, row, rows, statement, text};
use crate::write::{NOW, PRECISE_NOW};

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
