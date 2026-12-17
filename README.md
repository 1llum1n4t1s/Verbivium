# Verbivium

IME のユーザー辞書を共有するサービス。設計は [DESIGN.md](DESIGN.md)。

## 構成

| 場所 | 言語 | 役割 |
|---|---|---|
| `crates/core` | Rust | 語の正規化、IME 形式の読み書き、版の ZIP の生成 |
| `crates/worker` | Rust（workers-rs） | API、投稿の検査、版の生成（Cloudflare Workers + D1 + R2） |
| `crates/web` | Rust → WebAssembly | 辞書ファイルをブラウザー内で解析する |
| `crates/import` | Rust | 郵便番号データと DMiME（医学用語）から取込用の SQL を作る |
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
SUBMISSIONS=on
```

単語の登録には Google のログインが要る。手元で本物の Google を使うときは `.dev.vars` に `GOOGLE_CLIENT_ID` と `GOOGLE_CLIENT_SECRET` を足し、Google 側の転送先に `http://127.0.0.1:8787/api/site/auth/google/callback` を足す。無ければ、ログインのボタンは「まだ使えません」と出る。

偽の Google（`tests/fake-google.ts`）で画面を確かめるときは、別の端末で `bun tests/fake-google.ts` を流し、`wrangler dev` に次を足す。

```powershell
bun run build; node_modules/.bin/wrangler.exe dev --local-upstream 127.0.0.1:8787 --var GOOGLE_CLIENT_ID:test-client --var GOOGLE_CLIENT_SECRET:test-secret --var AUTH_TEST_BASE:http://127.0.0.1:8796
```

`AUTH_TEST_BASE` は手元の確認だけに使う。**`wrangler.toml` と secret には入れない。** 要求が http の 127.0.0.1・localhost で、値が `http://127.0.0.1:` のときだけ効く。

AI 検査を実際の Nuntius で試すときは、`AI_CHECK=nuntius` と `NUNTIUS_SERVICE_KEY=（鍵）` にする。AI を呼ばない通しの確認は `bun tests/e2e-ai.ts`。

```powershell
bun run dev
```

定期実行は `/cdn-cgi/handler/scheduled?cron=*/5+*+*+*+*`（版の生成）と `?cron=*/15+*+*+*+*`（直近の月曜より前の投稿の検査）、`?cron=0+0+*+*+MON`（週次の掃除）で呼ぶ。

本番の検査を月曜まで待たずに動かすときは `bun --no-env-file scripts/review-now.ts`（`POST /api/site/admin/review`。管理用の鍵は `secrets.json` から読む）。

## 郵便番号の取込

日本郵便の `utf_ken_all.zip` を `data/jp-post/` に展開してから実行する。末尾の数字は都道府県コード（省くと全国）。どれも「地名」タグに入る。全国を取り込んだ後に 1 県だけを流すと、件数が大きく減るので失敗する。

```powershell
cargo run --release -p verbivium-import -- data/jp-post/utf_ken_all.csv data/jp-post/import-13.sql 13
```

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --file data/jp-post/import-13.sql
```

今回の出力にあるタグの件数が 80% 未満に減る場合は、何も反映せず、`NOT NULL constraint failed: import_guard.ok` で失敗する。

## DMiME（医学用語）の取込

[DMiME](https://github.com/c-colloid/DMiME)（GPL-2.0-only）の語は「医学」タグに入る。利用者の投稿（CC0）とは混ぜず、`gpl` のまとまりとして配る。ZIP には GPL-2.0 の全文（`crates/core/licenses/GPL-2.0.txt`）を同梱する。

目録と TSV を `data/dmime/` に取得する。

```powershell
New-Item -ItemType Directory -Force data/dmime
```

```powershell
Invoke-WebRequest https://github.com/c-colloid/DMiME/releases/latest/download/dmime-manifest.json -OutFile data/dmime/dmime-manifest.json
Invoke-WebRequest https://github.com/c-colloid/DMiME/releases/latest/download/DMiME.tsv -OutFile data/dmime/DMiME.tsv
```

SQL を作る。目録の `schema_version`・ライセンス・SHA-256 が合わなければ失敗する。「サジェストのみ」と「抑制単語」は取り込まない。読みは英数字と一部の記号を残す。

```powershell
cargo run --release -p verbivium-import -- dmime data/dmime/dmime-manifest.json data/dmime/DMiME.tsv data/dmime/import.sql
```

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --file data/dmime/import.sql
```

本番には、先に移行（`migrations/0003_dmime.sql`）と配信を済ませる（下の「本番への反映」）。古い Worker は `gpl` の語を版に入れない。取込の前に「医学」タグを確かめる。行が無いか、`status` が `public` で `alias_of` が空ならよい（それ以外は、取り込んでも公開されない）。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "SELECT slug, status, alias_of FROM tags WHERE slug = '医学'"
```

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --file data/dmime/import.sql
```

版は定期実行で作られる。上流の版が上がったら、取得から同じ手順を流す。80% 未満に減る場合は、郵便番号と同じく何も反映せず失敗する。

## 確認

```powershell
cargo test
```

```powershell
cargo build -p verbivium-import --release; bun test
```

```powershell
bun run check
```

通しの確認 `tests/e2e.ts` は、空の状態置き場を使う。`data/jp-post/import-13.sql`（下の「郵便番号の取込」）を先に作る。偽の Google はテストの中で立てる。

```powershell
$state = Join-Path $env:TEMP verbivium-e2e-state
node_modules/.bin/wrangler.exe d1 migrations apply verbivium --local --persist-to $state
node_modules/.bin/wrangler.exe d1 execute verbivium --local --persist-to $state --file data/jp-post/import-13.sql
node_modules/.bin/wrangler.exe dev --port 8799 --ip 127.0.0.1 --local-upstream 127.0.0.1:8799 --persist-to $state --var GOOGLE_CLIENT_ID:test-client --var GOOGLE_CLIENT_SECRET:test-secret --var AUTH_TEST_BASE:http://127.0.0.1:8796
```

別の端末で流し、終わったら `wrangler dev` を止めて状態置き場を消す。

```powershell
$env:E2E_STATE = Join-Path $env:TEMP verbivium-e2e-state; bun tests/e2e.ts
```

## 本番への反映

本番の資源（D1 `verbivium`、R2 `verbivium-files` と `files.verbivium.com`、Turnstile）は作成済みで、ID は `wrangler.toml` にある。

Google 側の設定（Google Cloud の「Google Auth Platform」）は次のとおり。

- クライアントの種類は「ウェブ アプリケーション」
- 承認済みのリダイレクト URI は `https://verbivium.com/api/site/auth/google/callback`
- 公開状態は「本番環境」（テストのままだと、登録したテストユーザーしかログインできない）
- 要求するスコープは `openid` だけ
- クライアントは Google Cloud のプロジェクト `verbivium` の `verbivium-web`。値の正本は `secrets.json` の `verbivium.google_client_id` と `verbivium.google_client_secret`

反映は、secret の登録、D1 の移行、配信の順に行う。secret は一度登録すれば、次からは要らない。

```powershell
node_modules/.bin/wrangler.exe secret put GOOGLE_CLIENT_ID
node_modules/.bin/wrangler.exe secret put GOOGLE_CLIENT_SECRET
```

```powershell
bun run build
```

```powershell
node_modules/.bin/wrangler.exe d1 migrations apply verbivium --remote
```

```powershell
node_modules/.bin/wrangler.exe deploy
```

郵便番号の取込は、上の手順の `--local` を `--remote` にする。

資源を作り直すときは、R2 の CORS（どの origin からも GET と HEAD を許す）と、`TURNSTILE_SECRET`・`IP_HASH_KEY`・`ADMIN_TOKEN` の `wrangler secret put` も行う（ドメインをつなぐ前）。

投稿は `SUBMISSIONS=on` で受け付けている。閉じるときは `off` にして配信する。新しいタグは管理 API で承認するまで公開しない。

同じ意味のタグは、管理 API `POST /api/site/admin/tags/{slug}/alias`（本文 `{"to": "<slug>"}`、`Authorization: Bearer <ADMIN_TOKEN>`、`Content-Type: application/json`）で別名にする。元タグの行は残る。条件と戻し方は DESIGN.md 5 章。

- AI チェックは Nuntius で行う（`AI_CHECK=nuntius`）。本番で `accept`（全部受け入れる手元用）にしない。Nuntius 側の登録は `scripts/register-nuntius.sql`、鍵は secret の `NUNTIUS_SERVICE_KEY`（正本は `secrets.json` の `verbivium.nuntius_service_key`）
- 利用規約とプライバシーポリシー（`web/src/legal.ts`）の文面は、法的な確認を受けていない。投稿の条件を変えたら `TERMS_VERSION` も直す
