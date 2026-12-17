// 投稿用 URL（`#v=1&data=…&via=…`）の読み取り。

export interface Linked {
  /** `tags` は旧形式。カテゴリを選ぶ手掛かりにだけ使う（`pickCategory`）。 */
  words: { reading: string; surface: string; pos: string; category: string; tags: string[] }[];
  via: string;
}

/** 読めない内容は、語が無いものにする。 */
export function parseFragment(hash: string, positions: Record<string, string>): Linked {
  const params = new URLSearchParams(hash.replace(/^#/, ""));
  const data = params.get("data");
  if (params.get("v") !== "1" || !data) return { words: [], via: "" };
  try {
    const bytes = Uint8Array.from(atob(data.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));
    const { words } = JSON.parse(new TextDecoder().decode(bytes));
    return {
      via: params.get("via") ?? "",
      words: words.slice(0, 100).map((word: Record<string, unknown>) => {
        const pos = String(word.pos ?? "noun");
        return {
          reading: String(word.reading ?? ""),
          surface: String(word.surface ?? ""),
          pos: Object.hasOwn(positions, pos) ? pos : "noun",
          category: typeof word.category === "string" ? word.category : "",
          tags: Array.isArray(word.tags) ? word.tags.map(String) : [],
        };
      }),
    };
  } catch {
    return { words: [], via: "" };
  }
}
