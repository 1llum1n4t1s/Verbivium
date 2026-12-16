CREATE TABLE sources (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  url TEXT NOT NULL,
  license_id TEXT NOT NULL,
  attribution TEXT NOT NULL,
  notice TEXT NOT NULL DEFAULT '',
  terms_url TEXT NOT NULL DEFAULT '',
  last_imported_at TEXT
);

INSERT INTO sources (id, slug, name, url, license_id, attribution, terms_url) VALUES
  (1, 'user', '利用者の投稿', 'https://verbivium.com/', 'CC0-1.0', 'Verbivium の投稿者', 'https://verbivium.com/terms'),
  (2, 'jp-post', '日本郵便 郵便番号データ', 'https://www.post.japanpost.jp/service/search/zipcode/download/', 'JP-POST', '日本郵便株式会社', 'https://www.post.japanpost.jp/service/search/zipcode/download/readme.html');

CREATE TABLE words (
  id INTEGER PRIMARY KEY,
  reading TEXT NOT NULL,
  surface TEXT NOT NULL,
  pos TEXT NOT NULL,
  hidden_at TEXT,
  hidden_reason TEXT,
  UNIQUE (reading, surface, pos)
);

CREATE TABLE word_sources (
  word_id INTEGER NOT NULL REFERENCES words(id),
  source_id INTEGER NOT NULL REFERENCES sources(id),
  added_at TEXT NOT NULL,
  removed_at TEXT,
  removed_reason TEXT,
  PRIMARY KEY (word_id, source_id)
);

CREATE TABLE tags (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'public')),
  alias_of INTEGER REFERENCES tags(id),
  -- 版を作り直す必要がある変更の数
  dirty INTEGER NOT NULL DEFAULT 0,
  fingerprint TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  merged_at TEXT,
  -- 版の生成を最後に試した時刻。失敗するタグが他を止めないように、順番に使う
  release_attempted_at TEXT
);

-- 同じ語とタグでも、取込と投稿は別々に記録する
CREATE TABLE word_tags (
  word_id INTEGER NOT NULL REFERENCES words(id),
  tag_id INTEGER NOT NULL REFERENCES tags(id),
  source_id INTEGER NOT NULL REFERENCES sources(id),
  added_at TEXT NOT NULL,
  removed_at TEXT,
  removed_reason TEXT,
  PRIMARY KEY (word_id, tag_id, source_id)
);
CREATE INDEX word_tags_tag ON word_tags (tag_id, word_id);

CREATE TABLE submissions (
  id INTEGER PRIMARY KEY,
  user_id TEXT,
  batch_id TEXT NOT NULL,
  idx INTEGER NOT NULL,
  source_hash TEXT,
  withdraw_token_hash TEXT NOT NULL,
  reading TEXT NOT NULL,
  surface TEXT NOT NULL,
  pos TEXT NOT NULL,
  tags TEXT NOT NULL,
  terms_version TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'held', 'accepted', 'rejected', 'withdrawn')),
  check_result TEXT,
  reject_code TEXT,
  word_id INTEGER REFERENCES words(id),
  via TEXT,
  created_at TEXT NOT NULL,
  checked_at TEXT,
  UNIQUE (batch_id, idx)
);
CREATE INDEX submissions_source ON submissions (source_hash, created_at);
CREATE INDEX submissions_status ON submissions (status, id);
CREATE INDEX submissions_word ON submissions (word_id);

CREATE TABLE tag_releases (
  tag_id INTEGER NOT NULL REFERENCES tags(id),
  version INTEGER NOT NULL,
  previous_version INTEGER,
  created_at TEXT NOT NULL,
  -- 語を読み込んだ時刻。これより前に受け入れた投稿は、この版に入っている
  snapshot_at TEXT NOT NULL,
  PRIMARY KEY (tag_id, version)
);

CREATE TABLE release_files (
  tag_id INTEGER NOT NULL,
  version INTEGER NOT NULL,
  license_group TEXT NOT NULL,
  format TEXT NOT NULL,
  part INTEGER NOT NULL,
  word_count INTEGER NOT NULL,
  bytes INTEGER NOT NULL,
  sha256 TEXT NOT NULL,
  r2_key TEXT NOT NULL,
  excluded TEXT NOT NULL,
  PRIMARY KEY (tag_id, version, license_group, format, part)
);

CREATE TABLE reports (
  id INTEGER PRIMARY KEY,
  word_id INTEGER NOT NULL REFERENCES words(id),
  reason TEXT NOT NULL,
  source_hash TEXT,
  status TEXT NOT NULL DEFAULT 'open',
  created_at TEXT NOT NULL
);

-- 取込バッチの作業用
CREATE TABLE import_staging (
  reading TEXT NOT NULL,
  surface TEXT NOT NULL,
  pos TEXT NOT NULL,
  tag TEXT NOT NULL,
  tag_name TEXT NOT NULL,
  word_id INTEGER,
  tag_id INTEGER
);
CREATE INDEX import_staging_ids ON import_staging (word_id, tag_id);
CREATE TABLE import_guard (ok INTEGER NOT NULL);
