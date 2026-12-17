-- 自由入力のタグを、運営者と AI が作るカテゴリに替える。tags と word_tags はそのまま使う
ALTER TABLE tags ADD COLUMN parent_id INTEGER REFERENCES tags(id);
ALTER TABLE tags ADD COLUMN created_by TEXT NOT NULL DEFAULT 'operator' CHECK (created_by IN ('operator', 'ai'));
-- 「その他」で送られた希望の名前。カテゴリが決まるまで tags は '[]' のまま
ALTER TABLE submissions ADD COLUMN category_request TEXT;
CREATE INDEX tags_parent ON tags (parent_id);
CREATE INDEX submissions_request ON submissions (category_request) WHERE category_request IS NOT NULL;

-- 空の DB でも同じ一覧になるようにする。すでにある行の id と slug は変わらない
INSERT OR IGNORE INTO tags (slug, name, status, created_at, updated_at)
SELECT column1, column2, 'public', strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now') FROM (VALUES
  ('地名', '地名'), ('医学', '医学'), ('ゲーム', 'ゲーム'), ('ff14', 'FF14'), ('vtuber', 'VTuber'), ('アニメ', 'アニメ'), ('漫画', '漫画'),
  ('音楽', '音楽'), ('スポーツ', 'スポーツ'), ('鉄道', '鉄道'), ('it', 'IT'), ('法律', '法律'), ('顔文字', '顔文字'));
-- 承認前のまま残っていた同じ slug の行は公開にする
UPDATE tags SET status = 'public', dirty = dirty + 1, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
WHERE status = 'pending' AND alias_of IS NULL
  AND slug IN ('地名', '医学', 'ゲーム', 'ff14', 'vtuber', 'アニメ', '漫画', '音楽', 'スポーツ', '鉄道', 'it', '法律', '顔文字');
INSERT OR IGNORE INTO tags (slug, name, status, alias_of, created_at, updated_at)
SELECT 'ffxiv', 'FFXIV', 'public', id, strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now') FROM tags WHERE slug = 'ff14' AND alias_of IS NULL;
INSERT OR IGNORE INTO tags (slug, name, status, alias_of, created_at, updated_at)
SELECT 'マンガ', 'マンガ', 'public', id, strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now') FROM tags WHERE slug = '漫画' AND alias_of IS NULL;
-- 表示の名前だけを直す。updated_at は語の更新日なので変えない
UPDATE tags SET name = 'FF14' WHERE slug = 'ff14';
UPDATE tags SET name = 'FFXIV' WHERE slug = 'ffxiv';
UPDATE tags SET name = 'VTuber' WHERE slug = 'vtuber';
UPDATE tags SET name = 'IT' WHERE slug = 'it';
-- 本番の ゲーム の行は ff14 の語を含んでいるので、行は書き足さない
UPDATE tags SET parent_id = (SELECT id FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL) WHERE slug = 'ff14' AND alias_of IS NULL;
