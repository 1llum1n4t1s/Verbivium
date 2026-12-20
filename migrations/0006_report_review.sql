-- 指摘（旧: 通報）を AI で判定して処理する
ALTER TABLE reports ADD COLUMN kind TEXT CHECK (kind IN ('reading','surface','category','private','offensive','other')); -- 移行前の行は NULL
ALTER TABLE reports ADD COLUMN tag_id INTEGER REFERENCES tags(id); -- kind='category' のときだけ。別名でない tags.id
ALTER TABLE reports ADD COLUMN check_result TEXT; -- 判定の記録（JSON）。AI の応答の本文は入れない
ALTER TABLE reports ADD COLUMN checked_at TEXT;  -- open でなくなった時刻
CREATE INDEX reports_status ON reports (status, id);
CREATE INDEX reports_word ON reports (word_id, kind, tag_id);
CREATE INDEX reports_source ON reports (source_hash, created_at);
-- 移行前の指摘は AI へ送ると説明していないので、AI に渡さず管理者が見る
UPDATE reports SET status = 'held' WHERE status = 'open';
