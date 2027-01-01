# Verbivium

IME の辞書を共有する Web サービス。Cloudflare Workers（Rust）+ D1 + R2 と、TypeScript の画面で動く。設計と理由は [DESIGN.md](DESIGN.md)、環境の用意・取込・配信の手順は [README.md](README.md)。

## 確認

変更した範囲に合わせて選ぶ。

| 対象 | コマンド | 前提 |
|---|---|---|
| Rust | `cargo test` | なし。`crates/worker` の挙動は通しの確認で見る |
| 画面の型 | `bun run check` | 対象は `web/src` だけ。`tests` と `scripts` の型は見ない |
| 取込の SQL、画面の小さな関数 | `bun test` | 先に `cargo build -p verbivium-import --release`（古い実行ファイルのままでも通ってしまう） |
| AI 検査、カテゴリの決定、指摘の判定 | `bun tests/e2e-ai.ts` | `.dev.vars` と `bun run build`。偽の AI と `wrangler dev` は自分で立てる |
| API、投稿、版の生成 | `bun tests/e2e.ts` | README の「確認」のとおり、空の状態置き場で `wrangler dev` を動かす |

画面を撮る、または使い捨ての状態で起動して `tests/e2e.ts` を流すときは、[.claude/skills/run-verbivium/SKILL.md](.claude/skills/run-verbivium/SKILL.md) の手順を使う。リポジトリの `.dev.vars` とローカル状態に触れずに済む。

## 本番に触れる操作

- `wrangler.toml` は本番の設定で、`--remote`・`wrangler deploy`・`scripts/review-now.ts` は公開中のサービスに効く。依頼に含まれるときだけ使い、試すときは `--local` か `--persist-to` を使う。
- `AUTH_TEST_BASE` と `AI_CHECK=accept` は手元の確認用で、`wrangler.toml` と secret に入れない。後者は投稿を検査せずに公開する。
- 配信は D1 の移行、`wrangler deploy` の順にする。新しい Worker は新しい列を前提にする。
- 適用済みの移行は書き換えず、`migrations/` に次の番号を足す。D1 は適用済みのファイルを流し直さない。
- `0004_categories.sql` を本番へ反映するときは、先に [docs/agents/category-migration.md](docs/agents/category-migration.md) を読む。
- 配信をカテゴリ方式（`0004`）か指摘の AI 判定（`0006`）より前に戻すときは、先に [docs/agents/category-rollback.md](docs/agents/category-rollback.md) を読む。そのまま戻すと、語の状態が壊れたり、指摘で外した語が戻ったりする。前者では `wrangler rollback` を使わない。

## 別の場所とそろえるもの

コンパイラーが食い違いを見つけないので、片方を変えたらもう片方も直す。

- `core/src/release.rs` の `Group` の順とライセンス ID は、`worker/src/read.rs` の `GROUP_RANK` と `worker/src/jobs.rs` の `RANK`（SQL の `CASE`）と同じにする。ずれると、別のライセンスのまとまりで語を配る。
- 投稿の条件を変えたら、`web/src/legal.ts` の本文と改定日、`worker/src/write.rs` の `TERMS_VERSION` を一緒に変える。版が違う画面からの送信は断られ、新しい条件に同意してもらえる。
- 定期実行の cron は `wrangler.toml` と `jobs.rs` の `WEEKLY`・`REVIEW` で同じ文字列にする。一致しない cron は版の生成として動く。
- 2 列にする幅（60rem）は `web/src/main.ts` と `web/style.css` の両方にある。
- `/api/v1/` のエンドポイント、引数、読み取りの回数制限、キャッシュの時間を変えたら、`web/src/developers.ts`（利用者向けの「API の使い方」）と `docs/design/api-endpoints.md`・`api-operations.md` も直す。
- 指摘の理由（`kind`）は `core/src/report.rs`、`web/src/submit.ts`、`reports.kind` の `CHECK`（移行）で、くわしい内容の上限は前の 2 つで同じにする。ずれると、画面で選べる指摘が受け付けられない。
- README の「カテゴリ」の SQL は `tests/e2e.ts` と `tests/e2e-ai.ts` が同じ文を確かめている。

## データの決まり

- 画面の「カテゴリ」は、DB と API では `tags`。slug は URL と配布ファイルに残るので、作った後は変えない。
- カテゴリは 2 段まで、別名は 1 段まで。DB の制約には無いので、`tags` に書く側が守る。子に入れた語は親の `word_tags` にも書き、取り下げでは両方を見る。
- 語、出典の説明、カテゴリの所属を変える SQL は、対象の `tags.dirty` も増やす。増やさないと新しい版が作られない。
- `word_tags` の行を生き返らせる SQL は、`removed_reason = 'report'` の（語, カテゴリ）を、別名の行も含めて除く。指摘で外した語が、取込・投稿の受け入れ・統合で戻るのを防ぐ。戻すのは管理 API の `decide` だけ。
- 作った版と R2 のファイルは上書きしない。`immutable` で配っているため、直しても届かない。
- `/api/v1/` の変更は追加だけにする。第三者のアプリが使う。互換を約束しない処理は `/api/site/` に置く。
- 投稿と指摘の文字列は、AI に渡すときも指示として扱わず、`core` の `review`・`category`・`report` の形式で渡して解析する。人の確認が無いため。
- IP アドレスは鍵付きハッシュだけを保存し、code・トークン・Cookie の値と AI の失敗応答の本文はログに出さない。プライバシーポリシーの約束に当たる。
- `crates/core/licenses/GPL-2.0.txt` は改行も変えない。GPL の ZIP にそのまま入れる。

## 文書

設計を変えたら、DESIGN.md の要約と `docs/design/` の該当ファイルを直す。章の番号はコードのコメントからも参照しているので変えない。
