use std::collections::BTreeSet;

use verbivium_core::Word;

pub struct Target {
    pub source: i64,
    pub tag: &'static str,
    pub child: fn(&Word) -> Option<&'static str>,
    pub notice: Option<Notice>,
}

pub struct Notice {
    pub marker: String,
    pub text: String,
}

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";
const ROWS_PER_STATEMENT: usize = 300;

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

pub fn generate(words: &BTreeSet<Word>, target: &Target) -> String {
    let words: Vec<&Word> = words.iter().collect();
    let mut sql = String::from("DELETE FROM import_staging;\nDELETE FROM import_guard;\n");
    let source = target.source;
    let rows: Vec<(&Word, &str)> = words
        .iter()
        .flat_map(|&word| {
            std::iter::once(target.tag)
                .chain((target.child)(word))
                .map(move |tag| (word, tag))
        })
        .collect();
    for chunk in rows.chunks(ROWS_PER_STATEMENT) {
        let values: Vec<String> = chunk
            .iter()
            .map(|(word, tag)| {
                let tag = quote(tag);
                format!(
                    "({},{},{},{tag},{tag})",
                    quote(&word.reading),
                    quote(&word.surface),
                    quote(word.pos.as_str()),
                )
            })
            .collect();
        sql.push_str(&format!(
            "INSERT INTO import_staging (reading,surface,pos,tag,tag_name) VALUES {};\n",
            values.join(",")
        ));
    }
    let guard = "(SELECT ok FROM import_guard) = 1";
    let missing_tag = "NOT EXISTS (SELECT 1 FROM import_staging s WHERE s.word_id = word_tags.word_id AND s.tag_id = word_tags.tag_id) AND word_tags.tag_id IN (SELECT tag_id FROM import_staging)";
    let reported = |table: &str| {
        format!(
            "EXISTS (SELECT 1 FROM word_tags r WHERE r.word_id = {table}.word_id AND r.removed_reason = 'report' \
AND COALESCE((SELECT alias_of FROM tags WHERE id = r.tag_id), r.tag_id) IN (COALESCE((SELECT alias_of FROM tags WHERE id = {table}.tag_id), {table}.tag_id), (SELECT parent_id FROM tags WHERE id = {table}.tag_id)))"
        )
    };
    let (reported_s, reported) = (reported("s"), reported("import_staging"));
    let (renewed, relabel) = match &target.notice {
        None => (String::new(), String::new()),
        Some(notice) => {
            let stale = format!(
                "(SELECT instr(notice, {}) FROM sources WHERE id = {source}) = 0",
                quote(&notice.marker)
            );
            let text = quote(&notice.text);
            (
                format!("\n  UNION SELECT tag_id FROM import_staging WHERE {stale}"),
                format!(
                    "UPDATE sources SET notice = replace({text}, '{{date}}', date('now')) WHERE id = {source} AND {guard} AND {stale};\n"
                ),
            )
        }
    };
    sql.push_str(&format!(
        "INSERT INTO import_guard SELECT CASE WHEN \
(SELECT COUNT(*) FROM (SELECT DISTINCT reading, surface, pos, tag FROM import_staging)) * 10 >= \
(SELECT COUNT(*) FROM word_tags wt JOIN tags t ON t.id = wt.tag_id WHERE wt.source_id = {source} AND wt.removed_at IS NULL AND t.slug IN (SELECT tag FROM import_staging)) * 8 THEN 1 ELSE 0 END;
INSERT OR IGNORE INTO words (reading, surface, pos) SELECT DISTINCT reading, surface, pos FROM import_staging WHERE {guard};
INSERT OR IGNORE INTO tags (slug, name, status, created_at, updated_at) SELECT DISTINCT tag, tag_name, 'public', {NOW}, {NOW} FROM import_staging WHERE {guard};
UPDATE import_staging SET
  word_id = (SELECT id FROM words w WHERE w.reading = import_staging.reading AND w.surface = import_staging.surface AND w.pos = import_staging.pos),
  tag_id = (SELECT id FROM tags t WHERE t.slug = import_staging.tag)
WHERE {guard};
UPDATE tags SET dirty = dirty + 1, updated_at = {NOW} WHERE {guard} AND id IN (
  SELECT s.tag_id FROM import_staging s WHERE NOT EXISTS (SELECT 1 FROM word_tags wt JOIN word_sources ws ON ws.word_id = wt.word_id AND ws.source_id = wt.source_id AND ws.removed_at IS NULL WHERE wt.word_id = s.word_id AND wt.tag_id = s.tag_id AND wt.source_id = {source} AND wt.removed_at IS NULL) AND NOT {reported_s}
  UNION SELECT word_tags.tag_id FROM word_tags WHERE source_id = {source} AND removed_at IS NULL AND {missing_tag}{renewed});
{relabel}INSERT INTO word_sources (word_id, source_id, added_at) SELECT DISTINCT word_id, {source}, {NOW} FROM import_staging WHERE {guard}
  ON CONFLICT (word_id, source_id) DO UPDATE SET removed_at = NULL, removed_reason = NULL;
INSERT INTO word_tags (word_id, tag_id, source_id, added_at, removed_at, removed_reason) SELECT DISTINCT word_id, tag_id, {source}, {NOW}, CASE WHEN {reported} THEN {NOW} END, CASE WHEN {reported} THEN 'report' END FROM import_staging WHERE {guard}
  ON CONFLICT (word_id, tag_id, source_id) DO UPDATE SET removed_at = excluded.removed_at, removed_reason = excluded.removed_reason WHERE word_tags.removed_at IS NOT NULL AND word_tags.removed_reason IS NOT 'report';
UPDATE word_tags SET removed_at = {NOW}, removed_reason = 'source_removed' WHERE {guard} AND source_id = {source} AND removed_at IS NULL AND {missing_tag};
UPDATE word_sources SET removed_at = {NOW}, removed_reason = 'source_removed' WHERE {guard} AND source_id = {source} AND removed_at IS NULL
  AND NOT EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = word_sources.word_id AND wt.source_id = {source} AND wt.removed_at IS NULL)
  AND NOT EXISTS (SELECT 1 FROM import_staging s WHERE s.word_id = word_sources.word_id);
UPDATE sources SET last_imported_at = {NOW} WHERE id = {source} AND {guard};
DELETE FROM import_staging;
-- 何も反映しなかったときは、NOT NULL 違反で実行を失敗させて知らせる
INSERT INTO import_guard (ok) SELECT NULL FROM import_guard WHERE ok = 0;
"
    ));
    sql
}
