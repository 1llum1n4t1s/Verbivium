-- Google ログイン。保存するのは Google の利用者 ID だけ。
CREATE TABLE users (
  id TEXT PRIMARY KEY, -- 128 bit の乱数の hex
  google_sub TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL
);

CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id),
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL
);
CREATE INDEX sessions_user ON sessions (user_id);
CREATE INDEX submissions_user ON submissions (user_id, created_at);
