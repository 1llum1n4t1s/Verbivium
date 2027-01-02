# 公開 API の契約

## 12. 外部公開 API

第三者のアプリ・IME・ツールが使う API の契約です。Cloudflare の資料は 2026-12-17 に確認しました。

### 12.1 範囲と自サイトとの関係

- 公開するのは読み取り（タグ、版、配布ファイル、語、出典。差分は未実装）と、投稿の状態確認・取り下げです。
- ［決定］投稿の送信は、v1 の API では公開しません。指摘も同じ扱いです（提案）。第三者は投稿用 URL（12.3）で Verbivium の画面を開き、利用者が内容を確かめて送ります。理由は次の 4 つです。
  - Turnstile は自サイトの画面でしか使えない。
  - CC0 の同意は利用者本人から取る。
  - IME の入力を自動で集めない（[5 章](submission-review.md)）。
  - 投稿は AI がまとめて検査するため、件数がそのまま費用になる。
- 自サイトの画面も `/api/v1/` を使います。自サイト専用のもの（Turnstile 付きの投稿・指摘、ログイン、管理、辞書の最初の一覧）は `/api/site/` に分け、互換は約束しません。
- 配布ファイルは R2 のカスタムドメイン（`https://files.verbivium.com/`）から直接配り、Worker を通しません。カスタムドメインなら Cloudflare のキャッシュと WAF が使えます。`r2.dev` は流量に制限があり、開発用です（[Public buckets](https://developers.cloudflare.com/r2/buckets/public-buckets/)）。

### 12.2 認証

- 読み取りは認証なしで、API キーも要りません。データは公開ライセンスだからです。
- 呼び出す側には、`User-Agent` にアプリ名・版・連絡先 URL を入れるよう求めます（必須にはしない）。
- v1 の取り下げは、ログインを必須にする前の匿名の登録だけが対象で、登録時に一度だけ返した取り下げ用の鍵で本人を確かめます（`Authorization: Bearer <withdraw_token>`）。鍵は 256 ビットの乱数で、サービスにはハッシュだけを残しています。ログインして登録した投稿には鍵を発行せず、v1 では `invalid_token` になります（取り下げは自サイトの画面から）。
- 使い方は、自サイトの `/developers` に書きます（キーが要らないこと、環境ごとの呼び方、MCP からの使い方）。
- API キーは v1 に入れません。第三者からの直接投稿が要るようになったら、利用者のアカウントに結び付けた、キー付きの `POST /api/v1/submissions` を追加します。追加なので、既存の契約は変わりません。

### 12.3 投稿用 URL

```
https://verbivium.com/submit#v=1&data=<base64url(JSON)>&via=<アプリ名>
https://verbivium.com/report?word=<word_id>&tag=<slug>
```

- `data` は `{"words":[{"reading","surface","pos","category":slug}]}` で、1 回 100 語までです。`category` は省略できます。
- 旧形式の `tags: [slug, ...]` は、`category` が一覧に無いときの手掛かりにだけ使います。一覧にあるカテゴリ（別名を含む）の中で、子があれば子を、無ければ最初のものを選びます。どれにも当たらなければ未選択のまま、利用者に選んでもらいます（エラーにはしません）。
- `#` より後ろはサーバーに送られません。そのため送信前の語がログに残らず、URL の長さの上限（Workers は 16 KB。[Limits](https://developers.cloudflare.com/workers/platform/limits/)）にもかかりません。
- 画面には内容・同意事項・Turnstile を出し、利用者がボタンを押したときだけ送ります。`via` は統計用で、検証はしません。
- 指摘の URL（`/report`）は、`word` に語の id を指定する。`tag`（カテゴリの slug か別名。省略できる）は、「カテゴリが違う」を選んだときに最初から選んでおくカテゴリで、その語が入っていなければ無視する。指摘は AI が判定して処理する（[5 章](report-handling.md)）。
- 語が多いときは、IME から書き出したファイル（[7 章](distribution.md)の 3 形式）を投稿画面で読み込んでもらいます。

### 12.4 版と非推奨化

- パスに大きい版の番号を入れます（`/api/v1/`）。v1 の中で行う変更は追加だけです。項目・エンドポイント・`format` や `reason` などの列挙値を足すことができます。
- 呼び出す側は、知らない項目を無視し、知らない列挙値の語やファイルを読み飛ばすように作ります。この約束は文書に書きます。`pos` を [4 章](data-model.md)の 8 種から増やすときも同じです。
- 互換を壊す変更（項目の削除・改名、型や意味の変更、検査を厳しくする変更）は v2 で行います。
  - v2 の公開後も v1 を 12 か月以上動かします。
  - その間の v1 の応答には（v2 を出すまでは付けない） `Deprecation`（[RFC 9745](https://www.rfc-editor.org/rfc/rfc9745)）、`Sunset`（[RFC 8594](https://www.rfc-editor.org/rfc/rfc8594)）、`Link: <...>; rel="deprecation"` を付けます。
- 変更履歴は文書サイトの 1 ページにまとめます（文書サイトと、エラーの `type` が指すページは未作成）。配布ファイルの `json` 形式は、ファイル内の `format_version` で別に版を持ちます。

### 12.5 共通の約束

- 基点は `https://verbivium.com/api/v1` です。応答は UTF-8 の JSON で、項目名は snake_case、日時は RFC 3339（UTC）です。
- 送る本文は `Content-Type: application/json` だけを受け付けます（違えば 415）。文字列は NFC にそろえます。
- 一覧は `{"items": [...], "next_cursor": "..." | null}` の形にします。
  - `limit` は 1〜200（既定は 50）です。
  - `cursor` は中身を見せない文字列で、並び順の鍵から続きを読みます。
  - 続きは OFFSET ではなく `cursor` で読みます。D1 は読んだ行数で課金されるためです（[D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)）。
  - 例外は、語の一覧で番号へ飛ぶ `offset` です。前にある語を数えるので、読む行数は番号に比例します（1 語につき約 4 行。86,351 語のタグの末尾で約 35 万行）。飛んだ後の続きは `next_cursor` で読みます。
- `id` は中身を見せない文字列で、再利用しません。タグの `slug` は URL エンコードして使います。`batch_id` は 128 ビット以上の乱数です。
- エラーは [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) の `application/problem+json` に、機械が読むための `code` を足した形です。

```json
{"type": "https://verbivium.com/docs/api/errors#rate_limited", "title": "rate_limited",
 "status": 429, "code": "rate_limited", "detail": "..."}
```

| code | status | 意味 |
|---|---|---|
| `invalid_request` | 400/405/413/422 | 引数・本文の誤り、使えないメソッド、大きすぎる本文。項目ごとの `errors: [{"field", "code"}]` は未実装 |
| `unsupported_media_type` | 415 | JSON 以外の本文 |
| `invalid_token` | 401 | 取り下げ用の鍵が違う |
| `not_found` | 404 | 存在しない |
| `gone` | 410 | 削除されたタグ（未実装） |
| `resync_required` | 410 | 差分を出せないので、最新の版を全部取り直す（未実装） |
| `rate_limited` | 429 | `Retry-After` を付ける |
| `internal`・`unavailable` | 500/503 | サーバー側の障害 |
