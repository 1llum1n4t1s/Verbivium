# Verbivium 設計書（初版）

作成日: 2026-12-17。実装はまだありません。

記号: **［決定］** は決まったこと、**［提案］** は未承認の案、**［未確認］** は裏付けが取れていないことです。印のない項目は提案です。

## 1. 目的と範囲

IME の辞書を Web で共有し合うサービスです。単語をハッシュタグで管理し、タグ単位でダウンロードします。

- ［決定］特定の IME 専用にしない。
- ［決定］Windows のほか、Mac とスマホにも対応する。
- ［決定］Mac を持たない iPhone の利用者には、当面は 1 語ずつコピーして iPhone に入れる画面を出す。専用キーボードアプリは後で考える。
- ［決定］利用者の投稿は CC0 1.0 で受け付ける。
- ［決定］単語の登録には Google のログインが要る。scope は `openid` だけで、保存するのは Google の利用者 ID（`sub`）だけ。メールアドレス・名前・アイコンは受け取らない。検索・ダウンロード・通報はログイン不要。
- ［決定］登録した投稿は、AI が週 1 回チェックして取り込む。人の確認は必須にしない。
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
| [DMiME（医学用語）](https://github.com/c-colloid/DMiME) | `GPL-2.0-only`。全文・著作権表示・変換した旨・版・ソースの場所を添える | あり（英数字を含むものがある） | 最初の版 |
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
| `users` | id, google_sub（一意）, created_at |
| `sessions` | token_hash（Cookie の値の SHA-256）, user_id, created_at, expires_at |
| `submissions` | id, user_id（ログインを必須にする前の登録と、削除したアカウントの登録は空）, batch_id, source_hash, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, check_result, created_at |
| `tag_releases` | tag_id, version（まとまりで共通）, previous_version, created_at, snapshot_at（語を読み込んだ時刻） |
| `release_files` | tag_id, version, license_group, format, part, word_count, bytes, sha256, r2_key, excluded |
| `reports` | id, word_id, reason, status, created_at |

公開 API（12 章）のために、次の列も持ちます。

- `word_sources`・`word_tags`: removed_reason（差分の理由）
- `words`: hidden_at, hidden_reason（通報で隠した語が取込で戻らないようにする）
- `tags`: status, created_at, updated_at, merged_at
- `submissions`: checked_at, reject_code, word_id, via。（source_hash, created_at）と（user_id, created_at）に索引
- `sources`: slug, notice, terms_url

### 正規化

- 読みはひらがな、長音（ー）、中黒（・）にそろえる。片仮名と半角カナは変換する。取込元の DMiME の語だけは、半角の英数字と記号（`- / ( ) " . +` と読点）を残す。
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
- AI が判断できない投稿は保留（非公開）にする。管理者は確認して公開できるが、確認は必須ではない。保留を公開する管理の操作は、まだ無い。
- ［決定］AI は Nuntius（自作の LLM 中継。`nuntius.kagayoi.com`）を通して呼び、モデルは Claude Haiku の系列にする。1 回の呼び出しは 100 語（24 KiB）まで、1 回の実行は 50 回（5,000 語）まで。直近の月曜 0 時（UTC）より前の投稿を、15 分おきの実行で残りがなくなるまで検査する（週の語数の上限はない）。出力が使えなかった語は次の月曜の区切りの後に尋ね直し、2 回で保留にする。使えない出力が 10 回続いた実行は打ち切る。月曜を待たずに検査するときは `scripts/review-now.ts` を使う。出力は「番号 判定コード」の行だけを受け付ける。
- 通信、認証、上限の失敗では投稿を「待ち」のまま残す。出力が使えないときは束を半分に分け、まだ尋ねていない束と交互に尋ね直し、2 回判定が出なかった語は保留にする。
- 投稿の文字列は AI への指示ではなくデータとして渡し、AI の出力は決まった形式（語ごとの判定）だけを受け付ける。人の確認がないため、投稿文で判定を誘導されないようにする。
- 誤りは通報と版の巻き戻しで直す。
- 1 回の AI チェックで扱う件数に上限を設け、超えた分は次の回に回す。
- 投稿の状態は API で確認できる（12.10）。第三者のアプリからは投稿用 URL を使う（12.3）。
- 件数の上限は、利用者ごとと投稿元ごとに、それぞれ 24 時間で 100,000 語。

### ログインと本人の操作

- 機械的な大量投稿は [Turnstile](https://developers.cloudflare.com/turnstile/) で防ぐ。
- 投稿元は IP アドレスを鍵付きハッシュにして記録し、90 日で消す。回数の制限と、荒らしをまとめて取り下げるために使う。
- ログインは Google の OpenID Connect（認可コード + PKCE）。ID トークンはトークンの窓口から TLS で直接受け取るので、署名は検証せず、iss・aud・exp・nonce・sub を確かめる。
- セッションは 30 日の固定期限。Cookie は `__Host-` 付き・`HttpOnly`・`SameSite=Lax` で、D1 にはハッシュだけを残し、期限切れは週次の処理で消す。
- 登録した単語の画面（`/me`）で、受付の一覧と語ごとの状態を見て、取り下げる。公開 API の鍵では取り下げられない。一覧は新しい順に 100 受付ずつ返し、「続きを表示」で古い受付まで取り下げられる（続きの起点は、受付の最初の行の id）。受付を見分けられるように、各受付には先頭の 3 語の表記（内容を消した語を除く）と、ハッシュタグ（受付の先頭 1,000 語に付いたもの、最大 20）を添える。
- アカウントを削除すると、利用者 ID とセッションを消し、登録との結び付きを外す。登録した語は残る（CC0 は撤回できない）。
- ログインを必須にする前の匿名の登録は、表示済みの取り下げ用の鍵で取り下げる。鍵をなくした場合は、通報で対応する。
- タグの新規作成は投稿と一緒に申請できるが、公開は確認後。タグの統合と名前の変更は管理者だけが行う。
- タグの統合は `POST /api/site/admin/tags/{slug}/alias`、本文 `{"to": "<slug>"}`。`{slug}` を `to` の別名（`alias_of`）にする。
  - 元タグの `word_tags` は消さずに統合先へ写し、統合先の版を作り直す。元タグを指していた別名は統合先へ付け替える。別名は常に 1 段。
  - 統合の前に出した元タグの版とファイルは残す。版の番号を指定した URL（`/tags/{別名}/releases/{number}`）は転送せずにそのまま返し、ほかの `/tags/{別名}` 以下は 308 で統合先へ転送する。
  - 同じ指定で何度呼んでも結果は変わらず、応答は `{"ok": true, "to": "<slug>", "aliases": [統合先の別名]}`。
  - 無い `{slug}` は 404。無い統合先、自分自身、別名や未承認のタグを統合先にする指定、すでに別のタグの別名であるもの、取込元の語があるタグは 422。取込は元の slug の行だけを更新するため、取込元のあるタグは統合できない。
  - 以後の投稿は統合先に付く。取り下げと通報は、元タグに残した行にも効く。
  - 戻す API は無い。写した行は `added_at` が元タグの `merged_at` と同じなので、統合先のその行を消し、元タグの `alias_of` と `merged_at` を空にすれば戻せる（統合後に同じ語が統合先へ投稿されていないかは、受付の記録で確かめる）。
- 管理画面は必ず認証する。

### ファイルでの一括投稿

- ［決定］登録画面は「ファイルから」と「1 語ずつ」をタブで分け、語の一覧・ハッシュタグの指定・送信も別にする。

登録にはログインが要ります。

```
ファイルを選ぶ ─> ブラウザー内で解析 ─> 一覧で確認して選ぶ ─> ハッシュタグを付ける ─> 同意して送信
```

- 対応形式は Microsoft IME、Google 日本語入力、ATOK のタブ区切りテキスト（UTF-8、BOM 付き UTF-16、Shift_JIS を自動判別）。Mac の plist と Gboard の ZIP は、実機確認の後に足す。
- 解析はブラウザー内で行う（Rust を WebAssembly にする）。ファイルそのものは送らず、利用者が選んだ語だけを送る。
- 解析は KuzuKey の `dictionary_transfer.rs` を出発点にする。KuzuKey 向けの長さ制限は持ち込まない。
- ユーザー辞書には私的な語が混ざるため、次のようにする。
  - 品詞が人名・姓・名の語は、最初は選択を外しておく。品詞では私人と芸能人を区別できないので、これは安全側の初期値です。公表されている芸名・著名人の名前は投稿でき、まとめて選ぶボタンを置く。AI チェックでは公に知られた名前かを判定し、確かめられなければ保留にする（提案。知名度の低い芸人は保留になりうる）。
  - メールアドレス、電話番号、郵便番号らしい文字を含む行は除く。
  - コメント欄は送らない。
- 除いた行は、件数と理由を画面に出す。重複と登録済みの語も分けて示す。
- ハッシュタグは 1 つ以上必須。まとめて付けて、語ごとに直せる。全部の語に付ける欄は、ファイルのタブと、投稿用 URL の語にハッシュタグの無いものがあるときに出す。入力中は公開中の候補と、新しいハッシュタグかどうかを示す。
- 一覧は、単語かよみでの絞り込み、表示条件の語の一括の選択と解除、語ごとの「直す」「削除」ができる。頁送りは一覧の上と下に置く。
- 未送信の語がある画面を離れるときは確かめる。下書きはそのタブの sessionStorage に置き、戻ったら復元する（保存できない大きさのときは画面に出す）。下書きは利用者に結び付ける（`/api/site/me` の `user_key` は内部の ID のハッシュで、別の利用者の下書きは消す）。下書きがあるままログアウトやアカウントの削除をするときは、語数を示して確かめる。同意欄の利用規約とプライバシーポリシーは別のタブで開く。
- 送信の欄の上に次の検査の予定日を出す。受け付けなかった語は、理由を添えて一覧に残す。
- 1 回の送信は 50,000 語（本文 10 MB）まで。D1 の束縛値は 2 MB までなので、INSERT は 1,000 語ずつの文に分けて 1 つの batch にする。受付の詳細は 500 語ずつ画面に描く。
- 1 回の送信を 1 つのまとまりとして扱い、登録した単語の画面からまとめて取り下げられる。
- 件数が多いと AI チェックが数時間以上かかることがある。大量の投稿がほかの投稿を待たせないよう、利用者（匿名の登録は投稿元）ごとに順番に検査する。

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
| `gpl` | GPL-2.0-only（DMiME） |

- 同じ語が複数のまとまりにあるときは、`open` を優先して 1 回だけ出す。
- `gpl` の ZIP には、GPL-2.0 の全文（`GPL-2.0.txt`）も同梱する。著作権表示・変換した旨と日付・版・ソースの場所・無保証は、出典の説明（`sources.notice`）に書き、画面と `SOURCES.txt` に出す。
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
| iPhone 単体 | Web の「iPhone に入れる」画面 | 読みと語を別々のボタンでコピー | — |

- 書き出せない語は除き、件数と理由をダウンロード画面に出す。
- 1 回のダウンロードは 100,000 語まで。超えるタグは分割する。地名は都道府県で分けず、「地名」の 1 つのタグにまとめる。
- 2 回目以降は「前回からの追加分」を選べるようにする。削除と修正は他の IME には反映できないため、該当する語の一覧を見せます。

## 8. 画面と API

画面（操作の入口はボタンにする。スマホを基準に作る）。画面の上の分類の名前は「ハッシュタグ」、配る語の集まりは「辞書」と呼ぶ:

- 幅 60rem 以上は左右 2 列。左の列（固定）にサイトの名前、主な操作、公開中の辞書の数、規約のボタンを置き、辞書の詳細ではダウンロードも左の列に置く。右の列は本文で、ハッシュタグの検索は上に固定する。狭い画面は 1 列で、規約のボタンは本文の後ろ、ダウンロードは見出しの下に戻す。読み上げと Tab の順は、ブランドと主な操作、本文、ダウンロード、規約のボタン。本文が長いので、広い画面では辞書の詳細の見出しの下に「ダウンロードへ移る」ボタンを出し、押すとダウンロードの見出しへフォーカスを移す。左の列の幅は、60rem 付近では 18rem まで狭める。公開中の辞書の数には、0 語の辞書を含めない。
- 辞書の一覧と検索（語数の多い順。左に揃え、語数と更新日を添えて、多いほど名前を少し大きく表示する）。0 語の辞書は末尾に「準備中」と添える。探せるのはハッシュタグの名前で、単語では探せないことを、一致がないときに伝える。検索語は URL の `?q=` に残す。ハッシュタグは、既にある語の検索とダウンロードにだけ使い、登録の入口にはしない。登録の入口は「単語を登録する」ボタンにする
- 辞書の詳細（ダウンロード、取り込み手順、含まれる語とその検索、出典）。形式には使える OS を添え、端末に合うものを先頭にする。取り込み手順は形式のボタンのすぐ下に置き、端末におすすめの形式は最初から開く。ダウンロードを押すと開始を伝え、その形式の手順を開く。出典は手順の後ろに、折りたたまずに出す
- iPhone に入れる（1 語ずつコピーする。「登録」は Verbivium への投稿を指すので、この画面では使わない）。主なボタンは「単語をコピー」と「よみをコピーして次の語へ」だけにし、「最初から」と番号での移動は「移動」の折りたたみに置く。最後の語では、表示し終えたことと「辞書に戻る」「最初から」を出す。続きから再開でき、語を探して選んだ語だけを順に表示できる
- 投稿（1 語ずつ、またはファイルで一括）。語数と送信は画面の下に固定し、同意がまだなら同意の欄へ移るボタンを添える。送らずに残った語は、送信の結果からまとめて消せる。ファイルの欄の下に、IME ごとの書き出し方を折りたたみで置く
- 通報（理由を選び、くわしい内容を添える。「その他」のときは必須。欄の誤りは欄の直下に出す）
- ログインと登録した単語（受付の一覧、状態の絞り込み、取り下げ、ログアウト、アカウントの削除）。受付を開いている間は、選んだ語の取り下げを画面の下に固定する。状態は言葉と印の形で示す。アカウントの削除と、ログインなしで登録した語の取り下げは、折りたたみの中から開く。Google でのログインは主なボタンにし、Google のブランド指針の暗い配色を使う
- 管理（保留の審査、タグの統合、取込の状況）

見た目は濃紺（#18243a）・生成り（#fbfaf7）・金茶（#b08d57）の明るい配色だけにします。面は単色で、影とグラデーションは使いません。金茶は線と枠に使います。濃紺の上では砂色（#d9c7a3）を、小さな文字と主な操作（単語を登録する・検索する・ダウンロード）の塗りに使います。ただし辞書の画面（`/tags/` の下）では主な操作がダウンロードやコピーなので、「単語を登録する」は枠だけにします。書体は IBM Plex Sans JP（太さは 500 まで）を自分のサイトから配ります。色の値は `web/style.css` の変数にまとめます。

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
| 1. 最初の版 | 投稿（ファイル一括を含む）と審査、郵便番号の取込、タグ単位のダウンロード、iPhone に入れる画面、読み取り API（12 章） | 各形式で実際に取り込める |
| 2. 継続利用 | 差分ダウンロード、Wikidata・MusicBrainz、KuzuKey の購読 | 版の差分と削除の一覧が正しい |
| 3. 拡張 | CC BY-SA と ODbL の取込元 | まとまりごとの表示が条件を満たす |

## 11. 未決事項

- 公開 API の保守期間と、利用規約の文面（12.4、12.12）。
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
  - 投稿は AI がまとめて検査するため、件数がそのまま費用になる。
- 自サイトの画面も `/api/v1/` を使います。自サイト専用のもの（Turnstile 付きの投稿・通報、ログイン、管理）は `/api/site/` に分け、互換は約束しません。
- 配布ファイルは R2 のカスタムドメイン（`https://files.verbivium.com/`）から直接配り、Worker を通しません。カスタムドメインなら Cloudflare のキャッシュと WAF が使えます。`r2.dev` は流量に制限があり、開発用です（[Public buckets](https://developers.cloudflare.com/r2/buckets/public-buckets/)）。

### 12.2 認証

- 読み取りは認証なしで、API キーも要りません。データは公開ライセンスだからです。
- 呼び出す側には、`User-Agent` にアプリ名・版・連絡先 URL を入れるよう求めます（必須にはしない）。
- v1 の取り下げは、ログインを必須にする前の匿名の登録だけが対象で、登録時に一度だけ返した取り下げ用の鍵で本人を確かめます（`Authorization: Bearer <withdraw_token>`）。鍵は 256 ビットの乱数で、サービスにはハッシュだけを残しています。ログインして登録した投稿には鍵を発行せず、v1 では `invalid_token` になります（取り下げは自サイトの画面から）。
- API キーは v1 に入れません。第三者からの直接投稿が要るようになったら、利用者のアカウントに結び付けた、キー付きの `POST /api/v1/submissions` を追加します。追加なので、既存の契約は変わりません。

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
  - 続きは OFFSET ではなく `cursor` で読みます。D1 は読んだ行数で課金されるためです（[D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)）。
  - 例外は、語の一覧で番号へ飛ぶ `offset` です。前にある語を数えるので、読む行数は番号に比例します（1 語につき約 4 行。86,351 語のタグの末尾で約 35 万行）。飛んだ後の続きは `next_cursor` で読みます。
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
| `GET /tags?q=&sort=&cursor=&limit=` | タグの検索と一覧（公開中のものだけ） |
| `GET /tags/{slug}` | タグの情報と最新の版。統合済みの別名は、`/tags/{slug}` 以下を 308 で正規の slug へ（版の番号を指定した `/releases/{number}` だけは、元の slug の版をそのまま返す） |
| `GET /tags/{slug}/releases?cursor=` | 版の一覧 |
| `GET /tags/{slug}/releases/{version\|latest}?group=` | 1 つの版の、1 つのまとまりのファイルと出典 |
| `GET /tags/{slug}/changes?group=&since=` | 版の間の差分（12.7。未実装） |
| `GET /tags/{slug}/words?group=&q=&offset=&cursor=&limit=` | 現在の語。閲覧用で、版より新しいことがあるので同期には使わない |
| `GET /words/{id}` | 語の詳細、属するタグ、出典。削除済みなら理由 |
| `GET /sources`、`GET /sources/{id}` | 出典とライセンス |
| `GET /submissions/{batch_id}` | 投稿の状態（12.10） |
| `POST /submissions/{batch_id}/withdraw` | 取り下げ。本文は `{"items": [0, 2]}`、省略すると全部 |

`group` は `open`・`by-sa`・`odbl`・`gpl` のどれかで、省略すると `open` です。語を返す応答には、1 つのまとまりの語だけを入れます。

タグの一覧の引数:

- `q`（50 文字まで）は、名前か slug の部分一致です。全角半角と大文字小文字を区別せず、ひらがなとカタカナのどちらでも当たります（1 つの語の中で両方が混ざる名前は、混ざったままの入力だけが当たります）。先頭の `#`・`＃` は無視します。統合した別名で当たると、統合先を返します。
- `sort` を省くと slug の順です。`sort=words` は語数の多い順（同数は slug の順）で、`cursor` は並び順ごとに別です。

語の一覧の引数:

- `q`（50 文字まで）は、読みか表記の部分一致です。読みは半角カナとカタカナをひらがなにそろえて比べ、表記は入力のままと NFKC にそろえた形の両方で比べます。
- `offset`（0 以上）は、その条件の中の先頭から `offset` 語を飛ばします（N 語目は `offset=N-1`）。`cursor` と同時には指定できません。末尾より先は空の `items` です。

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
- ファイルはすべて ZIP にし、`LICENSE.txt` と `SOURCES.txt` を入れます（`gpl` は `GPL-2.0.txt` も。6 章）。ZIP は Cloudflare が既定でキャッシュする拡張子です。JSON と txt は既定ではキャッシュされません（[Default cache behavior](https://developers.cloudflare.com/cache/concepts/default-cache-behavior/)）。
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

- 投稿は、AI が週 1 回まとめて検査して取り込みます。`next_check_at` は次の検査の予定です。語が公開されるのはその後の版の生成時で、最長で約 1 週間と版の生成時間がかかります。
- `status` は `queued`・`accepted`・`rejected`・`withdrawn` のどれかです。保留の投稿は `queued` と返します。`rejected` の `code` には、機械検査と AI 検査の理由（`invalid_word`、`invalid_tags`、`invalid_reading`、`invalid_pos`、`personal_info`、`inappropriate`、`hidden`）が入ります。すでに同じタグに入っている語は、`accepted` に `code: duplicate` を付けます。先の投稿が取り下げられても、後の投稿者の分は残ります。取り下げた投稿の内容はすぐに消し、却下した内容は 90 日で消します。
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
| Verbivium の名前やロゴで推奨・提携を装うことの禁止（CC0 は商標を許諾しない） | `by-sa`・`gpl` の語への制限の追加（CC BY-SA 4.0 と GPL-2.0 は下流への制限の追加を禁じている） |
| 投稿者による保証（CC0 で出す、丸写ししない、私人の個人情報を含めない） | 規約に同意していない再配布先への義務 |

- 郵便番号は CC0 ではなく、日本郵便の条件に従います。`odbl` の語には ODbL の条件が、`gpl` の語には GPL-2.0 の条件がそのままかかります。
- 画面の文章、ロゴ、プログラムは CC0 にしません。タグの名前と説明は利用者が書くものなので、投稿と同じく CC0 で受け付けます。

### 12.13 後の版に回すもの

API キーと第三者からの直接投稿、全件のダンプ、読みによる語の検索、署名（9 章）、webhook、GraphQL、OAuth。
