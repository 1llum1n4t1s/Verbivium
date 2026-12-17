// タグの一覧・詳細・コピー登録。

import { api, copyToClipboard, field, h, hash, link, POS_LABELS } from "./dom";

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
function pager<T>(
  url: (cursor: string) => string,
  render: (item: T) => Node,
  options: { inline?: boolean; empty?: () => Node | string } = {},
): HTMLElement {
  const list = h("ul", { class: options.inline ? "list tags" : "list" });
  const status = h("div", { role: "status" });
  let cursor = "";
  const more = h("button", { type: "button", class: "button", hidden: true }, "もっと見る");
  const load = async () => {
    more.disabled = true;
    try {
      const page = await api<Page<T>>(url(cursor));
      list.append(...page.items.map((item) => h("li", {}, render(item))));
      cursor = page.next_cursor ?? "";
      more.hidden = !page.next_cursor;
      status.replaceChildren(...(list.childElementCount ? [] : [options.empty?.() ?? "まだありません"]));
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
    const query = input.value;
    results.replaceChildren(
      pager<Tag>(
        (cursor) => `/api/v1/tags?q=${encodeURIComponent(query)}&cursor=${cursor}`,
        (tag) => h("a", { href: tagPath(tag.slug), class: "button" }, hash(), tag.name),
        {
          inline: true,
          empty: () =>
            h(
              "div",
              {},
              h("p", {}, query ? `『${query}』に一致するタグはありません。` : "まだ辞書がありません。"),
              h("p", { class: "help" }, "語を投稿すると、確認の後にタグとして公開されます。"),
              link("/submit", "投稿する", "button primary"),
            ),
        },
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
// 並べる順は、制限の少ないものが先。
const GROUPS: Record<string, { label: string; use: string }> = {
  open: { label: "自由に使える語", use: "再配布や商用利用の制限が少ない語です" },
  "by-sa": { label: "CC BY-SA の語", use: "作った辞書を配るときは、同じ条件（CC BY-SA）で公開します" },
  odbl: { label: "ODbL の語", use: "作った辞書を配るときは、出典を示し、同じ条件（ODbL）で共有します" },
};
const GROUP_ORDER = Object.keys(GROUPS);
const groupLabel = (group: string) => GROUPS[group]?.label ?? group;
// 1 ファイルの語数の上限。crates/core/src/release.rs の WORDS_PER_PART と同じ値
const WORDS_PER_PART = 100_000;
const REASONS: Record<string, string> = {
  reading_too_long: "読みが長い",
  reading_starts_with_long_vowel: "読みが長音で始まる",
};

function downloads(group: string, count: number, release: Release, recommended: boolean): HTMLElement {
  const excluded = release.files.flatMap((f) =>
    f.excluded.map((e) => `${FORMAT_LABELS[f.format]}: ${REASONS[e.reason] ?? e.reason} ${e.count} 語を除いています`),
  );
  const parts = (format: string) => release.files.filter((f) => f.format === format).length;
  const split = release.files.some((f) => parts(f.format) > 1);
  return h(
    "details",
    { class: "license", open: recommended },
    h(
      "summary",
      {},
      h("span", { class: "name" }, `${groupLabel(group)}${recommended ? "（推奨）" : ""}・${count.toLocaleString("ja-JP")} 語`),
      h("span", { class: "use" }, GROUPS[group]?.use ?? ""),
    ),
    h(
      "div",
      { class: "row" },
      release.files.map((file) => {
        const total = parts(file.format);
        return h("a", { href: file.url, class: "button", download: "" }, `${FORMAT_LABELS[file.format] ?? file.format}${total > 1 ? ` (${file.part}/${total})` : ""}`);
      }),
    ),
    split ? h("p", { class: "help" }, `1 ファイル ${WORDS_PER_PART.toLocaleString("ja-JP")} 語までの IME の制限で分けています。`) : null,
    [...new Set(excluded)].map((text) => h("p", { class: "help" }, text)),
    h("p", { class: "help" }, "ライセンス: ", release.license.license_ids.map((id, i) => [h("a", { href: release.license.license_urls[i] ?? "" }, id), " "]).flat()),
    h("ul", {}, release.sources.map((s) => h("li", {}, "出典: ", h("a", { href: s.url }, s.name), `（${s.attribution}）${s.notice}`))),
  );
}

export async function tag(view: HTMLElement, slug: string) {
  const info = await api<Tag>(apiTag(slug));
  view.append(h("h1", {}, hash(), info.name), h("p", {}, info.description));
  const all = info.groups ?? {};
  const groups = Object.keys(all).sort((a, b) => GROUP_ORDER.indexOf(a) - GROUP_ORDER.indexOf(b));
  const version = info.latest_version;
  if (!version || !groups.length) {
    view.append(h("p", {}, "配布ファイルはまだありません。"));
    return;
  }
  const releases = await Promise.all(groups.map((group) => api<Release>(`${apiTag(slug)}/releases/${version}?group=${group}`)));
  view.append(
    h("p", { class: "help" }, `第 ${version} 版。ZIP を展開し、IME の辞書ツールで取り込みます。`),
    h("p", {}, link(`${tagPath(slug)}/copy`, "iPhone: 1 語ずつコピーして登録する")),
    h("h2", {}, "すべての語（推奨）"),
    h("p", { class: "help" }, "語はライセンスごとの ZIP に分かれています。すべての語を使うときは、上から順にすべて取り込みます。迷うときは先頭の 1 つだけでも使えます。"),
    ...groups.map((group, i) => downloads(group, all[group]?.word_count ?? 0, releases[i]!, i === 0)),
  );
  view.append(h("h2", {}, "含まれる語"));
  const filled = groups.filter((group) => (all[group]?.word_count ?? 0) > 0);
  if (!filled.length) view.append(h("p", {}, "含まれる語はまだありません。"));
  for (const group of filled) {
    view.append(
      h("h3", {}, `${groupLabel(group)}（${(all[group]?.word_count ?? 0).toLocaleString("ja-JP")} 語）`),
      pager<Word>(
        (cursor) => `${apiTag(slug)}/words?group=${group}&cursor=${cursor}`,
        (word) =>
          h("div", { class: "word" },
            h("span", {}, `${word.surface}（${word.reading}）`, h("small", {}, ` ${POS_LABELS[word.pos] ?? word.pos}`)),
            link(`/report?word=${word.id}`, "通報", "button small"),
          ),
      ),
    );
  }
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
  const all = info.groups ?? {};
  const group = Object.keys(all).sort((a, b) => GROUP_ORDER.indexOf(a) - GROUP_ORDER.indexOf(b))[0] ?? "open";
  const words: Word[] = [];
  let cursor = "";
  let done = false;
  const key = `copy:${slug}`;
  let index = stored(key);
  const surface = h("p", { class: "big" });
  const reading = h("p", { class: "big" });
  const position = h("p", { role: "status" });
  const status = h("p", { role: "status" });
  const manual = h("div");
  const fill = async () => {
    while (!done && words.length <= index) {
      const page = await api<Page<Word>>(`${apiTag(slug)}/words?group=${group}&limit=200&cursor=${cursor}`);
      words.push(...page.items);
      cursor = page.next_cursor ?? "";
      done = !page.next_cursor;
    }
  };
  const previous = h("button", { type: "button", class: "button", onclick: () => move(-1) }, "前の語");
  const next = h("button", { type: "button", class: "button", onclick: () => move(1) }, "次の語");
  const show = async () => {
    await fill();
    index = Math.max(0, Math.min(index, words.length - 1));
    const total = Math.max(all[group]?.word_count ?? 0, words.length);
    surface.textContent = words[index]?.surface ?? "";
    reading.textContent = words[index]?.reading ?? "";
    position.textContent = words.length ? `${index + 1} / ${total} 語目` : "語がありません";
    previous.disabled = index <= 0;
    next.disabled = !words.length || (done && index >= words.length - 1) || index >= total - 1;
    status.textContent = "";
    manual.replaceChildren();
    try {
      localStorage.setItem(key, String(index));
    } catch {}
  };
  const move = (step: number) => {
    if (step < 0 ? previous.disabled : next.disabled) return;
    index += step;
    void show();
  };
  // ← → でも移動できる。画面を離れたら外す
  let shown = false;
  const onKey = (event: KeyboardEvent) => {
    if (view.isConnected) shown = true;
    else {
      if (shown) document.removeEventListener("keydown", onKey);
      return;
    }
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if ((event.target as Element).closest("input, textarea, select")) return;
    if (event.key === "ArrowLeft") move(-1);
    else if (event.key === "ArrowRight") move(1);
  };
  document.addEventListener("keydown", onKey);
  const copyText = (label: string, pick: (word: Word) => string) =>
    h(
      "button",
      {
        type: "button",
        class: "button primary",
        onclick: async () => {
          const word = words[index];
          if (!word) return;
          const ok = await copyToClipboard(pick(word), manual);
          status.textContent = ok ? `${label}をコピーしました` : `${label}をコピーできませんでした`;
        },
      },
      `${label}をコピー`,
    );
  view.append(
    h("h1", {}, hash(), `${info.name} をコピー登録`),
    h("p", { class: "help" }, "設定 → 一般 → キーボード → ユーザ辞書 を開き、「単語」と「よみ」に貼り付けます。"),
    position,
    surface,
    copyText("単語", (w) => w.surface),
    reading,
    copyText("よみ", (w) => w.reading),
    status,
    manual,
    h("div", { class: "row" }, previous, next),
    h("p", { class: "help" }, "← → キーでも前後へ移れます。"),
    h("p", {}, link(tagPath(slug), "タグに戻る")),
  );
  await show();
}
