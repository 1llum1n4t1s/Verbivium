# カテゴリ方式・指摘の AI 判定より前の版への巻き戻し

`migrations/0004_categories.sql` より前のコミットに本番の配信を戻すときに使う。それより後で、指摘の AI 判定（`migrations/0006_report_review.sql`）より前へ戻すときは、最後の節だけを使う。SQL は本番の D1（`--remote`）を書き換える。

投稿を `off` にしても、15 分ごとの検査は動き続ける。古い Worker は、カテゴリの決定待ち（`tags` が `[]`）の語を「カテゴリなし」のまま受け入れ、子の語の取り下げで親の辞書の行を消さない。次の順で戻す。

1. 戻すコミットの `wrangler.toml` で、`SUBMISSIONS` を `off`、`AI_CHECK` を `review` にする（`nuntius` と `accept` 以外の値なら、検査は何もしない）。`wrangler rollback` は、前の版の `AI_CHECK = "nuntius"` ごと戻すので使わない。
2. 配信の前に、最後の節のとおり指摘で外した行を控え、決定待ちの語を保留に退避する。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET status = 'held' WHERE status = 'queued' AND tags = '[]'"
```

3. 戻すコミットで `bun run build` と `wrangler deploy` を行う。
4. 子のカテゴリに受け入れた語がある場合は、戻した後の取り下げで親の辞書に行が残る。次を流すと、残った行を消し、取り下げた語の希望の名前も消す。何度流してもよいので、取り下げがあるたびと、新しい版を配信し直した後に流す。

```powershell
$orphaned = "word_tags.source_id = 1 AND word_tags.removed_at IS NULL AND EXISTS (SELECT 1 FROM tags c JOIN word_tags child ON child.tag_id = c.id WHERE c.parent_id = word_tags.tag_id AND child.word_id = word_tags.word_id AND child.source_id = 1 AND child.removed_reason = 'withdrawn') AND NOT EXISTS (SELECT 1 FROM submissions s, json_each(s.tags) j JOIN tags g ON g.slug = j.value WHERE s.word_id = word_tags.word_id AND s.status = 'accepted' AND word_tags.tag_id IN (COALESCE(g.alias_of, g.id), (SELECT p.parent_id FROM tags p WHERE p.id = COALESCE(g.alias_of, g.id))))"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE tags SET dirty = dirty + 1, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now') WHERE id IN (SELECT tag_id FROM word_tags WHERE $orphaned)"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE word_tags SET removed_at = strftime('%Y-%m-%dT%H:%M:%SZ','now'), removed_reason = 'withdrawn' WHERE $orphaned"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE word_sources SET removed_at = strftime('%Y-%m-%dT%H:%M:%SZ','now'), removed_reason = 'withdrawn' WHERE source_id = 1 AND removed_at IS NULL AND word_id IN (SELECT word_id FROM word_tags WHERE removed_reason = 'withdrawn') AND NOT EXISTS (SELECT 1 FROM word_tags wt WHERE wt.word_id = word_sources.word_id AND wt.source_id = 1 AND wt.removed_at IS NULL) AND NOT EXISTS (SELECT 1 FROM submissions s WHERE s.word_id = word_sources.word_id AND s.status = 'accepted')"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET category_request = NULL WHERE status = 'withdrawn' AND category_request IS NOT NULL"
```

新しい版を配信し直したら、2 で退避した語を待ちに戻す。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET status = 'queued' WHERE status = 'held' AND tags = '[]' AND category_request IS NOT NULL AND COALESCE(json_extract(check_result, '$.v'), '') <> 'category_failed'"
```

## 指摘の AI 判定より前へ戻すとき

カテゴリ方式より前へ戻すときも当てはまる。古い Worker の投稿の受け入れとカテゴリの統合、古い取込は、指摘の判定でカテゴリから外した行（`word_tags.removed_reason = 'report'`）を生き返らせる。戻す前に `SELECT word_id, tag_id, source_id FROM word_tags WHERE removed_reason = 'report'` で外した行を控え、戻した後に生き返っていたら外し直す（対象の `tags.dirty` も増やす）。
