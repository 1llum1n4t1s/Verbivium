# API のキャッシュ・制限・規約

### 12.9 キャッシュ・レート制限・CORS

| 対象 | Cache-Control | 検証 |
|---|---|---|
| 版のファイル（URL に版の番号を含む） | `public, max-age=31536000, immutable` | R2 の `httpEtag` |
| `releases/latest` | 302 で版の URL へ。`max-age=300` | — |
| タグ・版・差分・出典・`meta` | `public, max-age=300` | `ETag` と `If-None-Match` で 304 |
| `words` | `public, max-age=60` | `ETag` |
| 投稿の状態・取り下げ | `no-store` | — |

- 未実装: Worker の Cache API はカスタムドメインで使えます。今は応答の `ETag` を Worker が計算し、`If-None-Match` が一致すれば 304 を返します。キャッシュの中身はデータセンターの間で複製されません。応答に `ETag` があれば、`cache.match` が `If-None-Match` に 304 を返します（[Cache API](https://developers.cloudflare.com/workers/runtime-apis/cache/)、[R2 と Cache API](https://developers.cloudflare.com/r2/examples/cache-api/)）。
- 版のファイルは作り直しません（[4 章](data-model.md)）。中身を直すときは次の版を作ります。
- レート制限は Workers の Rate Limiting で行います。
  - 期間は 10 秒か 60 秒だけで、場所ごとの概算です（[Rate Limiting](https://developers.cloudflare.com/workers/runtime-apis/bindings/rate-limit/)）。1 時間や 1 日の上限は D1 の件数で数えます。
  - 契約として約束するのは 429 と `Retry-After` だけで、数値は約束しません。
  - 初期値は、読み取りが 1 IP あたり 60 秒に 300 回、取り下げが 60 秒に 10 回です。
  - 資料は IP を鍵にすることを勧めていません。ただ認証のない API なので、鍵付きハッシュにした IP を鍵にし、値はゆるめにします。
- CORS は次のとおりです。
  - `/api/v1/` の GET と取り下げは `Access-Control-Allow-Origin: *` にし、Cookie は使いません。
  - `Allow-Headers` に `Authorization, Content-Type, If-None-Match, User-Agent` を入れます。`User-Agent` は、Firefox などページから変えられるブラウザーで「API の使い方」の見本を動かすためです。
  - `Expose-Headers` に `ETag, Link, Retry-After, Deprecation, Sunset` を入れます。
  - `/api/site/` は自サイトの Origin だけを許します。
  - 配布ファイルは、R2 の CORS 設定で任意の Origin からの GET を許します。

### 12.11 悪用対策

- 投稿と指摘には、自サイトの画面で Turnstile を使います。
  - トークンは 300 秒で切れ、1 回しか検証できません（[Turnstile](https://developers.cloudflare.com/turnstile/get-started/client-side-rendering/)）。
  - ウィジェットは、登録したホスト名でしか使えません（[Hostname management](https://developers.cloudflare.com/turnstile/additional-configuration/hostname-management/)）。
  - さらに、投稿元のハッシュごとの件数上限（[5 章](submission-review.md)）を設けます。
  - 指摘は、投稿元のハッシュごとに 24 時間で 20 件までです（超えたら 429）。同じ（語、投稿元、理由、カテゴリ）の指摘は、受付中か保留のあいだと 30 日以内は受け付けません（成功として返します）。AI が判定する語の数にも上限があります（[5 章](report-handling.md)）。
- 読み取りは、大量に取得してもかまいません（CC0 のため）。負荷はキャッシュと R2 からの直接配信で受けます。その外側に WAF のレート制限ルールを 1 本置く方針です（リポジトリに設定は無い。Free プランは 1 本まで。[Rate limiting rules](https://developers.cloudflare.com/waf/rate-limiting-rules/)）。
- 取り下げ用の鍵は総当たりできない長さにし、取り下げの呼び出し回数も制限します。

### 12.12 利用規約で決められること

CC0 は著作権と関連する権利を放棄します。そのため、規約でデータそのものの利用は縛れません。

| 縛れること（API とサイトの使い方） | 縛れないこと（データの利用） |
|---|---|
| レート制限を守る、制限を回避しない、過大な負荷をかけない | CC0 の語の複製・改変・商用利用・再配布の禁止 |
| 規約に違反した人のアクセスを止める | 出典表示の義務（お願いにとどめる） |
| 無保証、語の実在や正確さを保証しない（CC0 にも無保証の条項がある） | 配布済みの語の回収 |
| Verbivium の名前やロゴで推奨・提携を装うことの禁止（CC0 は商標を許諾しない） | `by-sa`・`gpl` の語への制限の追加（CC BY-SA 4.0 と GPL-2.0 は下流への制限の追加を禁じている） |
| 投稿者による保証（CC0 で出す、丸写ししない、私人の個人情報を含めない） | 規約に同意していない再配布先への義務 |

- 郵便番号は CC0 ではなく、日本郵便の条件に従います。`odbl` の語には ODbL の条件が、`gpl` の語には GPL-2.0 の条件がそのままかかります。
- 画面の文章、ロゴ、プログラムは CC0 にしません。「その他」の希望の名前は利用者が書くものなので、投稿と同じく CC0 で受け付けます。
