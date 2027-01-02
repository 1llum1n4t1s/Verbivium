# 公開 API のエンドポイント

### 12.6 エンドポイント

API の `tags`（tag）は、画面の「カテゴリ」です。

| メソッドとパス | 内容 |
|---|---|
| `GET /meta` | 形式、まとまり、品詞、規約の版と URL、1 回に投稿できる語数 |
| `GET /tags?q=&parent=&sort=&cursor=&limit=` | タグの検索と一覧（公開中のものだけ） |
| `GET /tags/{slug}` | タグの情報と最新の版。統合済みの別名は、`/tags/{slug}` 以下を 308 で正規の slug へ（版の番号を指定した `/releases/{number}` だけは、元の slug の版をそのまま返す） |
| `GET /tags/{slug}/releases?cursor=` | 版の一覧 |
| `GET /tags/{slug}/releases/{version\|latest}?group=` | 1 つの版の、1 つのまとまりのファイルと出典 |
| `GET /tags/{slug}/changes?group=&since=` | 版の間の差分（[12.7](sync-and-attribution.md)。未実装） |
| `GET /tags/{slug}/words?group=&q=&offset=&cursor=&limit=` | 現在の語。閲覧用で、版より新しいことがあるので同期には使わない |
| `GET /words/{id}` | 語の詳細、属するタグ、出典。非公開なら `removed: "hidden"`、出典が無くなった語は `removed: "removed"` だけを返す。どちらでもなく、公開中のカテゴリ（別名を除く）に生きた行が無い語は 404 |
| `GET /sources`、`GET /sources/{id}` | 出典とライセンス |
| `GET /submissions/{batch_id}` | 投稿の状態（12.10） |
| `POST /submissions/{batch_id}/withdraw` | 取り下げ。本文は `{"items": [0, 2]}`、省略すると全部 |

`group` は `open`・`by-sa`・`odbl`・`gpl` のどれかで、省略すると `open` です。語を返す応答には、1 つのまとまりの語だけを入れます。

タグの一覧の引数:

- `q`（50 文字まで）は、名前か slug の部分一致です。全角半角と大文字小文字を区別せず、ひらがなとカタカナのどちらでも当たります（1 つの語の中で両方が混ざる名前は、混ざったままの入力だけが当たります）。先頭の `#`・`＃` は無視します。統合した別名で当たると、統合先を返します。
- `parent` に親の slug（別名も可）を渡すと、その子だけを返します。無い slug では空です。
- `sort` を省くと slug の順です。`sort=words` は語数の多い順（同数は slug の順）で、`cursor` は並び順ごとに別です。

語の一覧の引数:

- `q`（50 文字まで）は、読みか表記の部分一致です。読みは半角カナとカタカナをひらがなにそろえて比べ、表記は入力のままと NFKC にそろえた形の両方で比べます。
- `offset`（0 以上）は、その条件の中の先頭から `offset` 語を飛ばします（N 語目は `offset=N-1`）。`cursor` と同時には指定できません。末尾より先は空の `items` です。

タグの応答:

```json
{"slug": "...", "name": "...", "description": "...", "status": "public",
 "latest_version": 15, "updated_at": "2027-02-01T03:00:00Z",
 "groups": {"open": {"word_count": 1234}, "by-sa": {"word_count": 56}},
 "parent": null, "children": [{"slug": "...", "name": "..."}]}
```

- `GET` の代わりに `HEAD` も使えます（応答のヘッダーだけを返し、回数は `GET` と同じに数えます）。使えないメソッドには 405 と `Allow` を返します。
- `parent` は、語が一緒に入る上のカテゴリ（`{"slug", "name"}` か null）で、一覧（`GET /tags`）の各項目にも付きます。`children` は 1 件の取得にだけ付きます。

版の応答（`/releases/15?group=open`）:

```json
{"tag": "...", "version": 15, "previous_version": 14, "created_at": "...", "group": "open",
 "word_count": 1234, "license": {}, "sources": [],
 "files": [{"format": "atok", "part": 1, "url": "https://files.verbivium.com/....zip",
            "bytes": 52311, "sha256": "...", "word_count": 1200,
            "excluded": [{"reason": "reading_too_long", "count": 34}]}]}
```

- 版の番号はタグごとの整数で、まとまりの間で共通です。番号は戻しません。巻き戻すときは、前の内容で新しい版を作ります。
- `format` は、最初は `json`・`microsoft-ime`・`google`・`atok` の 4 つです。名前は KuzuKey の `Format`（kebab-case）に合わせます。Mac 用と Gboard 用は、0 段階の実機確認の後に足します。
- ファイルはすべて ZIP にし、`LICENSE.txt` と `SOURCES.txt` を入れます（`gpl` は `GPL-2.0.txt` も。[6 章](distribution.md)）。ZIP は Cloudflare が既定でキャッシュする拡張子です。JSON と txt は既定ではキャッシュされません（[Default cache behavior](https://developers.cloudflare.com/cache/concepts/default-cache-behavior/)）。
- 10 万語を超えるときは `part` を分けます。`excluded` は [7 章](distribution.md)の「書き出せない語」の件数と理由です。すべての語を書き出せない形式は、`word_count` が 0 のファイルを 1 つ返し、`excluded` に理由を入れます（この対応より前に作った版では、その形式のファイルがありません）。

### 12.10 投稿の状態

```json
{"batch_id": "...", "created_at": "...", "next_check_at": "2027-02-08T00:00:00Z",
 "items": [{"index": 0, "status": "accepted", "word_id": "...", "published": {"tag": "...", "version": 16}},
           {"index": 1, "status": "rejected", "code": "personal_info"},
           {"index": 2, "status": "queued"}]}
```

- AI の検査で、投稿したカテゴリと違うカテゴリに入れて公開することがあります。
- 投稿は、AI が週 1 回まとめて検査して取り込みます。`next_check_at` は次の検査の予定です。語が公開されるのはその後の版の生成時で、最長で約 1 週間と版の生成時間がかかります。
- `status` は `queued`・`accepted`・`rejected`・`withdrawn` のどれかです。保留の投稿は `queued` と返します。`rejected` の `code` には、機械検査と AI 検査の理由（`invalid_word`、`invalid_category`、`invalid_reading`、`invalid_pos`、`personal_info`、`inappropriate`、`hidden`。以前の形式で登録した語には `invalid_tags`）が入ります。「その他」でカテゴリが決まるまでの語も `queued` です。すでに同じカテゴリに入っている語は、`accepted` に `code: duplicate` を付けます。先の投稿が取り下げられても、後の投稿者の分は残ります。取り下げた投稿の内容はすぐに消し、却下した内容は 90 日で消します。AI 検査で語がどのカテゴリにも合わないと判定した投稿は、`rejected` の `code: invalid_category` になります。指摘の判定でカテゴリから外した語を、同じカテゴリへ再投稿したときも同じです。
- 1 回の検査で扱う件数には上限を設けます。超えた分は `queued` のまま、次の回に回します。
