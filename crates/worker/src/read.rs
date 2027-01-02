use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use verbivium_core::release::{FORMAT_NAMES, Group, license_url};
use verbivium_core::{Pos, tag_search_forms, word_search_forms};
use worker::{D1Database, Env, Request, Response};

use crate::http::{
    ApiError, Result, cached_json, decode_cursor, encode, number, response, row, rows, text,
};
use crate::write::TERMS_VERSION;

fn query(req: &Request, name: &str) -> Result<Option<String>> {
    Ok(req
        .url()?
        .query_pairs()
        .find(|(key, value)| key == name && !value.is_empty())
        .map(|(_, value)| value.into_owned()))
}

fn limit(req: &Request) -> Result<i64> {
    match query(req, "limit")? {
        None => Ok(50),
        Some(value) => value
            .parse()
            .ok()
            .filter(|n| (1..=200).contains(n))
            .ok_or_else(|| ApiError::invalid("limit は 1〜200 です")),
    }
}

fn group(req: &Request) -> Result<Group> {
    match query(req, "group")? {
        None => Ok(Group::Open),
        Some(value) => Group::parse(&value)
            .ok_or_else(|| ApiError::invalid("group は open・by-sa・odbl・gpl のどれかです")),
    }
}

fn page<T: Serialize>(mut items: Vec<T>, limit: i64, key: impl Fn(&T) -> String) -> Value {
    let more = items.len() as i64 > limit;
    items.truncate(limit as usize);
    let next = more
        .then(|| items.last().map(|item| encode(key(item).as_bytes())))
        .flatten();
    json!({"items": items, "next_cursor": next})
}

pub fn meta(req: &Request) -> Result<Response> {
    cached_json(
        req,
        300,
        &json!({
            "api_version": 1,
            "formats": FORMAT_NAMES,
            "groups": Group::ALL,
            "pos": Pos::ALL,
            "terms_version": TERMS_VERSION,
            "terms_url": "https://verbivium.com/terms",
            "limits": {"words_per_submission": crate::write::MAX_BATCH},
        }),
    )
}

#[derive(Serialize, Deserialize)]
struct TagSummary {
    slug: String,
    name: String,
    description: String,
    latest_version: Option<i64>,
    word_count: i64,
    updated_at: String,
    #[serde(deserialize_with = "tag_ref")]
    parent: Option<TagRef>,
}

#[derive(Serialize, Deserialize)]
struct TagRef {
    slug: String,
    name: String,
}

fn tag_ref<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> std::result::Result<Option<TagRef>, D::Error> {
    Option::<String>::deserialize(value)?
        .map(|json| serde_json::from_str(&json).map_err(serde::de::Error::custom))
        .transpose()
}

const TAG_COLUMNS: &str = "slug, name, description, (SELECT MAX(version) FROM tag_releases r WHERE r.tag_id = t.id) AS latest_version, (SELECT COALESCE(SUM(word_count), 0) FROM release_files f WHERE f.tag_id = t.id AND f.format = 'json' AND f.version = (SELECT MAX(version) FROM tag_releases r WHERE r.tag_id = t.id)) AS word_count, updated_at, (SELECT json_object('slug', p.slug, 'name', p.name) FROM tags p WHERE p.id = t.parent_id AND p.status = 'public' AND p.alias_of IS NULL) AS parent";

fn search_query(req: &Request) -> Result<String> {
    let search = query(req, "q")?.unwrap_or_default();
    if search.chars().count() > 50 {
        return Err(ApiError::invalid("q が長すぎます"));
    }
    Ok(search)
}

const TAG_MATCH: &str = "status = 'public' AND alias_of IS NULL AND (?2 = '[]' \
OR EXISTS (SELECT 1 FROM json_each(?2) f WHERE instr(t.slug, f.value) > 0 OR instr(lower(t.name), f.value) > 0) \
OR t.id IN (SELECT a.alias_of FROM tags a, json_each(?2) f WHERE a.alias_of IS NOT NULL AND (instr(a.slug, f.value) > 0 OR instr(lower(a.name), f.value) > 0)))";

fn child_filter(number: u8) -> String {
    format!(
        "(?{number} = '' OR t.parent_id = (SELECT COALESCE(p.alias_of, p.id) FROM tags p WHERE p.slug = ?{number}))"
    )
}

fn words_cursor(cursor: &str) -> Result<(i64, String)> {
    let decoded = decode_cursor(cursor)?;
    decoded
        .strip_prefix("w:")
        .and_then(|rest| rest.split_once(':'))
        .and_then(|(count, slug)| Some((count.parse().ok()?, slug.to_string())))
        .ok_or_else(|| ApiError::invalid("cursor が正しくありません"))
}

pub async fn tags(req: &Request, db: &D1Database) -> Result<Response> {
    let limit = limit(req)?;
    let forms = json!(tag_search_forms(&search_query(req)?)).to_string();
    let parent = query(req, "parent")?.unwrap_or_default();
    let cursor = query(req, "cursor")?;
    match query(req, "sort")?.as_deref() {
        None => {
            let after = match cursor {
                Some(cursor) => decode_cursor(&cursor)?,
                None => String::new(),
            };
            let items: Vec<TagSummary> = rows(
                db,
                &format!("SELECT {TAG_COLUMNS} FROM tags t WHERE slug > ?1 AND {TAG_MATCH} AND {} ORDER BY slug LIMIT ?3", child_filter(4)),
                &[text(&after), text(&forms), number(limit + 1), text(&parent)],
            )
            .await?;
            cached_json(req, 300, &page(items, limit, |tag| tag.slug.clone()))
        }
        Some("words") => {
            let (count, after) = match cursor {
                Some(cursor) => words_cursor(&cursor)?,
                None => (i64::from(i32::MAX), String::new()),
            };
            let items: Vec<TagSummary> = rows(
                db,
                &format!("SELECT * FROM (SELECT {TAG_COLUMNS} FROM tags t WHERE {TAG_MATCH} AND {}) WHERE word_count < ?4 OR (word_count = ?4 AND slug > ?1) ORDER BY word_count DESC, slug LIMIT ?3", child_filter(5)),
                &[text(&after), text(&forms), number(limit + 1), number(count), text(&parent)],
            )
            .await?;
            let next = |tag: &TagSummary| format!("w:{}:{}", tag.word_count, tag.slug);
            cached_json(req, 300, &page(items, limit, next))
        }
        Some(_) => Err(ApiError::invalid("sort は words だけです")),
    }
}

const SHOWN_CHILDREN: i64 = 4;

pub async fn overview(req: &Request, db: &D1Database) -> Result<Response> {
    #[derive(Deserialize)]
    struct Found {
        id: i64,
        parent_id: Option<i64>,
        slug: String,
        name: String,
        word_count: i64,
        updated_at: String,
        siblings: i64,
        filled: i64,
    }
    let found: Vec<Found> = rows(
        db,
        &format!(
            "SELECT * FROM (SELECT *, COUNT(*) OVER (PARTITION BY parent_id) AS siblings, SUM(word_count > 0) OVER () AS filled, ROW_NUMBER() OVER (PARTITION BY parent_id ORDER BY word_count DESC, slug) AS turn \
             FROM (SELECT t.id, t.parent_id, {TAG_COLUMNS} FROM tags t WHERE status = 'public' AND alias_of IS NULL)) WHERE parent_id IS NULL OR turn <= ?1 ORDER BY word_count DESC, slug"
        ),
        &[number(SHOWN_CHILDREN)],
    )
    .await?;
    let brief = |tag: &Found| json!({"slug": tag.slug, "name": tag.name, "word_count": tag.word_count, "updated_at": tag.updated_at});
    let items: Vec<Value> = found
        .iter()
        .filter(|tag| tag.parent_id.is_none())
        .map(|tag| {
            let children: Vec<&Found> = found
                .iter()
                .filter(|child| child.parent_id == Some(tag.id))
                .collect();
            let mut item = brief(tag);
            item["child_count"] = json!(children.first().map_or(0, |child| child.siblings));
            item["children"] = children.into_iter().map(brief).collect();
            item
        })
        .collect();
    let filled = found.first().map_or(0, |tag| tag.filled);
    cached_json(req, 300, &json!({"count": filled, "items": items}))
}

#[derive(Deserialize)]
struct TagRow {
    id: i64,
    canonical: Option<String>,
}

enum Found {
    Tag(i64),
    Moved { id: i64, canonical: String },
}

async fn find_tag(db: &D1Database, slug: &str) -> Result<Found> {
    let tag: TagRow = row(
        db,
        "SELECT t.id AS id, c.slug AS canonical FROM tags t LEFT JOIN tags c ON c.id = t.alias_of WHERE t.slug = ?1 AND (t.status = 'public' OR c.status = 'public')",
        &[text(slug)],
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    Ok(match tag.canonical {
        Some(canonical) => Found::Moved {
            id: tag.id,
            canonical,
        },
        None => Found::Tag(tag.id),
    })
}

fn moved(req: &Request, canonical: &str) -> Result<Response> {
    let url = req.url()?;
    let mut to = worker::Url::parse("https://x/").map_err(|_| ApiError::not_found())?;
    to.path_segments_mut()
        .map_err(|()| ApiError::not_found())?
        .clear()
        .push(canonical);
    let mut segments: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    *segments.get_mut(3).ok_or_else(ApiError::not_found)? = &to.path()[1..];
    let mut location = format!("/{}", segments.join("/"));
    if let Some(query) = url.query() {
        location = format!("{location}?{query}");
    }
    response(308, Vec::new(), &[("Location", &location)])
}

#[derive(Deserialize)]
struct GroupCount {
    license_group: String,
    word_count: i64,
}

async fn tag_detail(req: &Request, db: &D1Database, id: i64) -> Result<Response> {
    let tag: TagSummary = row(
        db,
        &format!("SELECT {TAG_COLUMNS} FROM tags t WHERE id = ?1"),
        &[number(id)],
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    let counts: Vec<GroupCount> = rows(
        db,
        "SELECT license_group, SUM(word_count) AS word_count FROM release_files WHERE tag_id = ?1 AND format = 'json' AND version = ?2 GROUP BY license_group",
        &[number(id), number(tag.latest_version.unwrap_or(0))],
    )
    .await?;
    let groups: serde_json::Map<String, Value> = counts
        .into_iter()
        .map(|c| (c.license_group, json!({"word_count": c.word_count})))
        .collect();
    let children: Vec<TagRef> = rows(
        db,
        "SELECT slug, name FROM tags WHERE parent_id = ?1 AND status = 'public' AND alias_of IS NULL ORDER BY slug",
        &[number(id)],
    )
    .await?;
    cached_json(
        req,
        300,
        &json!({
            "slug": tag.slug, "name": tag.name, "description": tag.description, "status": "public",
            "latest_version": tag.latest_version, "updated_at": tag.updated_at, "groups": groups,
            "parent": tag.parent, "children": children,
        }),
    )
}

#[derive(Serialize, Deserialize)]
struct Version {
    version: i64,
    previous_version: Option<i64>,
    created_at: String,
}

async fn releases(req: &Request, db: &D1Database, id: i64) -> Result<Response> {
    let limit = limit(req)?;
    let before = match query(req, "cursor")? {
        Some(cursor) => decode_cursor(&cursor)?
            .parse()
            .map_err(|_| ApiError::invalid("cursor が正しくありません"))?,
        None => i64::from(i32::MAX),
    };
    let items: Vec<Version> = rows(
        db,
        "SELECT version, previous_version, created_at FROM tag_releases WHERE tag_id = ?1 AND version < ?2 ORDER BY version DESC LIMIT ?3",
        &[number(id), number(before), number(limit + 1)],
    )
    .await?;
    cached_json(req, 300, &page(items, limit, |v| v.version.to_string()))
}

#[derive(Serialize, Deserialize)]
struct SourceInfo {
    #[serde(deserialize_with = "as_string")]
    id: String,
    name: String,
    url: String,
    license_id: String,
    attribution: String,
    notice: String,
    terms_url: String,
}

fn as_string<'de, D: serde::Deserializer<'de>>(value: D) -> std::result::Result<String, D::Error> {
    Ok(match Value::deserialize(value)? {
        Value::String(text) => text,
        Value::Number(n) => format!("{}", n.as_f64().unwrap_or_default() as i64),
        other => other.to_string(),
    })
}

const SOURCE_COLUMNS: &str = "id, name, url, license_id, attribution, notice, terms_url";

const SOURCES_WITH_LIVE_WORDS: &str = "EXISTS (SELECT 1 FROM word_tags wt JOIN word_sources ws ON ws.word_id = wt.word_id AND ws.source_id = wt.source_id AND ws.removed_at IS NULL WHERE wt.tag_id = ?1 AND wt.source_id = sources.id AND wt.removed_at IS NULL)";

const SOURCES_EVER_IN_TAG: &str =
    "EXISTS (SELECT 1 FROM word_tags wt WHERE wt.tag_id = ?1 AND wt.source_id = sources.id)";

async fn sources_of_group(
    db: &D1Database,
    group: Group,
    tag: i64,
    in_tag: &str,
) -> Result<Vec<SourceInfo>> {
    let all: Vec<SourceInfo> = rows(
        db,
        &format!("SELECT {SOURCE_COLUMNS} FROM sources WHERE {in_tag} ORDER BY id"),
        &[number(tag)],
    )
    .await?;
    Ok(all
        .into_iter()
        .filter(|s| Group::of_license(&s.license_id) == Some(group))
        .collect())
}

fn license(group: Group, sources: &[SourceInfo]) -> Value {
    let mut ids: Vec<&str> = sources.iter().map(|s| s.license_id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    json!({
        "group": group,
        "license_ids": ids,
        "license_urls": ids.iter().map(|id| license_url(id)).collect::<Vec<_>>(),
        "share_alike": group != Group::Open,
    })
}

#[derive(Deserialize)]
struct FileRow {
    format: String,
    part: i64,
    word_count: i64,
    bytes: i64,
    sha256: String,
    r2_key: String,
    excluded: String,
}

fn files_base(req: &Request, env: &Env) -> Result<String> {
    let base = env.var("FILES_BASE_URL")?.to_string();
    Ok(match base.strip_prefix('/') {
        Some(path) => format!("{}/{path}", req.url()?.origin().ascii_serialization()),
        None => base,
    })
}

async fn release(
    req: &Request,
    env: &Env,
    db: &D1Database,
    id: i64,
    slug: &str,
    version: &str,
) -> Result<Response> {
    let group = group(req)?;
    if version == "latest" {
        let latest: Version = row(
            db,
            "SELECT version, previous_version, created_at FROM tag_releases WHERE tag_id = ?1 ORDER BY version DESC LIMIT 1",
            &[number(id)],
        )
        .await?
        .ok_or_else(ApiError::not_found)?;
        let url = req.url()?;
        let path = url.path().trim_end_matches('/').trim_end_matches("latest");
        let location = format!("{path}{}?group={}", latest.version, group.as_str());
        return response(
            302,
            Vec::new(),
            &[
                ("Location", &location),
                ("Cache-Control", "public, max-age=300"),
            ],
        );
    }
    let version: i64 = version.parse().map_err(|_| ApiError::not_found())?;
    let found: Version = row(
        db,
        "SELECT version, previous_version, created_at FROM tag_releases WHERE tag_id = ?1 AND version = ?2",
        &[number(id), number(version)],
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    let files: Vec<FileRow> = rows(
        db,
        "SELECT format, part, word_count, bytes, sha256, r2_key, excluded FROM release_files WHERE tag_id = ?1 AND version = ?2 AND license_group = ?3 ORDER BY format, part",
        &[number(id), number(version), text(group.as_str())],
    )
    .await?;
    let sources = sources_of_group(db, group, id, SOURCES_EVER_IN_TAG).await?;
    let base = files_base(req, env)?;
    let word_count: i64 = files
        .iter()
        .filter(|f| f.format == "json")
        .map(|f| f.word_count)
        .sum();
    let files: Vec<Value> = files
        .into_iter()
        .map(|f| {
            json!({
                "format": f.format, "part": f.part, "url": format!("{base}/{}", f.r2_key),
                "bytes": f.bytes, "sha256": f.sha256, "word_count": f.word_count,
                "excluded": serde_json::from_str::<Value>(&f.excluded).unwrap_or_default(),
            })
        })
        .collect();
    cached_json(
        req,
        300,
        &json!({
            "tag": slug, "version": found.version, "previous_version": found.previous_version,
            "created_at": found.created_at, "group": group, "word_count": word_count,
            "license": license(group, &sources), "sources": sources, "files": files,
        }),
    )
}

#[derive(Serialize, Deserialize)]
struct WordItem {
    #[serde(deserialize_with = "as_string")]
    id: String,
    reading: String,
    surface: String,
    pos: String,
}

const GROUP_RANK: &str = "CASE s.license_id WHEN 'CC0-1.0' THEN 0 WHEN 'JP-POST' THEN 0 WHEN 'CC-BY-SA-4.0' THEN 1 WHEN 'ODbL-1.0' THEN 2 WHEN 'GPL-2.0-only' THEN 3 END";

fn offset(req: &Request) -> Result<i64> {
    let Some(value) = query(req, "offset")? else {
        return Ok(0);
    };
    if query(req, "cursor")?.is_some() {
        return Err(ApiError::invalid("offset と cursor は同時に指定できません"));
    }
    value
        .parse()
        .ok()
        .filter(|n| (0..=10_000_000).contains(n))
        .ok_or_else(|| ApiError::invalid("offset は 0〜10000000 です"))
}

async fn words(req: &Request, db: &D1Database, id: i64) -> Result<Response> {
    let group = group(req)?;
    let limit = limit(req)?;
    let after: i64 = match query(req, "cursor")? {
        Some(cursor) => decode_cursor(&cursor)?
            .parse()
            .map_err(|_| ApiError::invalid("cursor が正しくありません"))?,
        None => 0,
    };
    let skip = offset(req)?;
    let [reading, surface, narrow] = word_search_forms(&search_query(req)?);
    let items: Vec<WordItem> = rows(
        db,
        &format!(
            "SELECT w.id AS id, w.reading, w.surface, w.pos FROM word_tags wt \
             CROSS JOIN words w ON w.id = wt.word_id \
             CROSS JOIN word_sources ws ON ws.word_id = w.id AND ws.source_id = wt.source_id AND ws.removed_at IS NULL \
             CROSS JOIN sources s ON s.id = ws.source_id \
             WHERE wt.tag_id = ?1 AND wt.word_id > ?2 AND wt.removed_at IS NULL AND w.hidden_at IS NULL \
             AND (?6 = '' OR instr(w.reading, ?5) > 0 OR instr(w.surface, ?6) > 0 OR instr(w.surface, ?7) > 0) \
             GROUP BY wt.word_id HAVING MIN({GROUP_RANK}) = ?3 ORDER BY wt.word_id LIMIT ?4 OFFSET ?8"
        ),
        &[
            number(id),
            number(after),
            number(group as i64),
            number(limit + 1),
            text(&reading),
            text(&surface),
            text(&narrow),
            number(skip),
        ],
    )
    .await?;
    let sources = sources_of_group(db, group, id, SOURCES_WITH_LIVE_WORDS).await?;
    let mut value = page(items, limit, |word| word.id.clone());
    value["license"] = license(group, &sources);
    value["sources"] = json!(sources);
    cached_json(req, 60, &value)
}

#[derive(Deserialize)]
struct WordRow {
    reading: String,
    surface: String,
    pos: String,
    hidden_at: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Slug {
    slug: String,
}

pub async fn word(req: &Request, db: &D1Database, id: &str) -> Result<Response> {
    let id: i64 = id.parse().map_err(|_| ApiError::not_found())?;
    let word: WordRow = row(
        db,
        "SELECT reading, surface, pos, hidden_at FROM words WHERE id = ?1",
        &[number(id)],
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    let sources: Vec<SourceInfo> = rows(
        db,
        &format!("SELECT {SOURCE_COLUMNS} FROM sources WHERE id IN (SELECT source_id FROM word_sources WHERE word_id = ?1 AND removed_at IS NULL) ORDER BY id"),
        &[number(id)],
    )
    .await?;
    let tags: Vec<Slug> = rows(
        db,
        "SELECT DISTINCT t.slug FROM word_tags wt JOIN tags t ON t.id = wt.tag_id WHERE wt.word_id = ?1 AND wt.removed_at IS NULL AND t.status = 'public' AND t.alias_of IS NULL ORDER BY t.slug",
        &[number(id)],
    )
    .await?;
    let removed = if word.hidden_at.is_some() {
        Some("hidden")
    } else if sources.is_empty() {
        Some("removed")
    } else {
        None
    };
    if removed.is_none() && tags.is_empty() {
        return Err(ApiError::not_found());
    }
    let value = match removed {
        Some(reason) => json!({"id": id.to_string(), "removed": reason}),
        None => json!({
            "id": id.to_string(), "reading": word.reading, "surface": word.surface, "pos": word.pos,
            "tags": tags.into_iter().map(|t| t.slug).collect::<Vec<_>>(), "sources": sources,
        }),
    };
    cached_json(req, 300, &value)
}

pub async fn sources(req: &Request, db: &D1Database, id: Option<&str>) -> Result<Response> {
    let all: Vec<SourceInfo> = rows(
        db,
        &format!("SELECT {SOURCE_COLUMNS} FROM sources ORDER BY id"),
        &[],
    )
    .await?;
    match id {
        None => cached_json(req, 300, &json!({"items": all, "next_cursor": null})),
        Some(id) => {
            let source = all
                .into_iter()
                .find(|s| s.id == id)
                .ok_or_else(ApiError::not_found)?;
            cached_json(req, 300, &source)
        }
    }
}

pub async fn tag(
    req: &Request,
    env: &Env,
    db: &D1Database,
    slug: &str,
    rest: &[&str],
) -> Result<Response> {
    let id = match find_tag(db, slug).await? {
        Found::Moved { id, canonical } => match rest {
            ["releases", version, ..] if version.parse::<i64>().is_ok() => id,
            _ => return moved(req, &canonical),
        },
        Found::Tag(id) => id,
    };
    match rest {
        [] => tag_detail(req, db, id).await,
        ["releases"] => releases(req, db, id).await,
        ["releases", version] => release(req, env, db, id, slug, version).await,
        ["words"] => words(req, db, id).await,
        _ => Err(ApiError::not_found()),
    }
}
