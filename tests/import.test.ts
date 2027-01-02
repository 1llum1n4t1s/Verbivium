import { $ } from "bun";
import { Database } from "bun:sqlite";
import { expect, test } from "bun:test";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const tool = join(root, "target/release", process.platform === "win32" ? "verbivium-import.exe" : "verbivium-import");

const line = (town: string, kana: string) =>
  `13101,"100  ","1000000","トウキョウト","チヨダク","${kana}","東京都","千代田区","${town}",0,0,0,0,0,0`;

function migrated() {
  const db = new Database(":memory:");
  const directory = join(root, "migrations");
  for (const name of readdirSync(directory).filter((file) => file.endsWith(".sql")).sort()) db.run(readFileSync(join(directory, name), "utf8"));
  return db;
}

async function sql(lines: string[]) {
  const directory = mkdtempSync(join(tmpdir(), "verbivium-import-"));
  try {
    await Bun.write(join(directory, "in.csv"), lines.join("\r\n"));
    await $`${tool} ${join(directory, "in.csv")} ${join(directory, "out.sql")}`.quiet();
    return await Bun.file(join(directory, "out.sql")).text();
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

test("差分を反映し、繰り返しても変わらず、大きく減ったら何もしない", async () => {
  const db = migrated();
  const all = (await Array.fromAsync({ length: 9 }, async (_, i) => i)).map((i) => line(`町${"一二三四五六七八九"[i]}`, `マチ${"アイウエオカキクケ"[i]}`));
  const active = () => db.query("SELECT COUNT(*) AS n FROM word_tags WHERE removed_at IS NULL").get() as { n: number };
  const dirty = () => db.query("SELECT dirty FROM tags WHERE slug = '地名'").get() as { dirty: number };

  const first = await sql(all);
  db.run(first);
  expect(active().n).toBe(20);
  expect(dirty().dirty).toBe(1);
  db.run(first);
  expect(active().n).toBe(20);
  expect(dirty().dirty).toBe(1);

  db.run(await sql(all.slice(1)));
  expect(active().n).toBe(18);
  expect(dirty().dirty).toBe(2);
  expect(db.query("SELECT removed_reason AS r FROM word_tags WHERE removed_at IS NOT NULL").get()).toEqual({ r: "source_removed" });

  const broken = await sql(all.slice(0, 1));
  expect(() => db.run(broken)).toThrow("NOT NULL constraint failed: import_guard.ok");
  expect(active().n).toBe(18);
  expect(dirty().dirty).toBe(2);
  expect(db.query("SELECT ok FROM import_guard").get()).toEqual({ ok: 0 });

  db.run(first);
  expect(active().n).toBe(20);

  db.run(await sql([...all, line("町一", "マチア").replace("13101", "27102").replace("千代田区", "都島区").replace("チヨダク", "ミヤコジマク")]));
  expect(db.query("SELECT DISTINCT t.slug FROM word_tags wt JOIN tags t ON t.id = wt.tag_id ORDER BY t.slug").all()).toEqual([{ slug: "地名" }, { slug: "日本の地名" }]);
  expect(active().n).toBe(22);
});

test("利用者の指摘でカテゴリから外した語は、再取込で戻らず、版も作り直さない", async () => {
  const db = migrated();
  const all = Array.from({ length: 9 }, (_, i) => line(`町${"一二三四五六七八九"[i]}`, `マチ${"アイウエオカキクケ"[i]}`));
  const first = await sql(all);
  db.run(first);
  const live = () => (db.query("SELECT COUNT(*) AS n FROM word_tags WHERE removed_at IS NULL").get() as { n: number }).n;
  const dirty = () => (db.query("SELECT dirty FROM tags WHERE slug = '地名'").get() as { dirty: number }).dirty;
  const total = live();
  const [a, b] = db.query("SELECT DISTINCT word_id FROM word_tags ORDER BY word_id LIMIT 2").all() as { word_id: number }[];
  db.run(`UPDATE word_tags SET removed_at = '2026-12-20T00:00:00Z', removed_reason = 'report' WHERE word_id = ${a.word_id}`);
  db.run(`UPDATE word_tags SET source_id = 1, removed_at = '2026-12-20T00:00:00Z', removed_reason = 'report' WHERE word_id = ${b.word_id}`);
  expect(live()).toBe(total - 4);
  const before = dirty();
  db.run(first);
  expect(live()).toBe(total - 4);
  expect(dirty()).toBe(before);
  expect(db.query("SELECT source_id, removed_reason FROM word_tags WHERE word_id IN (?, ?) ORDER BY word_id, source_id").all(a.word_id, b.word_id)).toEqual([
    ...[2, 2, 1, 1, 2, 2].map((source_id) => ({ source_id, removed_reason: "report" })),
  ]);
  db.run(await sql(all.slice(1)));
  db.run(first);
  expect(live()).toBe(total - 4);

  const [c] = db.query("SELECT word_id FROM word_tags WHERE removed_at IS NULL ORDER BY word_id DESC LIMIT 1").all() as { word_id: number }[];
  const place = (db.query("SELECT id FROM tags WHERE slug = '地名'").get() as { id: number }).id;
  db.run(`INSERT INTO tags (slug, name, status, alias_of, created_at, updated_at) VALUES ('旧地名', '旧地名', 'public', ${place}, '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z')`);
  db.run(`DELETE FROM word_tags WHERE word_id = ${c.word_id}`);
  db.run(`INSERT INTO word_tags (word_id, tag_id, source_id, added_at, removed_at, removed_reason) SELECT ${c.word_id}, id, 1, '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z', 'report' FROM tags WHERE slug = '旧地名'`);
  const aliased = dirty();
  db.run(first);
  expect(live()).toBe(total - 6);
  expect(dirty()).toBe(aliased);
  db.run(`DELETE FROM word_tags WHERE word_id = ${c.word_id}`);
  db.run(first);
  expect(live()).toBe(total - 4);

  const published = () =>
    (db.query("SELECT COUNT(*) AS n FROM word_tags wt JOIN word_sources ws ON ws.word_id = wt.word_id AND ws.source_id = wt.source_id AND ws.removed_at IS NULL WHERE wt.removed_at IS NULL").get() as { n: number }).n;
  db.run(`UPDATE word_tags SET removed_at = NULL, removed_reason = NULL WHERE word_id = ${a.word_id}`);
  expect(published()).toBe(total - 2);

  db.run(`UPDATE word_sources SET removed_at = '2026-12-20T00:00:00Z', removed_reason = 'source_removed' WHERE word_id = ${a.word_id}`);
  expect(published()).toBe(total - 4);
  const hidden = dirty();
  db.run(first);
  expect(published()).toBe(total - 2);
  expect(dirty()).toBe(hidden + 1);
});

async function dmime(version: string, rows: string[], digest?: string) {
  const directory = mkdtempSync(join(tmpdir(), "verbivium-import-"));
  try {
    const tsv = ["# 注釈", ...rows, ""].join("\n");
    const manifest = {
      schema_version: 1,
      version,
      license: "GPL-2.0-only",
      source_url: `https://example.com/v${version}`,
      files: [{ name: "DMiME.tsv", sha256: digest ?? new Bun.CryptoHasher("sha256").update(tsv).digest("hex") }],
    };
    await Bun.write(join(directory, "manifest.json"), JSON.stringify(manifest));
    await Bun.write(join(directory, "in.tsv"), tsv);
    await $`${tool} dmime ${join(directory, "manifest.json")} ${join(directory, "in.tsv")} ${join(directory, "out.sql")}`.quiet();
    return await Bun.file(join(directory, "out.sql")).text();
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

test("DMiME は版の表示を書き換え、版が変われば語が同じでもタグを作り直す", async () => {
  const db = migrated();
  const rows = Array.from({ length: 10 }, (_, i) => `あるふぁ${i}\tα${i}\t名詞`);
  const source = () => (db.query("SELECT notice FROM sources WHERE slug = 'dmime'").get() as { notice: string }).notice;
  const state = () => db.query("SELECT dirty, (SELECT COUNT(*) FROM word_tags WHERE source_id = 3 AND removed_at IS NULL) AS n FROM tags WHERE slug = '医学'").get();

  const first = await dmime("1.2", rows);
  db.run(first);
  expect(state()).toEqual({ dirty: 1, n: 10 });
  const notice = source();
  expect(notice).toContain("版 1.2（ソース: https://example.com/v1.2 ）");
  expect(notice).toMatch(/変換日: \d{4}-\d{2}-\d{2}）/);
  db.run(first);
  expect(state()).toEqual({ dirty: 1, n: 10 });
  expect(source()).toBe(notice);

  db.run(await dmime("1.3", rows));
  expect(state()).toEqual({ dirty: 2, n: 10 });
  expect(source()).toContain("版 1.3（");

  const broken = await dmime("1.4", rows.slice(0, 1));
  expect(() => db.run(broken)).toThrow("NOT NULL constraint failed: import_guard.ok");
  expect(state()).toEqual({ dirty: 2, n: 10 });
  expect(source()).toContain("版 1.3（");

  await expect(dmime("1.2", rows, "0".repeat(64))).rejects.toThrow();
});

test("子カテゴリの移行は、受け入れた投稿にも子を足し、指摘で外した語は入れない", () => {
  const db = new Database(":memory:");
  const directory = join(root, "migrations");
  const names = readdirSync(directory).filter((file) => file.endsWith(".sql")).sort();
  const run = (name: string) => db.run(readFileSync(join(directory, name), "utf8"));
  for (const name of names.filter((file) => file < "0008")) run(name);
  db.run(`INSERT INTO words (id, reading, surface, pos) VALUES (1, 'かぜしょう', '風邪症', 'noun'), (2, 'はいえん', '肺炎', 'noun')`);
  db.run(`INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT w.id, t.id, 1, '2027-01-01T00:00:00Z' FROM words w, tags t WHERE t.slug = '医学'`);
  db.run(`UPDATE word_tags SET removed_at = '2027-01-01T00:00:00Z', removed_reason = 'report' WHERE word_id = 2`);
  db.run(`INSERT INTO submissions (batch_id, idx, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, via, created_at, word_id) VALUES ('b', 0, 'account', 'かぜしょう', '風邪症', 'noun', '["医学"]', 'x', 'accepted', '', '2027-01-01T00:00:00Z', 1)`);
  run("0008_subcategories.sql");
  expect(db.query("SELECT w.word_id, t.slug FROM word_tags w JOIN tags t ON t.id = w.tag_id WHERE t.parent_id IS NOT NULL AND w.removed_at IS NULL").all()).toEqual([{ word_id: 1, slug: "病名・症状" }]);
  expect(JSON.parse((db.query("SELECT tags FROM submissions").get() as { tags: string }).tags).sort()).toEqual(["医学", "病名・症状"].sort());
});
