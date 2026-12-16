// タグの一覧・詳細・コピー登録。

import { api, field, h, link, POS_LABELS } from "./dom";

interface Tag {
  slug: string;
  name: string;
  description: string;
  latest_version: number | null;
  groups?: Record<string, { word_count: number }>;
}
interface Page<T> {
  items: T[];
  next_cursor: string | null;
}
interface Word {
  id: string;
  reading: string;
  surface: string;
  pos: string;
}
interface Release {
  license: { license_ids: string[]; license_urls: string[] };
  sources: { name: string; url: string; attribution: string; notice: string }[];
  files: { format: string; part: number; url: string; word_count: number; excluded: { reason: string; count: number }[] }[];
}

const tagPath = (slug: string) => `/tags/${encodeURIComponent(slug)}`;
const apiTag = (slug: string) => `/api/v1${tagPath(slug)}`;

/** 「もっと見る」で続きを読む一覧。 */
function pager<T>(url: (cursor: string) => string, render: (item: T) => Node): HTMLElement {
  const list = h("ul", { class: "list" });
  const status = h("p", { role: "status" });
  let cursor = "";
  const more = h("button", { type: "button", class: "button", hidden: true }, "もっと見る");
  const load = async () => {
    more.disabled = true;
    try {
      const page = await api<Page<T>>(url(cursor));
      list.append(...page.items.map((item) => h("li", {}, render(item))));
      cursor = page.next_cursor ?? "";
      more.hidden = !page.next_cursor;
      status.textContent = list.childElementCount ? "" : "まだありません";
    } catch (error) {
      status.textContent = (error as Error).message;
      more.hidden = false;
    }
    more.disabled = false;
  };
  more.addEventListener("click", load);
  void load();
  return h("div", {}, list, status, more);
}

export function home(view: HTMLElement) {
  const results = h("div");
  const input = h("input", { type: "search", name: "q", maxLength: 50 });
  const show = () => {
    results.replaceChildren(
      pager<Tag>(
        (cursor) => `/api/v1/tags?q=${encodeURIComponent(input.value)}&cursor=${cursor}`,
        (tag) => link(tagPath(tag.slug), `# ${tag.name}`),
      ),
    );
  };
  view.append(
    h("h1", {}, "タグから辞書を探す"),
    h(
      "search",
      {},
      h(
        "form",
        {
          onsubmit: (event: Event) => {
            event.preventDefault();
            show();
          },
        },
        field("タグの名前", input),
        h("button", { type: "submit", class: "button primary" }, "検索する"),
      ),
    ),
    results,
  );
  show();
}

const FORMAT_LABELS: Record<string, string> = {
  "microsoft-ime": "Microsoft IME",
  google: "Google 日本語入力",
  atok: "ATOK",
  json: "JSON",
};
const GROUP_LABELS: Record<string, string> = { open: "自由に使える語", "by-sa": "CC BY-SA の語", odbl: "ODbL の語" };
const REASONS: Record<string, string> = {
  reading_too_long: "読みが長い",
  reading_starts_with_long_vowel: "読みが長音で始まる",
};

async function downloads(slug: string, version: number, group: string): Promise<HTMLElement> {
  const release = await api<Release>(`${apiTag(slug)}/releases/${version}?group=${group}`);
  const excluded = release.files.flatMap((f) =>
    f.excluded.map((e) => `${FORMAT_LABELS[f.format]}: ${REASONS[e.reason] ?? e.reason} ${e.count} 語を除いています`),
  );
  return h(
    "section",
    {},
    h("h2", {}, GROUP_LABELS[group] ?? group),
    h(
      "div",
      { class: "row" },
      release.files.map((file) =>
        h("a", { href: file.url, class: "button", download: "" }, `${FORMAT_LABELS[file.format] ?? file.format}${file.part > 1 ? ` (${file.part})` : ""}`),
      ),
    ),
    [...new Set(excluded)].map((text) => h("p", { class: "help" }, text)),
    h("p", { class: "help" }, "ライセンス: ", release.license.license_ids.map((id, i) => [h("a", { href: release.license.license_urls[i] ?? "" }, id), " "]).flat()),
    h("ul", {}, release.sources.map((s) => h("li", {}, "出典: ", h("a", { href: s.url }, s.name), `（${s.attribution}）${s.notice}`))),
  );
}

export async function tag(view: HTMLElement, slug: string) {
  const info = await api<Tag>(apiTag(slug));
  view.append(h("h1", {}, `# ${info.name}`), h("p", {}, info.description));
  const groups = Object.keys(info.groups ?? {});
  if (!info.latest_version || !groups.length) {
    view.append(h("p", {}, "配布ファイルはまだありません。"));
    return;
  }
  view.append(
    h("p", { class: "help" }, `第 ${info.latest_version} 版。ZIP を展開し、IME の辞書ツールで取り込みます。`),
    h("p", {}, link(`${tagPath(slug)}/copy`, "iPhone: 1 語ずつコピーして登録する")),
  );
  for (const group of groups) view.append(await downloads(slug, info.latest_version, group));
  view.append(
    h("h2", {}, "含まれる語"),
    ...groups.map((group) =>
      pager<Word>(
        (cursor) => `${apiTag(slug)}/words?group=${group}&cursor=${cursor}`,
        (word) =>
          h("div", { class: "word" },
            h("span", {}, `${word.surface}（${word.reading}）`, h("small", {}, ` ${POS_LABELS[word.pos] ?? word.pos}`)),
            link(`/report?word=${word.id}`, "通報", "button small"),
          ),
      ),
    ),
  );
}

function stored(key: string): number {
  try {
    return Number(localStorage.getItem(key)) || 0;
  } catch {
    return 0;
  }
}

export async function copy(view: HTMLElement, slug: string) {
  const info = await api<Tag>(apiTag(slug));
  const group = Object.keys(info.groups ?? {})[0] ?? "open";
  const words: Word[] = [];
  let cursor = "";
  let done = false;
  const key = `copy:${slug}`;
  let index = stored(key);
  const surface = h("p", { class: "big" });
  const reading = h("p", { class: "big" });
  const status = h("p", { role: "status" });
  const fill = async () => {
    while (!done && words.length <= index) {
      const page = await api<Page<Word>>(`${apiTag(slug)}/words?group=${group}&limit=200&cursor=${cursor}`);
      words.push(...page.items);
      cursor = page.next_cursor ?? "";
      done = !page.next_cursor;
    }
  };
  const show = async () => {
    await fill();
    index = Math.max(0, Math.min(index, words.length - 1));
    surface.textContent = words[index]?.surface ?? "";
    reading.textContent = words[index]?.reading ?? "";
    status.textContent = words.length ? `${index + 1} 語目` : "語がありません";
    try {
      localStorage.setItem(key, String(index));
    } catch {}
  };
  const move = (step: number) => () => {
    index += step;
    void show();
  };
  const copyText = (label: string, pick: (word: Word) => string) =>
    h(
      "button",
      {
        type: "button",
        class: "button primary",
        onclick: async () => {
          const word = words[index];
          if (!word) return;
          await navigator.clipboard.writeText(pick(word));
          status.textContent = `${label}をコピーしました`;
        },
      },
      `${label}をコピー`,
    );
  view.append(
    h("h1", {}, `# ${info.name} をコピー登録`),
    h("p", { class: "help" }, "設定 → 一般 → キーボード → ユーザ辞書 を開き、「単語」と「よみ」に貼り付けます。"),
    surface,
    copyText("単語", (w) => w.surface),
    reading,
    copyText("よみ", (w) => w.reading),
    status,
    h("div", { class: "row" },
      h("button", { type: "button", class: "button", onclick: move(-1) }, "前の語"),
      h("button", { type: "button", class: "button", onclick: move(1) }, "次の語"),
    ),
    h("p", {}, link(tagPath(slug), "タグに戻る")),
  );
  await show();
}
