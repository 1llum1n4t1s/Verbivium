// ハッシュタグの入力欄に、公開中の候補と「新しいハッシュタグ」の印を添える。

import { ApiFailure, api, h, num } from "./dom";
import { splitTags } from "./fragment";

/** サーバーの `normalize_tag` と同じ形にする（先頭の # を除き、NFKC、小文字）。 */
const normalize = (tag: string) => tag.replace(/^[#＃]+/, "").normalize("NFKC").toLowerCase();
const VALID = /^[\p{Alphabetic}\p{N}\-_ー・]{1,32}$/u;

const known = new Map<string, Promise<boolean>>();

/** 公開中（別名を含む）なら true。確かめられないときも true にして、新規と言い切らない。 */
function exists(slug: string): Promise<boolean> {
  let found = known.get(slug);
  if (!found) {
    found = api(`/api/v1/tags/${encodeURIComponent(slug)}`).then(
      () => true,
      (error) => {
        if (error instanceof ApiFailure && error.status === 404) return false;
        known.delete(slug);
        return true;
      },
    );
    known.set(slug, found);
  }
  return found;
}

export function tagAssist(input: HTMLInputElement): HTMLElement {
  const box = h("div", { class: "tag-assist", role: "status" });
  let timer = 0;
  let latest = 0;
  const update = async () => {
    const id = ++latest;
    const typed = splitTags(input.value);
    // 打ち終えた語（後ろに区切りがある）には、候補を出さない
    const last = /[\s,、]$/.test(input.value) ? "" : normalize(typed.at(-1) ?? "");
    const tags = typed.map(normalize).filter(Boolean);
    const page = last
      ? await api<{ items: { slug: string; name: string; word_count: number }[] }>(`/api/v1/tags?q=${encodeURIComponent(last)}&sort=words&limit=6`).catch(() => null)
      : null;
    const marks = await Promise.all(
      tags.map(async (tag) => {
        if (!VALID.test(tag)) return `「${tag}」は使えません。32 文字までの文字・数字・-・_ にしてください`;
        return (await exists(tag)) ? null : `新しいハッシュタグ「# ${tag}」です。確認の後に公開されます`;
      }),
    );
    if (id !== latest) return;
    const candidates = (page?.items ?? []).filter((item) => !tags.includes(item.slug));
    box.replaceChildren(
      ...(candidates.length
        ? [
            h(
              "div",
              { class: "row" },
              h("span", { class: "help" }, "公開中の候補"),
              candidates.map((item) =>
                h(
                  "button",
                  {
                    type: "button",
                    class: "button small",
                    onclick: () => {
                      input.value = `${[...typed.slice(0, -1), item.slug].join(" ")} `;
                      input.dispatchEvent(new Event("input", { bubbles: true }));
                      input.focus();
                    },
                  },
                  `# ${item.name}（${num(item.word_count)} 語）`,
                ),
              ),
            ),
          ]
        : []),
      ...marks.filter((text) => text !== null).map((text) => h("p", { class: "help" }, text)),
    );
  };
  input.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(() => void update(), 400) as unknown as number;
  });
  return box;
}
