# Verbivium 設計書（初版）

作成日: 2026-12-17。実装はまだありません。

記号: **［決定］** は決まったこと、**［提案］** は未承認の案、**［未確認］** は裏付けが取れていないことです。印のない項目は提案です。

## 1. 目的と範囲

IME の辞書を Web で共有し合うサービスです。単語をハッシュタグで管理し、タグ単位でダウンロードします。

- ［決定］特定の IME 専用にしない。
- ［決定］Windows のほか、Mac とスマホにも対応する。
- ［決定］Mac を持たない iPhone の利用者には、当面は 1 語ずつコピーして登録する画面を出す。専用キーボードアプリは後で考える。
- ［決定］利用者の投稿は CC0 1.0 で受け付ける。
- ［決定］ログインなしでも投稿できる。
- ［決定］匿名の投稿は、AI が週 1 回チェックして取り込む。人の確認は必須にしない。
- ［決定］第三者のアプリからの投稿は、当面は投稿用 URL で Verbivium の画面を開いて送る形だけにする（12.3）。
- ［決定］ファイルをアップロードして一括投稿できるようにする（5 章）。
- ［決定］名前は Verbivium（ラテン語由来の造語）。商標は未確認。
- ［決定］ドメインは `verbivium.com`（2026-12-17 に Cloudflare Registrar で取得。有効期限は 2027-12-16 UTC、自動更新あり）。
- 当初の構想: 他の DB と他サービスの API からの定期取込、利用者の投稿、AI によるチェック。

範囲外: 文章の変換エンジン、一般語の辞書の配布（IME にすでに入っている語が多いため）。

## 2. 全体構成

```
取込バッチ（定期実行）──┐
                        ├─> D1（正本） ──> 版の生成 ──> R2（配布ファイル）
利用者の投稿 ─> 審査 ───┘        │                          │
                                 └── Workers（API・Web 画面）┘
```

| 部品 | 役割 |
|---|---|
| Workers | API、Web 画面の配信、投稿の受付 |
| D1 | 単語・タグ・出典・投稿の正本 |
| R2 | タグの版ごとの配布ファイル（作った後は書き換えない）。`files.verbivium.com` から Worker を通さず配る |
| 取込バッチ | 取込元を読んで正規化し、差分を D1 へ書く |

実装言語は Rust（API は workers-rs、バッチは CLI）。画面の側は TypeScript（Bun）。KuzuKey の `frontend/src-tauri/src/dictionary_transfer.rs` にある 3 形式の読み書きを、書き出し部の出発点にします。

### 取込を Worker の外で行う理由

Workers のメモリは 1 回あたり 128 MB、CPU 時間は有料プランで最大 5 分です（[Workers limits](https://developers.cloudflare.com/workers/platform/limits/)、2026-12-17 確認）。全件ダンプの処理には向かないため、取込は外のバッチで行います。実行場所は未決です。

D1 の 1 DB の上限は有料 10 GB・無料 500 MB、1 回の問い合わせ結果は 50 MB までです（[D1 limits](https://developers.cloudflare.com/d1/platform/limits/)、同日確認）。配布ファイルはページ分割して読み出し、生成して R2 に置きます。

## 3. 取込元

［未確認］を除く条件は、2026-12-17 に公式ページの取得結果（抜粋）で確認しました。公開前に原文を読み直します。

### 使う候補

| 取込元 | ライセンス ID | 読み | 段階 |
|---|---|---|---|
| [日本郵便の郵便番号](https://www.post.japanpost.jp/service/search/zipcode/download/readme.html) | `JP-POST`（著作権を主張しない。CC0 とは別） | あり。毎月の差分あり | 最初の版 |
| [Wikidata](https://www.wikidata.org/wiki/Wikidata:Licensing) | `CC0-1.0` | ［未確認］ | 読みの実測後 |
| [MusicBrainz コアデータ](https://musicbrainz.org/doc/About/Data_License) | `CC0-1.0`（コア以外は CC BY-NC-SA なので入れない） | ［未確認］登録がある分だけと推測 | 読みの実測後 |
| [JMdict・JMnedict](https://www.edrdg.org/edrdg/licence.html) | `CC-BY-SA-4.0`。画面への表示と月 1 回以上の更新が必要 | あり（JMnedict 個別の条件は［未確認］） | 後の版 |
| Wikipedia・Wiktionary 日本語版 | `CC-BY-SA-4.0` | 整った読みがない | 後の版 |
| [VNDB](https://vndb.org/d17) | `ODbL-1.0` | ［未確認］ | 後の版 |

**着手前に必要な作業**: Wikidata と MusicBrainz から、日本語の読みが取れる項目の割合を実測します。読みのない語は辞書にできません。

### 使わない

| 取込元 | 理由 |
|---|---|
| [ニコニコ大百科](https://dic.nicovideo.jp/t/html/tos) | データベースとしての利用を禁止 |
| [pixiv百科事典](https://policies.pixiv.net/) | クローラー収集と、指定外の媒体での利用を禁止 |
| [AniList](https://github.com/AniList/docs/blob/master/docs/guide/terms-of-use.md) | 大量収集を禁止 |
| [はてなキーワード](https://policies.hatena.ne.jp/rule) | はてな全体の規約が無断の転用を禁止。キーワード個別の規約は［未確認］ |

保留: SKK 辞書（多くが GPL）、駅データ.jp（独自規約）、Annict・IGDB・法人番号・国立国会図書館の典拠データ（条件か読みが［未確認］）。

## 4. データモデル

単語と出典は分けて持ちます。同じ語が複数の出典から来るためです。

| 表 | 主な列 |
|---|---|
| `words` | id, reading, surface, pos。（reading, surface, pos）で一意 |
| `sources` | id, name, url, license_id, attribution, last_imported_at |
| `word_sources` | word_id, source_id, source_key, added_at, removed_at |
| `tags` | id, slug, name, description, alias_of, release_attempted_at（版の生成を試した時刻） |
| `word_tags` | word_id, tag_id, added_at, removed_at |
| `submissions` | id, user_id（匿名は空）, batch_id, source_hash, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, check_result, created_at |
| `tag_releases` | tag_id, version（まとまりで共通）, previous_version, created_at, snapshot_at（語を読み込んだ時刻） |
| `release_files` | tag_id, version, license_group, format, part, word_count, bytes, sha256, r2_key, excluded |
| `reports` | id, word_id, reason, status, created_at |

公開 API（12 章）のために、次の列も持ちます。

- `word_sources`・`word_tags`: removed_reason（差分の理由）
- `words`: hidden_at, hidden_reason（通報で隠した語が取込で戻らないようにする）
- `tags`: status, created_at, updated_at, merged_at
- `submissions`: checked_at, reject_code, word_id, via。（source_hash, created_at）に索引
- `sources`: slug, notice, terms_url

### 正規化

- 読みはひらがな、長音（ー）、中黒（・）にそろえる。片仮名と半角カナは変換する。
- 同じ語の判定は（読み, 表記, 品詞）。KuzuKey と同じです。
- IME ごとの長さ制限は正本に持ち込まず、書き出し時に検査する。

### 品詞

名詞と固有名詞に限ります。動詞と形容詞は扱いません。

| 正本 | Microsoft IME | Google 日本語入力 | ATOK |
|---|---|---|---|
| noun | 名詞 | 名詞 | 名詞 |
| proper-noun | 固有名詞 | 固有名詞 | 固有一般 |
| person | 人名 | 人名 | 固有人他 |
| surname | 姓 | 姓 | 固有人姓 |
| given-name | 名 | 名 | 固有人名 |
| place | 地名その他 | 地名 | 固有地名 |
| organization | 組織 | 組織 | 固有組織 |
| short-reading | 短縮よみ | 短縮よみ | 短縮読み |

### 削除と版

- 取込元から消えた語と取り下げた語は、行を消さず `removed_at` を入れる。
- タグの版は作った後に書き換えない。差分は版の比較で作る。巻き戻しは前の内容で新しい版を作り、番号は戻さない。
- 取込で件数が大きく減ったときは、何も反映せず取込を失敗で終わらせ、管理者の確認を待つ。取込元の不具合で辞書が空になるのを防ぎます。

## 5. 投稿と審査

### 流れ

```
受付 ─> 機械検査 ─> 待ち ─> 週 1 回の AI チェック ─┬─> 公開
                                                   ├─> 保留（非公開）
                                                   └─> 却下
公開 ─> 通報 ─> 非公開（削除の記録を残す）
```

- 機械検査: 読みの文字種、長さ、重複、禁止語。
- AI チェック: 読みの妥当性、品詞の推定、不適切な内容の疑い。言葉が実在するかの保証はしません。
- 反映は最大で約 1 週間後。投稿画面と API の応答に、次のチェック予定を示す。
- AI が判断できない投稿は保留（非公開）にする。管理者は確認して公開できるが、確認は必須ではない。
- ログインした利用者の投稿も同じ週次の流れにする（提案）。
- 投稿の文字列は AI への指示ではなくデータとして渡し、AI の出力は決まった形式（語ごとの判定）だけを受け付ける。人の確認がないため、投稿文で判定を誘導されないようにする。
- 誤りは通報と版の巻き戻しで直す。
- 1 回の AI チェックで扱う件数に上限を設け、超えた分は次の回に回す。
- 投稿の状態は API で確認できる（12.10）。第三者のアプリからは投稿用 URL を使う（12.3）。
- 件数の上限を、投稿元と時間あたりで設ける。匿名の投稿はログイン時より少なくする。

### ログインなしの投稿

- 機械的な大量投稿は [Turnstile](https://developers.cloudflare.com/turnstile/) で防ぐ。
- 投稿元は IP アドレスを鍵付きハッシュにして記録し、90 日で消す。回数の制限と、荒らしをまとめて取り下げるために使う。
- 投稿の直後に取り下げ用の鍵を表示し、サービスにはハッシュだけを残す。鍵をなくした場合は、通報で対応する。
- ログインは任意。ログインすると、自分の投稿の一覧と取り下げが使える。
- タグの新規作成は投稿と一緒に申請できるが、公開は確認後。タグの統合と名前の変更は管理者だけが行う。
- 管理画面は必ず認証する。

### ファイルでの一括投稿

ログインなしでも使えます。

```
ファイルを選ぶ ─> ブラウザー内で解析 ─> 一覧で確認して選ぶ ─> タグを付ける ─> 同意して送信
```

- 対応形式は Microsoft IME、Google 日本語入力、ATOK のタブ区切りテキスト（UTF-8、BOM 付き UTF-16、Shift_JIS を自動判別）。Mac の plist と Gboard の ZIP は、実機確認の後に足す。
- 解析はブラウザー内で行う（Rust を WebAssembly にする）。ファイルそのものは送らず、利用者が選んだ語だけを送る。
- 解析は KuzuKey の `dictionary_transfer.rs` を出発点にする。KuzuKey 向けの長さ制限は持ち込まない。
- ユーザー辞書には私的な語が混ざるため、次のようにする。
  - 品詞が人名・姓・名の語は、最初は選択を外しておく。品詞では私人と芸能人を区別できないので、これは安全側の初期値です。公表されている芸名・著名人の名前は投稿でき、まとめて選ぶボタンを置く。AI チェックでは公に知られた名前かを判定し、確かめられなければ保留にする（提案。知名度の低い芸人は保留になりうる）。
  - メールアドレス、電話番号、郵便番号らしい文字を含む行は除く。
  - コメント欄は送らない。
- 除いた行は、件数と理由を画面に出す。重複と登録済みの語も分けて示す。
- タグは 1 つ以上必須。まとめて付けて、語ごとに直せる。
- 1 回の送信は、匿名で 1,000 語、ログインで 10,000 語まで（値は提案）。
- 1 回の送信を 1 つのまとまりとして扱い、取り下げ用の鍵でまとめて取り下げられる。
- 件数が多いと AI チェックが次の回に繰り越され、反映に数週間かかることがある。大量の投稿がほかの投稿を待たせないよう、投稿元ごとに順番に検査する。

### 投稿時の同意

- 投稿した語を CC0 1.0 で公開する。
- 再利用できない辞書（ニコニコ大百科など）から丸写ししていない。
- CC0 は撤回できません。サービスからは消せますが、配布済みのファイルは戻りません。
- 私人の氏名、住所、電話番号、メールアドレスは投稿できない。
- 投稿内容は AI チェックのため外部の AI サービスに送る場合がある。

IME の入力内容を自動で集めることはしません。投稿は、利用者が語を選んで送る形だけにします。

## 6. ライセンスと出典表示

ライセンスの違う語を同じファイルに混ぜません。

| まとまり | 含むライセンス |
|---|---|
| `open` | CC0-1.0、JP-POST、利用者の投稿 |
| `by-sa` | CC-BY-SA-4.0 |
| `odbl` | ODbL-1.0 |

- 同じ語が複数のまとまりにあるときは、`open` を優先して 1 回だけ出す。
- `open` 以外は、ダウンロードする画面に出典を出し、ZIP に `LICENSE.txt` を同梱する。`open` も出典の一覧を同梱する。
- ［未確認］CC BY-SA の語を含むファイル全体に継承がどこまで及ぶか。分けて配るのは安全側の扱いです。

## 7. 配布形式

| 対象 | 形式 | 制限と注意 | 根拠 |
|---|---|---|---|
| Microsoft IME | 見出し付きタブ区切り、UTF-16LE（BOM 付き） | — | KuzuKey の実装 |
| Google 日本語入力（Windows・Mac） | タブ区切り、UTF-8（BOM 付き） | Mac 版は［未確認］ | KuzuKey の実装 |
| ATOK | `!!ATOK_TANGO_TEXT_HEADER_1`、UTF-16LE（BOM 付き） | 読みは 32 文字まで（濁点・半濁点の付く字は 2 文字分）、長音で始められない。「ゔ」は「う゛」 | KuzuKey の実装 |
| KuzuKey | 上の 3 形式のどれでも可 | 読み 60 字、語とコメント各 100 字、辞書全体で 100,000 語 | `shared::user_dictionary` |
| Mac のテキスト置換 | plist をドラッグ。iCloud で iPhone・iPad に同期 | 品詞なし。キーの構成は［未確認］なので実機の書き出しで確かめる | [Apple](https://support.apple.com/en-sg/guide/mac-help/mchl2a7bd795/mac) |
| Mac の日本語入力（専門辞書） | `読み,単語,品詞,,注記` のカンマ区切りテキスト | 読みはひらがな 32 文字まで。品詞は所定の一覧。文字コードは記載なし | [Apple](https://support.apple.com/guide/japanese-input-method/create-text-files-import-specialty-jpim10226/6.3/mac/27) |
| Android（Gboard） | `dictionary.txt` を ZIP にする。1 行目は `# Gboard Dictionary version:1` | 同じ辞書を 2 回取り込むと不具合の報告あり。日本語の言語欄の値は［未確認］ | [非公式](https://www.github.com/NatoBoram/PersonalDictionary)。実機確認が必要 |
| iPhone 単体 | Web のコピー登録画面 | 読みと語を別々のボタンでコピー | — |

- 書き出せない語は除き、件数と理由をダウンロード画面に出す。
- 1 回のダウンロードは 100,000 語まで。超えるタグは分割する（地名は都道府県ごと）。
- 2 回目以降は「前回からの追加分」を選べるようにする。削除と修正は他の IME には反映できないため、該当する語の一覧を見せます。

## 8. 画面と API

画面（操作の入口はボタンにする。スマホを基準に作る）:

- タグの一覧と検索
- タグの詳細（端末を選んでダウンロード、含まれる語、出典）
- コピー登録
- 投稿（1 語ずつ、またはファイルで一括）
- 通報
- 管理（保留の審査、タグの統合、取込の状況）

API は 12 章です。自サイト専用の処理（投稿、通報、ログイン、管理）は `/api/site/` に分けます。

## 9. KuzuKey との連携（後の版）

- タグを購読して自動で更新する（`changes` と `If-None-Match` を使う。12.7）。
- 取得は設定アプリが行う。client の DLL は通信しない。
- 受け取ったファイルは `sha256` を照合する。配信元が改ざんされた場合に備える署名は、この段階で決めます。
- 削除まで反映するには、購読分を手動の登録と分けて持つ必要があります（現在の取り込みは追加だけ）。

## 10. 段階

| 段階 | 内容 | 終了の条件 |
|---|---|---|
| 0. 確認 | 読みの実測、Mac と Gboard の実機確認、商標、規約の原文の読み直し | 形式と取込元が確定 |
| 1. 最初の版 | 投稿（ファイル一括を含む）と審査、郵便番号の取込、タグ単位のダウンロード、コピー登録、読み取り API（12 章） | 各形式で実際に取り込める |
| 2. 継続利用 | 差分ダウンロード、Wikidata・MusicBrainz、KuzuKey の購読 | 版の差分と削除の一覧が正しい |
| 3. 拡張 | CC BY-SA と ODbL の取込元 | まとまりごとの表示が条件を満たす |

## 11. 未決事項

- 任意ログインの方式。
- 公開 API の保守期間と、利用規約の文面（12.4、12.12）。
- AI チェックに使うモデルと、費用の上限。1 回の件数の上限もこれで決まる。
- 無料か有料か（有料にすると、取込元の商用条件を見直す）。
- 取込バッチの実行場所。
- タグの管理者の権限。
- 利用規約とプライバシーポリシーの文面。
- 商標の確認。似た名前の [Verbium](https://verbium.jp/)（北海道の技術系の会社）がある。

## 12. 外部公開 API

第三者のアプリ・IME・ツールが使う API の契約です。8 章の API 表はこの章に置き換えます。Cloudflare の資料は 2026-12-17 に確認しました。

### 12.1 範囲と自サイトとの関係

- 公開するのは読み取り（タグ、版、配布ファイル、差分、語、出典）と、投稿の状態確認・取り下げです。
- ［決定］投稿の送信は、v1 の API では公開しません。通報も同じ扱いです（提案）。第三者は投稿用 URL（12.3）で Verbivium の画面を開き、利用者が内容を確かめて送ります。理由は次の 4 つです。
  - Turnstile は自サイトの画面でしか使えない。
  - CC0 の同意は利用者本人から取る。
  - IME の入力を自動で集めない（5 章）。
  - 匿名の投稿は AI がまとめて検査するため、件数がそのまま費用になる。
- 自サイトの画面も `/api/v1/` を使います。自サイト専用のもの（Turnstile 付きの投稿・通報、ログイン、管理）は `/api/site/` に分け、互換は約束しません。
- 配布ファイルは R2 のカスタムドメイン（`https://files.verbivium.com/`）から直接配り、Worker を通しません。カスタムドメインなら Cloudflare のキャッシュと WAF が使えます。`r2.dev` は流量に制限があり、開発用です（[Public buckets](https://developers.cloudflare.com/r2/buckets/public-buckets/)）。

### 12.2 認証

- 読み取りは認証なしで、API キーも要りません。データは公開ライセンスで、キーを発行するには未決のログイン方式が要るためです。
- 呼び出す側には、`User-Agent` にアプリ名・版・連絡先 URL を入れるよう求めます（必須にはしない）。
- 取り下げは、投稿時に一度だけ返す取り下げ用の鍵で本人を確かめます（`Authorization: Bearer <withdraw_token>`）。鍵は 256 ビットの乱数で、サービスにはハッシュだけを残します。
- API キーは v1 に入れません。第三者からの直接投稿が要るようになったら、ログイン方式を決めた後に、キー付きの `POST /api/v1/submissions` を追加します。追加なので、既存の契約は変わりません。

### 12.3 投稿用 URL

```
https://verbivium.com/submit#v=1&data=<base64url(JSON)>&via=<アプリ名>
https://verbivium.com/report?word=<word_id>
```

- `data` は `{"words":[{"reading","surface","pos","tags":[slug, ...]}]}` で、1 回 100 語までです。
- `#` より後ろはサーバーに送られません。そのため送信前の語がログに残らず、URL の長さの上限（Workers は 16 KB。[Limits](https://developers.cloudflare.com/workers/platform/limits/)）にもかかりません。
- 画面には内容・同意事項・Turnstile を出し、利用者がボタンを押したときだけ送ります。`via` は統計用で、検証はしません。
- 語が多いときは、IME から書き出したファイル（7 章の 3 形式）を投稿画面で読み込んでもらいます。

### 12.4 版と非推奨化

- パスに大きい版の番号を入れます（`/api/v1/`）。v1 の中で行う変更は追加だけです。項目・エンドポイント・`format` や `reason` などの列挙値を足すことができます。
- 呼び出す側は、知らない項目を無視し、知らない列挙値の語やファイルを読み飛ばすように作ります。この約束は文書に書きます。`pos` を 4 章の 8 種から増やすときも同じです。
- 互換を壊す変更（項目の削除・改名、型や意味の変更、検査を厳しくする変更）は v2 で行います。
  - v2 の公開後も v1 を 12 か月以上動かします。
  - その間の v1 の応答には `Deprecation`（[RFC 9745](https://www.rfc-editor.org/rfc/rfc9745)）、`Sunset`（[RFC 8594](https://www.rfc-editor.org/rfc/rfc8594)）、`Link: <...>; rel="deprecation"` を付けます。
- 変更履歴は文書サイトの 1 ページにまとめます。配布ファイルの `json` 形式は、ファイル内の `format_version` で別に版を持ちます。

### 12.5 共通の約束

- 基点は `https://verbivium.com/api/v1` です。応答は UTF-8 の JSON で、項目名は snake_case、日時は RFC 3339（UTC）です。
- 送る本文は `Content-Type: application/json` だけを受け付けます（違えば 415）。文字列は NFC にそろえます。
- 一覧は `{"items": [...], "next_cursor": "..." | null}` の形にします。
  - `limit` は 1〜200（既定は 50）です。
  - `cursor` は中身を見せない文字列で、並び順の鍵から続きを読みます。
  - OFFSET は使いません。D1 は読んだ行数で課金されるためです（[D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)）。
- `id` は中身を見せない文字列で、再利用しません。タグの `slug` は URL エンコードして使います。`batch_id` は 128 ビット以上の乱数です。
- エラーは [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) の `application/problem+json` に、機械が読むための `code` を足した形です。

```json
{"type": "https://verbivium.com/docs/api/errors#rate_limited", "title": "Too Many Requests",
 "status": 429, "code": "rate_limited", "detail": "..."}
```

| code | status | 意味 |
|---|---|---|
| `invalid_request` | 400/422 | 引数・本文の誤り。`errors: [{"field", "code"}]` を付ける |
| `unsupported_media_type` | 415 | JSON 以外の本文 |
| `invalid_token` | 401 | 取り下げ用の鍵が違う |
| `not_found` | 404 | 存在しない |
| `gone` | 410 | 削除されたタグ |
| `resync_required` | 410 | 差分を出せないので、最新の版を全部取り直す |
| `rate_limited` | 429 | `Retry-After` を付ける |
| `internal`・`unavailable` | 500/503 | サーバー側の障害 |

### 12.6 エンドポイント

| メソッドとパス | 内容 |
|---|---|
| `GET /meta` | 形式、まとまり、品詞（各 IME での名前）、規約と文書の URL、制限値 |
| `GET /tags?q=&cursor=&limit=` | タグの検索と一覧（公開中のものだけ） |
| `GET /tags/{slug}` | タグの情報と最新の版。統合済みの別名は 308 で正規の slug へ |
| `GET /tags/{slug}/releases?cursor=` | 版の一覧 |
| `GET /tags/{slug}/releases/{version\|latest}?group=` | 1 つの版の、1 つのまとまりのファイルと出典 |
| `GET /tags/{slug}/changes?group=&since=` | 版の間の差分（12.7） |
| `GET /tags/{slug}/words?group=&cursor=` | 現在の語。閲覧用で、版より新しいことがあるので同期には使わない |
| `GET /words/{id}` | 語の詳細、属するタグ、出典。削除済みなら理由 |
| `GET /sources`、`GET /sources/{id}` | 出典とライセンス |
| `GET /submissions/{batch_id}` | 投稿の状態（12.10） |
| `POST /submissions/{batch_id}/withdraw` | 取り下げ。本文は `{"items": [0, 2]}`、省略すると全部 |

`group` は `open`・`by-sa`・`odbl` のどれかで、省略すると `open` です。語を返す応答には、1 つのまとまりの語だけを入れます。

タグの応答:

```json
{"slug": "...", "name": "...", "description": "...", "status": "public",
 "latest_version": 15, "updated_at": "2027-02-01T03:00:00Z",
 "groups": {"open": {"word_count": 1234}, "by-sa": {"word_count": 56}}}
```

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
- ファイルはすべて ZIP にし、`LICENSE.txt` と `SOURCES.txt` を入れます（6 章）。ZIP は Cloudflare が既定でキャッシュする拡張子です。JSON と txt は既定ではキャッシュされません（[Default cache behavior](https://developers.cloudflare.com/cache/concepts/default-cache-behavior/)）。
- 10 万語を超えるときは `part` を分けます。`excluded` は 7 章の「書き出せない語」の件数と理由です。

### 12.7 同期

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
  - `hidden`: 通報で非公開
  - `corrected`: 修正
  - `untagged`: タグから外れた
  - `moved`: まとまりが変わった
- 6 章の「`open` を優先」により、語が `by-sa` と `open` の間を移ることがあります。複数のまとまりを使う側は、まとまりごとに語の集合を持ちます。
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

- `open` は `["CC0-1.0", "JP-POST"]` のように、含まれる種類をすべて並べます。郵便番号は CC0 ではないので、`open` を「CC0」とだけ書きません。
- ヘッダーにも `Link: <ライセンスの URL>; rel="license"` を付けます。
- JMdict を含む `by-sa` では、`notice` に次の 3 つを入れます。EDRDG がこれを求めており（[licence](https://www.edrdg.org/edrdg/licence.html)）、データを受け取った側にも同じ条件がかかるためです。Verbivium 自身も月 1 回以上取り込みます。
  - 出典の表示
  - 「Web で辞書の機能を出すなら画面ごとに表示し、月 1 回以上更新する」こと
  - ライセンス文書へのリンク
- 語ごとの出典は `GET /words/{id}` で返します。一覧と差分では語ごとには出さず、応答全体の `sources` で示します。

### 12.9 キャッシュ・レート制限・CORS

| 対象 | Cache-Control | 検証 |
|---|---|---|
| 版のファイル（URL に版の番号を含む） | `public, max-age=31536000, immutable` | R2 の `httpEtag` |
| `releases/latest` | 302 で版の URL へ。`max-age=300` | — |
| タグ・版・差分・出典・`meta` | `public, max-age=300` | `ETag` と `If-None-Match` で 304 |
| `words` | `public, max-age=60` | `ETag` |
| 投稿の状態・取り下げ | `no-store` | — |

- Worker の Cache API はカスタムドメインで使います。キャッシュの中身はデータセンターの間で複製されません。応答に `ETag` があれば、`cache.match` が `If-None-Match` に 304 を返します（[Cache API](https://developers.cloudflare.com/workers/runtime-apis/cache/)、[R2 と Cache API](https://developers.cloudflare.com/r2/examples/cache-api/)）。
- 版のファイルは作り直しません（4 章）。中身を直すときは次の版を作ります。
- レート制限は Workers の Rate Limiting で行います。
  - 期間は 10 秒か 60 秒だけで、場所ごとの概算です（[Rate Limiting](https://developers.cloudflare.com/workers/runtime-apis/bindings/rate-limit/)）。1 時間や 1 日の上限は D1 の件数で数えます。
  - 契約として約束するのは 429 と `Retry-After` だけで、数値は約束しません。
  - 初期値は、読み取りが 1 IP あたり 60 秒に 300 回、取り下げが 60 秒に 10 回です。
  - 資料は IP を鍵にすることを勧めていません。ただ認証のない API なので、鍵付きハッシュにした IP を鍵にし、値はゆるめにします。
- CORS は次のとおりです。
  - `/api/v1/` の GET と取り下げは `Access-Control-Allow-Origin: *` にし、Cookie は使いません。
  - `Expose-Headers` に `ETag, Link, Retry-After, Deprecation, Sunset` を入れます。
  - `/api/site/` は自サイトの Origin だけを許します。
  - 配布ファイルは、R2 の CORS 設定で任意の Origin からの GET を許します。

### 12.10 投稿の状態

```json
{"batch_id": "...", "created_at": "...", "next_check_at": "2027-02-08T00:00:00Z",
 "items": [{"index": 0, "status": "accepted", "word_id": "...", "published": {"tag": "...", "version": 16}},
           {"index": 1, "status": "rejected", "code": "personal_info"},
           {"index": 2, "status": "queued"}]}
```

- 匿名の投稿は、AI が週 1 回まとめて検査して取り込みます。`next_check_at` は次の検査の予定です。語が公開されるのはその後の版の生成時で、最長で約 1 週間と版の生成時間がかかります。
- `status` は `queued`・`accepted`・`rejected`・`withdrawn` のどれかです。`rejected` の `code` には、機械検査と AI 検査の理由（`invalid_reading`、`personal_info` など）が入ります。すでに同じタグに入っている語は、`accepted` に `code: duplicate` を付けます。先の投稿が取り下げられても、後の投稿者の分は残ります。取り下げた投稿の内容はすぐに消し、却下した内容は 90 日で消します。
- 1 回の検査で扱う件数には上限を設けます。超えた分は `queued` のまま、次の回に回します。

### 12.11 悪用対策

- 投稿と通報には、自サイトの画面で Turnstile を使います。
  - トークンは 300 秒で切れ、1 回しか検証できません（[Turnstile](https://developers.cloudflare.com/turnstile/get-started/client-side-rendering/)）。
  - ウィジェットは、登録したホスト名でしか使えません（[Hostname management](https://developers.cloudflare.com/turnstile/additional-configuration/hostname-management/)）。
  - さらに、投稿元のハッシュごとの件数上限（5 章）を設け、AI に送る前に重複を除きます。
- 読み取りは、大量に取得してもかまいません（CC0 のため）。負荷はキャッシュと R2 からの直接配信で受けます。その外側に WAF のレート制限ルールを 1 本置きます（Free プランは 1 本まで。[Rate limiting rules](https://developers.cloudflare.com/waf/rate-limiting-rules/)）。
- 取り下げ用の鍵は総当たりできない長さにし、失敗した回数も制限します。

### 12.12 利用規約で決められること

CC0 は著作権と関連する権利を放棄します。そのため、規約でデータそのものの利用は縛れません。

| 縛れること（API とサイトの使い方） | 縛れないこと（データの利用） |
|---|---|
| レート制限を守る、制限を回避しない、過大な負荷をかけない | CC0 の語の複製・改変・商用利用・再配布の禁止 |
| 規約に違反した人のアクセスを止める | 出典表示の義務（お願いにとどめる） |
| 無保証、語の実在や正確さを保証しない（CC0 にも無保証の条項がある） | 配布済みの語の回収 |
| Verbivium の名前やロゴで推奨・提携を装うことの禁止（CC0 は商標を許諾しない） | `by-sa` の語への制限の追加（CC BY-SA 4.0 は下流への制限の追加を禁じている） |
| 投稿者による保証（CC0 で出す、丸写ししない、私人の個人情報を含めない） | 規約に同意していない再配布先への義務 |

- 郵便番号は CC0 ではなく、日本郵便の条件に従います。`odbl` の語には ODbL の条件がそのままかかります。
- 画面の文章、ロゴ、プログラムは CC0 にしません。タグの名前と説明は利用者が書くものなので、投稿と同じく CC0 で受け付けます。

### 12.13 後の版に回すもの

API キーと第三者からの直接投稿、全件のダンプ、読みによる語の検索、署名（9 章）、webhook、GraphQL、OAuth。
