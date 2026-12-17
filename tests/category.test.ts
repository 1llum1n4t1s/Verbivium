import { expect, test } from "bun:test";
import { requestName, requestProblem } from "../web/src/category";

test("希望の名前は # を外して NFKC にし、20 文字までの文字・数字・-・_・ー・・ だけにする", () => {
  expect(requestName("　＃ＩＴ用語 ")).toBe("IT用語");
  for (const ok of ["医療系", "#a-b_c・ー", "𠮷".repeat(20)]) expect(requestProblem(ok)).toBeNull();
  for (const bad of ["", " # ", "a b", "a/b", "<b>", "あ".repeat(21), "その他", "OTHER"]) expect(requestProblem(bad)).not.toBeNull();
});
