INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'ポケモン', 'ポケモン', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'マリオ', 'マリオ', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'ゼルダの伝説', 'ゼルダの伝説', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'ドラゴンクエスト', 'ドラゴンクエスト', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'モンスターハンター', 'モンスターハンター', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'ファイアーエムブレム', 'ファイアーエムブレム', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'マインクラフト', 'マインクラフト', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'ウマ娘', 'ウマ娘', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'ブルーアーカイブ', 'ブルーアーカイブ', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT '東方project', '東方Project', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at)
SELECT 'リーグ・オブ・レジェンド', 'リーグ・オブ・レジェンド', 'public', id, '2027-01-02T00:00:00Z', '2027-01-02T00:00:00Z' FROM tags WHERE slug = 'ゲーム' AND alias_of IS NULL
ON CONFLICT (slug) DO NOTHING;
