import { expect, test } from "bun:test";
import { listed, requestName, requestProblem } from "../web/src/category";

test("希望の名前は # を外して NFKC にし、20 文字までの文字・数字・-・_・ー・・ だけにする", () => {
  expect(requestName("　＃ＩＴ用語 ")).toBe("IT用語");
  for (const ok of ["医療系", "#a-b_c・ー", "𠮷".repeat(20)]) expect(requestProblem(ok)).toBeNull();
  for (const bad of ["", " # ", "a b", "a/b", "<b>", "あ".repeat(21), "その他", "OTHER"]) expect(requestProblem(bad)).not.toBeNull();
});

test("子が多い親は 1 行にまとめ、名前か別名で絞り込むと出る。選んだものは常に残る", () => {
  const top = (slug: string) => ({ slug, name: slug, parent: null, aliases: [] });
  const titles = Array.from({ length: 300 }, (_, i) => ({ slug: `t${i}`, name: `タイトル${i}`, parent: "ゲーム", aliases: i === 7 ? ["どらくえ"] : [] }));
  const all = [top("ゲーム"), top("医学"), { slug: "薬", name: "薬", parent: "医学", aliases: [] }, ...titles];
  expect(listed(all, "", "").map((c) => c.label)).toEqual(["ゲーム", "ゲーム › ほか 300 件（名前で絞り込むと出ます）", "医学", "医学 › 薬"].sort((a, b) => a.localeCompare(b, "ja")));
  expect(listed(all, "", "t5").map((c) => c.slug)).toContain("t5");
  expect(listed(all, "ドラクエ", "薬").map((c) => c.slug).sort()).toEqual(["t7", "薬"]);
  expect(listed(all, "たいとる299", "").map((c) => c.label)).toEqual(["ゲーム › タイトル299"]);
});
