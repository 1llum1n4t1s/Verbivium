-- 人名のカテゴリを足し、VTuber をその子にする
INSERT OR IGNORE INTO tags (slug, name, status, created_at, updated_at)
VALUES ('人名', '人名', 'public', strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now'));
UPDATE tags SET parent_id = (SELECT id FROM tags WHERE slug = '人名' AND alias_of IS NULL AND parent_id IS NULL)
WHERE slug = 'vtuber' AND alias_of IS NULL;
-- 子の語は親にも入れる。出典は子の行と同じにして、ライセンスのまとまりを保つ
INSERT OR IGNORE INTO word_tags (word_id, tag_id, source_id, added_at)
SELECT w.word_id, c.parent_id, w.source_id, strftime('%Y-%m-%dT%H:%M:%SZ','now')
FROM word_tags w JOIN tags c ON c.id = w.tag_id
WHERE c.slug = 'vtuber' AND w.removed_at IS NULL AND c.parent_id IS NOT NULL;
-- 語が入ったら、次の版の生成で配る
UPDATE tags SET dirty = dirty + 1, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
WHERE slug = '人名' AND EXISTS (SELECT 1 FROM word_tags w WHERE w.tag_id = tags.id AND w.removed_at IS NULL);
