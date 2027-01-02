# データモデルとカテゴリ

## 4. データモデル

単語と出典は分けて持ちます。同じ語が複数の出典から来るためです。

| 表 | 主な列 |
|---|---|
| `words` | id, reading, surface, pos。（reading, surface, pos）で一意 |
| `sources` | id, name, url, license_id, attribution, last_imported_at |
| `word_sources` | word_id, source_id, added_at, removed_at。（word_id, source_id）が主キー |
| `tags` | id, slug, name, description, alias_of, parent_id（親のカテゴリ）, created_by（`operator` か `ai`）, release_attempted_at（版の生成を試した時刻）, dirty（版に反映していない変更の数）, fingerprint（最新の版の内容の指紋） |
| `word_tags` | word_id, tag_id, source_id, added_at, removed_at。（word_id, tag_id, source_id）が主キー |
| `users` | id, google_sub（一意）, created_at |
| `sessions` | token_hash（Cookie の値の SHA-256）, user_id, created_at, expires_at |
| `submissions` | id, user_id（ログインを必須にする前の登録と、削除したアカウントの登録は空）, batch_id, source_hash, withdraw_token_hash, reading, surface, pos, tags（決まったカテゴリの slug の JSON 配列。決定待ちは `[]`）, category_request（「その他」で送られた希望の名前）, terms_version, status, check_result, created_at |
| `tag_releases` | tag_id, version（まとまりで共通）, previous_version, created_at, snapshot_at（語を読み込んだ時刻） |
| `release_files` | tag_id, version, license_group, format, part, word_count, bytes, sha256, r2_key, excluded |
| `reports` | id, word_id, reason, status, created_at, kind, tag_id, check_result, checked_at |

公開 API（[12 章](public-api.md)）のために、次の列も持ちます。

- `word_sources`・`word_tags`: removed_reason（差分の理由）。`word_tags` の `report` は、指摘の判定でカテゴリから外した印。取込・再投稿・統合で戻さない（差分の同期では `untagged` として出す）
- `words`: hidden_at, hidden_reason（指摘で隠した語が取込で戻らないようにする）
- `reports`: `kind` は理由（`reading`・`surface`・`category`・`private`・`offensive`・`other`。移行前の指摘は NULL）、`tag_id` は `category` のときだけの正本のカテゴリ、`status` は `open`・`held`・`accepted`・`dismissed`・`closed`、`check_result` は判定の記録（JSON。AI の応答の本文は入れない）、`checked_at` は受付中でなくなった時刻。`reason` は新しい指摘ではくわしい内容（空文字もある）。流れは[指摘の判定と処理](report-handling.md)
- `tags`: status, created_at, updated_at, merged_at
- `submissions`: checked_at, reject_code, word_id, via。（source_hash, created_at）と（user_id, created_at）に索引
- `sources`: slug, notice, terms_url

### カテゴリ

画面の「カテゴリ」は、DB と公開 API では `tags`（tag）と呼びます。slug は URL と配布ファイルの中身（JSON の `tag`）に残るので、作った後は変えません。

- ［決定］語を入れるカテゴリは、1 語につき 1 つ。表記ゆれで辞書が割れないように、自由入力のタグは受け付けない。
- 一覧は運営者が持つ。移行 `0004_categories.sql` で入るのは、地名、医学、ゲーム、FF14（ゲームの子。別名 FFXIV）、VTuber、アニメ、漫画（別名 マンガ）、音楽、スポーツ、鉄道、IT、法律、顔文字。`0005_person_category.sql` で人名が加わり、VTuber は人名の子になる。`0008_subcategories.sql` で、地名の子の日本の地名・海外の地名と、医学の子の病名・症状、医薬品、検査・治療、解剖・生理が加わる。`0010_natural_science.sql` は、「理系」がある DB だけで、それを「自然科学」に作り替えて別名にし、子の物理学、地学・天文を加える。`0011_game_titles.sql` で、ゲームの子にポケモン、マリオ、ゼルダの伝説などのタイトルが加わる。語がまだないカテゴリは版を作らず、一覧では「準備中」と出す。
- 上下関係は 2 段まで。子の `parent_id` は、最上位（`parent_id` が空で、別名でない公開中のもの）だけを指す。この制約は SQL ではなく、書き込む側（移行、AI の判定、手作業の SQL）で守る。
- 子に入れた語は、受け入れのときに親の `word_tags` にも書く（読むときに合わせるのではない）。取り下げは子と親の両方から消し、親にも直接投稿した語は親に残す。
- 取込先は最上位のカテゴリに限る（取込は親の行を書かない）。
- カテゴリの親の付け替えは API を作らない。語の行の補充と消去が要るので、移行（例: `0005_person_category.sql`）か手作業の SQL で行う。
- カテゴリになる前の投稿は、`tags` に複数の slug を持つ。書き換えず、そのまま受け入れ・取り下げに使う。公開していない slug が 1 つでもある語は、受け入れずに待ちのままにする。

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

- 取込元から消えた語と取り下げた語は、行を消さず `removed_at` を入れる。利用者の投稿の出典（`word_sources` の `source_id = 1`）は、受け入れた投稿が残る語では、指摘で所属がすべて外れていても消さない。
- カテゴリの版は作った後に書き換えない。差分は版の比較で作る。巻き戻しは前の内容で新しい版を作り、番号は戻さない。
- 取込で件数が大きく減ったときは、何も反映せず取込を失敗で終わらせ、管理者の確認を待つ。取込元の不具合で辞書が空になるのを防ぎます。
