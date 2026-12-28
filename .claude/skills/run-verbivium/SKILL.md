---
name: run-verbivium
description: Verbivium（IME 辞書の共有サービス。Rust の Cloudflare Worker + D1 + R2 と TypeScript の画面）の起動・実行・ビルド・テスト・e2e・スクリーンショット・動作確認の手順。ローカルで立ち上げる、画面を撮る、辞書の検索や投稿 API を確かめるときに使う。
---

`.claude/skills/run-verbivium/driver.mjs` で動かす。使い捨てのローカル D1・R2 と架空の秘密値で `wrangler dev`（http://127.0.0.1:8799）を起動し、ヘッドレス Chrome を CDP で操作する。コマンドはリポジトリ直下で実行する。

## 準備

必要なもの: Bun、Node.js、Rust（`wasm32-unknown-unknown`）、Google Chrome。取込データ `data/jp-post/import-13.sql`（git 管理外。無ければ `README.md` の「郵便番号の取込」で作る）。

```powershell
bun install --frozen-lockfile
bun run build
```

## 実行（エージェント向け）

```powershell
node .claude/skills/run-verbivium/driver.mjs smoke --prebuilt
```

移行と東京都の地名を投入して版を作り、トップ → カテゴリ → 「しんじゅく」を検索、まで通す。最後に `OK` が出て、サーバーと Chrome は止まる。`1-home.png`・`2-search.png`・`server.log` は `%TEMP%\verbivium-run\`。画像は開いて確かめる。

```powershell
node .claude/skills/run-verbivium/driver.mjs e2e --prebuilt
```

同じ隔離環境で `tests/e2e.ts`（API・投稿・版の生成。偽の Google は中で立つ）を流す。最後が `failures=0` なら成功。

| 引数 | 内容 |
|---|---|
| なし / `smoke` | 画面の操作 |
| `e2e` | 通しの確認 |
| `serve` | サーバーを起動し続ける |
| `--prebuilt` | `worker-build` を流さず `crates/worker/build` を使う |

## テスト

```powershell
bun test tests/fragment.test.ts
```

Rust や全件は `AGENTS.md` の「確認」。

## 落とし穴

- `--prebuilt` は **`crates/worker` を変えても反映されない**。Worker の変更を確かめるには外してビルドする。
- 2026-12 時点で、外すと `worker-build` 0.10 が `Unsupported version worker@0.9.0` で失敗する（`Cargo.toml` は `worker = "0.9"`）。依存を 0.10 へ上げるか 0.9 系の `worker-build` が要る。
- `e2e` は PowerShell から流す。Git Bash では `tar` が GNU 版になり、ZIP の展開で `This does not look like a tar archive` になる。
- 管理 API の鍵は `tests/e2e.ts` が固定値を期待する。driver の `.dev.vars` の値はそれに合わせてある。
- `tests/e2e-ai.ts` はリポジトリの `.dev.vars` を使うので、この隔離には乗らない。
