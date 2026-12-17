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

`AI_CHECK=accept` では、語はすべて受け入れ、「その他」の希望の名前はそのまま新しいカテゴリになる（作成の上限は本番と同じ）。AI 検査を実際の Nuntius で試すときは、`AI_CHECK=nuntius` と `NUNTIUS_SERVICE_KEY=（鍵）` にする。AI を呼ばない通しの確認は `bun tests/e2e-ai.ts`。

```powershell
bun run dev
```

定期実行は `/cdn-cgi/handler/scheduled?cron=*/5+*+*+*+*`（版の生成）と `?cron=*/15+*+*+*+*`（直近の月曜より前の投稿の検査）、`?cron=0+0+*+*+MON`（週次の掃除）で呼ぶ。

本番の検査を月曜まで待たずに動かすときは `bun --no-env-file scripts/review-now.ts`（`POST /api/site/admin/review`。管理用の鍵は `secrets.json` から読む）。

## 郵便番号の取込

日本郵便の `utf_ken_all.zip` を `data/jp-post/` に展開してから実行する。末尾の数字は都道府県コード（省くと全国）。どれも「地名」カテゴリに入る。全国を取り込んだ後に 1 県だけを流すと、件数が大きく減るので失敗する。

```powershell
cargo run --release -p verbivium-import -- data/jp-post/utf_ken_all.csv data/jp-post/import-13.sql 13
```

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --file data/jp-post/import-13.sql
```

今回の出力にあるカテゴリの件数が 80% 未満に減る場合は、何も反映せず、`NOT NULL constraint failed: import_guard.ok` で失敗する。

## DMiME（医学用語）の取込

[DMiME](https://github.com/c-colloid/DMiME)（GPL-2.0-only）の語は「医学」カテゴリに入る。利用者の投稿（CC0）とは混ぜず、`gpl` のまとまりとして配る。ZIP には GPL-2.0 の全文（`crates/core/licenses/GPL-2.0.txt`）を同梱する。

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

本番には、先に移行（`migrations/0003_dmime.sql`）と配信を済ませる（下の「本番への反映」）。古い Worker は `gpl` の語を版に入れない。取込の前に「医学」カテゴリを確かめる。行が無いか、`status` が `public` で `alias_of` が空ならよい（それ以外は、取り込んでも公開されない）。取込先は最上位のカテゴリに限る（取込は親のカテゴリに語を足さない）。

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

## カテゴリ

一覧は `tags` の表にある（DB と API では tag と呼ぶ）。「その他」の希望の名前は、週 1 回の検査で AI が同じ意味のカテゴリに入れるか、新しく作る（人の承認は無い）。決まっていない名前は `GET /api/site/admin/pending`（管理用の鍵）の `requests` に出る。

手で足すときは次の SQL を流す。本番は `--local` を `--remote` にする。slug は URL と配布ファイルの鍵なので、後で変えない。小文字で、空白を入れない（使える文字は、文字・数字・`-`・`_`・`ー`・`・`、32 文字まで）。

最上位のカテゴリ。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --command "INSERT INTO tags (slug, name, status, created_at, updated_at) VALUES ('料理', '料理', 'public', strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now'))"
```

子のカテゴリ（2 段まで。親は最上位に限る）。子の語は親の辞書にも入る。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --command "INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at) SELECT 'ドラクエ', 'ドラクエ', 'public', id, strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now') FROM tags WHERE slug = 'ゲーム' AND parent_id IS NULL AND alias_of IS NULL AND status = 'public'"
```

別名（同じ意味の呼び方）。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --command "INSERT INTO tags (slug, name, status, alias_of, created_at, updated_at) SELECT 'dq', 'DQ', 'public', id, strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now') FROM tags WHERE slug = 'ドラクエ' AND alias_of IS NULL"
```

AI が 2 回続けて判定できなかった希望の名前の語は保留になる（`requests` の `held`）。カテゴリを指定して検査の待ちに戻す。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --local --command "UPDATE submissions SET status = 'queued', tags = json_array('アニメ'), check_result = NULL, checked_at = NULL WHERE status = 'held' AND tags = '[]' AND category_request = '希望の名前'"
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

カテゴリ方式（`migrations/0004_categories.sql`）を反映するときは、次を守る。

- 移行と配信の間は投稿しない。古い Worker が、自由入力のハッシュタグのまま受け付けてしまう。
- 配信の後に、FF14 の親、カテゴリの一覧、公開していない slug を持つ待ちの語が無いこと（3 つ目は 0 件）を確かめる。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "SELECT t.slug, p.slug AS parent FROM tags t JOIN tags p ON p.id = t.parent_id WHERE t.slug = 'ff14'"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "SELECT slug, name, status, alias_of, parent_id, created_by FROM tags ORDER BY slug"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "SELECT DISTINCT j.value FROM submissions s, json_each(s.tags) j WHERE s.status = 'queued' AND NOT EXISTS (SELECT 1 FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = j.value AND c.status = 'public')"
```

3 つ目が 0 件でないときは、移行と配信の間に、古い Worker が一覧に無いタグで語を受け付けている。そのままでは検査されないので、次の 3 つを順に流す。1 つ目は、公開カテゴリの slug もある語から、それ以外の slug を外す。2 つ目は、希望の名前にできない slug（21 文字以上か予約語）の語を却下する。3 つ目は、残りの最初の slug を希望の名前に移し、「その他」と同じ判定に乗せる。流した後に、上の 3 つ目で 0 件になることを確かめる。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET tags = (SELECT json_group_array(j.value) FROM json_each(submissions.tags) j WHERE EXISTS (SELECT 1 FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = j.value AND c.status = 'public')) WHERE status = 'queued' AND EXISTS (SELECT 1 FROM json_each(submissions.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE c.status = 'public') AND EXISTS (SELECT 1 FROM json_each(submissions.tags) j WHERE NOT EXISTS (SELECT 1 FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = j.value AND c.status = 'public'))"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET status = 'rejected', reject_code = 'invalid_category', checked_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE status = 'queued' AND tags <> '[]' AND NOT EXISTS (SELECT 1 FROM json_each(submissions.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE c.status = 'public') AND (length(json_extract(tags, '$[0]')) > 20 OR json_extract(tags, '$[0]') IN ('その他', 'そのた', 'ソノタ', '未分類', 'なし', 'ナシ', 'other', 'misc', 'none'))"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET category_request = json_extract(tags, '$[0]'), tags = '[]', check_result = NULL WHERE status = 'queued' AND tags <> '[]' AND NOT EXISTS (SELECT 1 FROM json_each(submissions.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE c.status = 'public')"
```

### カテゴリ方式より前の版に配信を戻すとき

投稿を `off` にしても、15 分ごとの検査は動き続ける。古い Worker は、カテゴリの決定待ち（`tags` が `[]`）の語を「カテゴリなし」のまま受け入れ、子の語の取り下げで親の辞書の行を消さない。次の順で戻す。

1. 戻すコミットの `wrangler.toml` で、`SUBMISSIONS` を `off`、`AI_CHECK` を `review` にする（`nuntius` と `accept` 以外の値なら、検査は何もしない）。`wrangler rollback` は、前の版の `AI_CHECK = "nuntius"` ごと戻すので使わない。
2. 配信の前に、決定待ちの語を保留に退避する。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET status = 'held' WHERE status = 'queued' AND tags = '[]'"
```

3. 戻すコミットで `bun run build` と `wrangler deploy` を行う。
4. 子のカテゴリに受け入れた語がある場合は、戻した後の取り下げで親の辞書に行が残る。次を流すと、残った行を消し、取り下げた語の希望の名前も消す。何度流してもよいので、取り下げがあるたびと、新しい版を配信し直した後に流す。

```powershell
$orphaned = "word_tags.source_id = 1 AND word_tags.removed_at IS NULL AND EXISTS (SELECT 1 FROM tags c JOIN word_tags child ON child.tag_id = c.id WHERE c.parent_id = word_tags.tag_id AND child.word_id = word_tags.word_id AND child.source_id = 1 AND child.removed_reason = 'withdrawn') AND NOT EXISTS (SELECT 1 FROM submissions s, json_each(s.tags) j JOIN tags g ON g.slug = j.value WHERE s.word_id = word_tags.word_id AND s.status = 'accepted' AND word_tags.tag_id IN (COALESCE(g.alias_of, g.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(g.alias_of, g.id))))"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE tags SET dirty = dirty + 1, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now') WHERE id IN (SELECT tag_id FROM word_tags WHERE $orphaned)"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE word_tags SET removed_at = strftime('%Y-%m-%dT%H:%M:%SZ','now'), removed_reason = 'withdrawn' WHERE $orphaned"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE word_sources SET removed_at = strftime('%Y-%m-%dT%H:%M:%SZ','now'), removed_reason = 'withdrawn' WHERE source_id = 1 AND removed_at IS NULL AND word_id IN (SELECT word_id FROM word_tags WHERE removed_reason = 'withdrawn') AND NOT EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = word_sources.word_id AND wt.source_id = 1 AND wt.removed_at IS NULL) AND NOT EXISTS (SELECT 1 FROM submissions s WHERE s.word_id = word_sources.word_id AND s.status = 'accepted')"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET category_request = NULL WHERE status = 'withdrawn' AND category_request IS NOT NULL"
```

新しい版を配信し直したら、2 で退避した語を待ちに戻す。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET status = 'queued' WHERE status = 'held' AND tags = '[]' AND category_request IS NOT NULL AND COALESCE(json_extract(check_result, '$.v'), '') <> 'category_failed'"
```

## 資源と運用

資源を作り直すときは、R2 の CORS（どの origin からも GET と HEAD を許す）と、`TURNSTILE_SECRET`・`IP_HASH_KEY`・`ADMIN_TOKEN` の `wrangler secret put` も行う（ドメインをつなぐ前）。

投稿は `SUBMISSIONS=on` で受け付けている。閉じるときは `off` にして配信する。

同じ意味のカテゴリは、管理 API `POST /api/site/admin/tags/{slug}/alias`（本文 `{"to": "<slug>"}`、`Authorization: Bearer <ADMIN_TOKEN>`、`Content-Type: application/json`）で別名にする。元のカテゴリの行は残る。子のあるカテゴリと、親の違うカテゴリどうしは統合できない。条件と戻し方は DESIGN.md 5 章。

- AI チェックは Nuntius で行う（`AI_CHECK=nuntius`）。本番で `accept`（全部受け入れる手元用）にしない。Nuntius 側の登録は `scripts/register-nuntius.sql`、鍵は secret の `NUNTIUS_SERVICE_KEY`（正本は `secrets.json` の `verbivium.nuntius_service_key`）
- 利用規約とプライバシーポリシー（`web/src/legal.ts`）の文面は、法的な確認を受けていない。投稿の条件を変えたら `TERMS_VERSION` も直す
