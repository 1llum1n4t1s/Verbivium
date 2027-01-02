# 取込元と取込

## 取込を Worker の外で行う理由

Workers のメモリは 1 回あたり 128 MB、CPU 時間は有料プランで最大 5 分です（[Workers limits](https://developers.cloudflare.com/workers/platform/limits/)、2026-12-17 確認）。全件ダンプの処理には向かないため、取込は外で行います。今は `crates/import` の CLI で SQL を作り、`wrangler d1 execute` で流す手作業です（手順は [README](../../README.md)）。定期実行の場所は未決です。

D1 の 1 DB の上限は有料 10 GB・無料 500 MB、1 回の問い合わせ結果は 50 MB までです（[D1 limits](https://developers.cloudflare.com/d1/platform/limits/)、同日確認）。配布ファイルは Worker の定期実行で作ります。版を作り直すカテゴリの語を 1 回の問い合わせでまとめて読み、語数の上限ごとに ZIP を分けて R2 に置きます。

## 3. 取込元

［未確認］を除く条件は、2026-12-17 に公式ページの取得結果（抜粋）で確認しました。取込元を足す前に原文を読み直します。取り込んでいるのは、段階が「最初の版」の 2 つだけです。

再取込では、今回の取込元にある語の出典（`word_sources`）を生きた状態にします。指摘でカテゴリから外した（`word_tags` の removed_reason が `report`）語は、カテゴリには戻しませんが、出典は取り下げず、この取込元の行も外した印（`report`）を付けて作ります。管理者がカテゴリに戻せば公開されます。語とカテゴリの行が生きていて出典だけが取り下げられていた場合は、再取込で出典を戻し、版を作り直します。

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

## 子カテゴリ

- 郵便番号の地名は「日本の地名」にも入れる。DMiME の語は、表記の語尾で「病名・症状」「医薬品」「検査・治療」「解剖・生理」のどれかに入れる（規則は `crates/import/src/dmime.rs` の `CHILDREN`。どれにも当たらない語は「医学」だけ）。
- 移行 `0008_subcategories.sql` は、同じ規則でその時点の語を子に入れる。
