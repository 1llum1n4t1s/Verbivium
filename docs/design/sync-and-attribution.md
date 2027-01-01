# 差分の同期とライセンスの応答

### 12.7 同期（未実装）

`changes` と `resync_required` はまだ無く、この節は採用する予定の契約です。今の同期は、`GET /tags/{slug}` の `latest_version` を見て版のファイルを取り直します。

```
GET /tags/{slug}/changes?group=open&since=12
```

```json
{"tag": "...", "group": "open", "since": 12, "to": 15, "has_more": false,
 "added":   [{"id": "...", "reading": "...", "surface": "...", "pos": "place"}],
 "removed": [{"id": "...", "reading": "...", "surface": "...", "pos": "place",
              "reason": "source_removed"}],
 "license": {}, "sources": []}
```

- 差分は、`since` の版と `to` の版の語の集合の差です。途中で足されて消えた語は出ません。
- 版を作るとき、前の版との差を R2 に置きます。要求が来たら、それらをつないで返します。
- 1 回の応答は 1 万語までです。超えるときは途中の版で切り、`has_more: true` を返します。続きは `since=to` で読みます。1 つの版の差分は分けません。
- `reason` の値と意味は次のとおりです。表示用で、受け取った側の処理はどれも「消す」です。
  - `source_removed`: 取込元から消えた
  - `withdrawn`: 取り下げ
  - `hidden`: 指摘で非公開
  - `corrected`: 修正
  - `untagged`: タグから外れた（指摘の判定でカテゴリから外したもの `report` を含む）
  - `moved`: まとまりが変わった
- [6 章](distribution.md)の「`open` を優先」により、語が `by-sa` と `open` の間を移ることがあります。複数のまとまりを使う側は、まとまりごとに語の集合を持ちます。
- 次の場合は 410 `resync_required` を返し、`latest` の版を取り直してもらいます。
  - `since` が保持期間（1 年）より古い。
  - タグが統合された。
  - `since` が最新の版より新しい。
- 置き換えられた版のファイルも 90 日以上残します。
- 更新の確認は 1 時間に 1 回までとし、`GET /tags/{slug}` に `If-None-Match` を付けて呼んでもらいます。

### 12.8 ライセンスと出典

語を返す応答と版の応答には、必ず次を付けます。

```json
"license": {"group": "by-sa", "license_ids": ["CC-BY-SA-4.0"],
            "license_urls": ["https://creativecommons.org/licenses/by-sa/4.0/"], "share_alike": true},
"sources": [{"id": "...", "name": "JMdict", "url": "...", "license_id": "CC-BY-SA-4.0",
             "attribution": "...", "notice": "...", "terms_url": "..."}]
```

- `sources` には、その辞書の出典だけを並べます。語の一覧（`/words`）は今そのカテゴリに生きた語の行がある出典、版の応答は消えた行も含めてそのカテゴリに行がある出典です（後で語が消えても、古い版の出典が落ちないようにするため）。当てはまる出典が無ければ、`sources` と `license_ids` は空です。
- `open` は `["CC0-1.0", "JP-POST"]` のように、含まれる種類をすべて並べます。郵便番号は CC0 ではないので、`open` を「CC0」とだけ書きません。
- 未実装: ヘッダーにも `Link: <ライセンスの URL>; rel="license"` を付けます。
- JMdict を取り込むときは（未着手）、`by-sa` の`notice` に次の 3 つを入れます。EDRDG がこれを求めており（[licence](https://www.edrdg.org/edrdg/licence.html)）、データを受け取った側にも同じ条件がかかるためです。Verbivium 自身も月 1 回以上取り込みます。
  - 出典の表示
  - 「Web で辞書の機能を出すなら画面ごとに表示し、月 1 回以上更新する」こと
  - ライセンス文書へのリンク
- 語ごとの出典は `GET /words/{id}` で返します。一覧と差分では語ごとには出さず、応答全体の `sources` で示します。
