import { expect, test } from "bun:test";
import { parseFragment, splitTags } from "../web/src/fragment";

const positions = { noun: "名詞", person: "人名" };
const hash = (value: unknown, extra = "") => `#v=1&data=${Buffer.from(JSON.stringify(value)).toString("base64url")}${extra}`;

test("投稿用 URL の語と via を読む", () => {
  const linked = parseFragment(
    hash({ words: [{ reading: "よみ", surface: "語 👋", pos: "person", tags: ["a", "b"] }, { pos: "toString" }] }, "&via=App"),
    positions,
  );
  expect(linked).toEqual({
    via: "App",
    words: [
      { reading: "よみ", surface: "語 👋", pos: "person", tags: "a b" },
      { reading: "", surface: "", pos: "noun", tags: "" },
    ],
  });
});

test("読めない内容は空にし、語は 100 件まで", () => {
  for (const bad of ["", "#v=2&data=e30", "#v=1", "#v=1&data=%%%", "#v=1&data=e30", hash({ words: [null] })]) {
    expect(parseFragment(bad, positions).words).toEqual([]);
  }
  expect(parseFragment(hash({ words: Array(150).fill({}) }), positions).words).toHaveLength(100);
});

test("タグは空白・読点・コンマで区切る", () => {
  expect(splitTags(" a  b,c、d　e ")).toEqual(["a", "b", "c", "d", "e"]);
  expect(splitTags("  ")).toEqual([]);
});
