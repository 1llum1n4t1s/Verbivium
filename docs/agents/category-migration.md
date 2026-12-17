# カテゴリ方式への移行

`migrations/0004_categories.sql` を本番へ反映するときだけ使う。どの SQL も本番の D1（`--remote`）を書き換える。通常の配信は [README](../../README.md) の「本番への反映」、前の版へ戻す手順は [category-rollback.md](category-rollback.md)。

- 移行と配信の間は投稿しない。古い Worker が、自由入力のハッシュタグのまま受け付けてしまう。
- 配信の後に、FF14 の親、カテゴリの一覧、公開していない slug を持つ待ちの語が無いこと（3 つ目は 0 件）を確かめる。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "SELECT t.slug, p.slug AS parent FROM tags t JOIN tags p ON p.id = t.parent_id WHERE t.slug = 'ff14'"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "SELECT slug, name, status, alias_of, parent_id, created_by FROM tags ORDER BY slug"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "SELECT DISTINCT j.value FROM submissions s, json_each(s.tags) j WHERE s.status = 'queued' AND NOT EXISTS (SELECT 1 FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = j.value AND c.status = 'public')"
```

3 つ目が 0 件でないときは、移行と配信の間に、古い Worker が一覧に無いタグで語を受け付けている。そのままでは検査されないので、次の 3 つを順に流す。1 つ目は、公開カテゴリの slug もある語から、それ以外の slug を外す。2 つ目は、希望の名前にできない slug（21 文字以上か予約語）の語を却下する。3 つ目は、残りの最初の slug を希望の名前に移し、「その他」と同じ判定に乗せる。流した後に、上の 3 つ目で 0 件になることを確かめる。

```powershell
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET tags = (SELECT json_group_array(j.value) FROM json_each(submissions.tags) j WHERE EXISTS (SELECT 1 FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = j.value AND c.status = 'public')) WHERE status = 'queued' AND EXISTS (SELECT 1 FROM json_each(submissions.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE c.status = 'public') AND EXISTS (SELECT 1 FROM json_each(submissions.tags) j WHERE NOT EXISTS (SELECT 1 FROM tags t JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE t.slug = j.value AND c.status = 'public'))"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET status = 'rejected', reject_code = 'invalid_category', checked_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE status = 'queued' AND tags <> '[]' AND NOT EXISTS (SELECT 1 FROM json_each(submissions.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE c.status = 'public') AND (length(json_extract(tags, '$[0]')) > 20 OR json_extract(tags, '$[0]') IN ('その他', 'そのた', 'ソノタ', '未分類', 'なし', 'ナシ', 'other', 'misc', 'none'))"
node_modules/.bin/wrangler.exe d1 execute verbivium --remote --command "UPDATE submissions SET category_request = json_extract(tags, '$[0]'), tags = '[]', check_result = NULL WHERE status = 'queued' AND tags <> '[]' AND NOT EXISTS (SELECT 1 FROM json_each(submissions.tags) j JOIN tags t ON t.slug = j.value JOIN tags c ON c.id = COALESCE(t.alias_of, t.id) WHERE c.status = 'public')"
```
