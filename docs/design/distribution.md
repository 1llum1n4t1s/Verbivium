# ライセンスと配布形式

## 6. ライセンスと出典表示

ライセンスの違う語を同じファイルに混ぜません。

| まとまり | 含むライセンス |
|---|---|
| `open` | CC0-1.0、JP-POST、利用者の投稿 |
| `by-sa` | CC-BY-SA-4.0 |
| `odbl` | ODbL-1.0 |
| `gpl` | GPL-2.0-only（DMiME） |

- 同じ語が複数のまとまりにあるときは、`open` を優先して 1 回だけ出す。
- 上の表に無いライセンスの出典しかない語は配らない。
- 新しい版を作るかは、語（読み・表記・品詞）と、`SOURCES.txt` に出る出典の値（名前・URL・ライセンス・出典表示・説明）の変化で決める。版の記録は、そのカテゴリの版の生成を最後に始めた実行だけが行う（重なった古い実行は記録しない）。
- `gpl` の ZIP には、GPL-2.0 の全文（`GPL-2.0.txt`）も同梱する。著作権表示・変換した旨と日付・版・ソースの場所・無保証は、出典の説明（`sources.notice`）に書き、ライセンスと出典の画面と `SOURCES.txt` に出す。
- 出典・著作権の表示は、辞書ごとのライセンスと出典の画面（`/tags/{slug}/license`）に、語のまとまりごとに出す。ダウンロードする画面と「iPhone に入れる」画面には、そこへのボタンを置く。`open` 以外は ZIP に `LICENSE.txt` を同梱し、`open` も出典の一覧を同梱する。
- ［未確認］CC BY-SA の語を含むファイル全体に継承がどこまで及ぶか。分けて配るのは安全側の扱いです。

## 7. 配布形式

配っている形式は、Microsoft IME・Google 日本語入力・ATOK・JSON です。Mac 用と Gboard 用のファイルは未実装で、表の行は調査結果です。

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

- 書き出せない語は除き、件数と理由をダウンロード画面に出す。すべての語を書き出せない形式は、理由だけを出してボタンを置かない。
- 1 回のダウンロードは 100,000 語まで。超えるカテゴリは分割する。地名は都道府県で分けず、「地名」の 1 つのカテゴリにまとめる。
- 未実装: 2 回目以降に「前回からの追加分」を選べるようにする。削除と修正は他の IME には反映できないため、該当する語の一覧を見せます。
