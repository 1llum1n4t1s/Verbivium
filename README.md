# Verbivium

IME のユーザー辞書を共有するサービス。設計は [DESIGN.md](DESIGN.md)。

## 構成

| 場所 | 言語 | 役割 |
|---|---|---|
| `crates/core` | Rust | 語の正規化、IME 形式の読み書き、版の ZIP の生成 |
| `crates/worker` | Rust（workers-rs） | API、週次の検査、版の生成（Cloudflare Workers + D1 + R2） |
| `crates/web` | Rust → WebAssembly | 辞書ファイルをブラウザー内で解析する |
| `crates/import` | Rust | 郵便番号データから取込用の SQL を作る |
| `web` | TypeScript（Bun） | 画面 |

## 手元で動かす

必要なもの: Rust（`wasm32-unknown-unknown`）、`worker-build`、Bun。

```powershell
bun install
```

```powershell
bun run build
```

```powershell
bun run db:local
```

`.dev.vars` を作る（Git には入れない）。Turnstile の値は Cloudflare が公開しているテスト用の鍵。

```
TURNSTILE_SITE_KEY=1x00000000000000000000AA
TURNSTILE_SECRET=1x0000000000000000000000000000000AA
IP_HASH_KEY=（手元だけの 32 文字以上の文字列）
ADMIN_TOKEN=（手元だけの 32 文字以上の文字列）
FILES_BASE_URL=/files
AI_CHECK=accept
```

```powershell
bun run dev
```

定期実行は `/cdn-cgi/handler/scheduled?cron=*/5+*+*+*+*`（版の生成）と `?cron=0+0+*+*+MON`（週次の検査）で呼ぶ。

## 郵便番号の取込

日本郵便の `utf_ken_all.zip` を `data/jp-post/` に展開してから実行する。末尾の数字は都道府県コード（省くと全国）。

```powershell
cargo run --release -p verbivium-import -- data/jp-post/utf_ken_all.csv data/jp-post/import-13.sql 13
```

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --file data/jp-post/import-13.sql
```

今回の出力にあるタグの件数が 80% 未満に減る場合は、何も反映せず、`NOT NULL constraint failed: import_guard.ok` で失敗する。

## 確認

```powershell
cargo test -p verbivium-core -p verbivium-import
```

```powershell
cargo build -p verbivium-import --release; bun test
```

```powershell
bun run check
```

通しの確認 `tests/e2e.ts` は、手順をファイル先頭に書いてある。

## 本番の前に要ること

- D1・R2・Turnstile・DNS（`files.verbivium.com`）を作り、`wrangler.toml` の `database_id` と `TURNSTILE_SITE_KEY` を入れる
- `TURNSTILE_SECRET`・`IP_HASH_KEY`・`ADMIN_TOKEN` を `wrangler secret put` で設定する
- AI チェックを実装する。今は `AI_CHECK` が `accept`（手元用、全部受け入れる）でない限り、投稿は公開せず待たせる。本番で `accept` にしない
- 利用規約とプライバシーの文面（`TERMS_VERSION` は下書き）
