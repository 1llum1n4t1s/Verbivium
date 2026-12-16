// 取込ツールが作る SQL を、実際の表に流して確かめる。先に `cargo build -p verbivium-import --release` が要る。
import { $ } from "bun";
import { Database } from "bun:sqlite";
import { expect, test } from "bun:test";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const tool = join(root, "target/release", process.platform === "win32" ? "verbivium-import.exe" : "verbivium-import");

const line = (town: string, kana: string) =>
  `13101,"100  ","1000000","トウキョウト","チヨダク","${kana}","東京都","千代田区","${town}",0,0,0,0,0,0`;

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
  const db = new Database(":memory:");
  db.run(await Bun.file(join(root, "migrations/0001_init.sql")).text());
  const all = (await Array.fromAsync({ length: 9 }, async (_, i) => i)).map((i) => line(`町${"一二三四五六七八九"[i]}`, `マチ${"アイウエオカキクケ"[i]}`));
  const active = () => db.query("SELECT COUNT(*) AS n FROM word_tags WHERE removed_at IS NULL").get() as { n: number };
  const dirty = () => db.query("SELECT dirty FROM tags WHERE slug = 'place-13'").get() as { dirty: number };

  const first = await sql(all);
  db.run(first);
  expect(active().n).toBe(10);
  expect(dirty().dirty).toBe(1);
  db.run(first);
  expect(active().n).toBe(10);
  expect(dirty().dirty).toBe(1);

  db.run(await sql(all.slice(1)));
  expect(active().n).toBe(9);
  expect(dirty().dirty).toBe(2);
  expect(db.query("SELECT removed_reason AS r FROM word_tags WHERE removed_at IS NOT NULL").get()).toEqual({ r: "source_removed" });

  const broken = await sql(all.slice(0, 1));
  expect(() => db.run(broken)).toThrow();
  expect(active().n).toBe(9);
  expect(dirty().dirty).toBe(2);
  expect(db.query("SELECT ok FROM import_guard").get()).toEqual({ ok: 0 });

  db.run(first);
  expect(active().n).toBe(10);

  // 別の県だけを取り込んでも、前の県は残る
  db.run(await sql([line("町一", "マチア").replace("13101", "27102").replace("東京都", "大阪府")]));
  expect(active().n).toBe(12);
});

test("引数が足りなければ失敗する", async () => {
  expect((await $`${tool}`.nothrow().quiet()).exitCode).toBe(1);
});
