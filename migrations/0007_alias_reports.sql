UPDATE reports SET tag_id = (SELECT alias_of FROM tags WHERE id = reports.tag_id)
WHERE tag_id IN (SELECT id FROM tags WHERE alias_of IS NOT NULL);
CREATE INDEX word_tags_tag_source ON word_tags (tag_id, source_id);
