import { pathName } from "./category";
import { ApiFailure, api, date, field, focusLost, h, link, num, POS_LABELS, reasonText } from "./dom";

export interface Tag {
  slug: string;
  name: string;
  parent: { slug: string; name: string } | null;
  children?: { slug: string; name: string }[];
  description: string;
  latest_version: number | null;
  word_count?: number;
  updated_at?: string;
  groups?: Record<string, { word_count: number }>;
}
export interface Page<T> {
  items: T[];
  next_cursor: string | null;
}
export interface Word {
  id: string;
  reading: string;
  surface: string;
  pos: string;
}
export interface Terms {
  license: { license_ids: string[]; license_urls: string[] };
  sources: { name: string; url: string; attribution: string; notice: string }[];
}
interface Release extends Terms {
  created_at: string;
  files: { format: string; part: number; url: string; word_count: number; excluded: { reason: string; count: number }[] }[];
}

const sizeOf = (words: number) => Math.min(5, Math.floor(Math.log10(Math.max(1, words))));

export const tagPath = (slug: string) => `/tags/${encodeURIComponent(slug)}`;
export const apiTag = (slug: string) => `/api/v1${tagPath(slug)}`;

function pager<T>(
  url: (cursor: string) => string,
  render: (item: T) => Node,
  options: { cloud?: boolean; empty?: () => Node | string } = {},
): HTMLElement {
  const list = h("ul", { class: options.cloud ? "list cloud" : "list" });
  const status = h("div", { role: "status", tabIndex: -1 });
  let cursor = "";
  const more = h("button", { type: "button", class: "button", hidden: true }, "続きを表示");
  const focusable = (row: Element | null | undefined) => row?.querySelector<HTMLElement>("a, button");
  const load = async () => {
    const held = document.activeElement === more;
    let first: HTMLElement | null | undefined;
    more.disabled = true;
    status.replaceChildren(h("p", { class: "loading" }, "読み込み中…"));
    try {
      const page = await api<Page<T>>(url(cursor));
      const added = page.items.map((item) => h("li", {}, render(item)));
      list.append(...added);
      first = focusable(added[0]);
      cursor = page.next_cursor ?? "";
      more.hidden = !page.next_cursor;
      more.textContent = "続きを表示";
      status.replaceChildren(...(list.childElementCount ? [] : [options.empty?.() ?? "まだありません"]));
    } catch (error) {
      status.replaceChildren(h("p", { class: "error" }, `読み込めませんでした。${(error as Error).message}`));
      more.textContent = "もう一度読み込む";
      more.hidden = false;
    }
    more.disabled = false;
    if (held && focusLost(more)) (first ?? (more.hidden ? (focusable(list.lastElementChild) ?? status) : more)).focus();
  };
  more.addEventListener("click", load);
  void load();
  return h("div", {}, list, status, more);
}

interface Brief {
  slug: string;
  name: string;
  word_count?: number;
  updated_at?: string;
}
interface Overview {
  count: number;
  items: (Brief & { child_count: number; children: Brief[] })[];
}

const tagButton = (tag: Brief, prefix = "") =>
  h(
    "a",
    { href: tagPath(tag.slug), class: "button", "data-size": sizeOf(tag.word_count ?? 0) },
    h("span", {}, prefix ? h("span", { class: "prefix" }, prefix) : null, tag.name),
    " ",
    h("span", { class: "count" }, tag.word_count ? [`${num(tag.word_count)} 語`, tag.updated_at ? `更新日 ${date(tag.updated_at)}` : ""].filter(Boolean).join("・") : "準備中"),
  );

function overview(current: () => boolean): HTMLElement {
  const host = h("div");
  const load = async () => {
    host.replaceChildren(h("p", { class: "loading", role: "status" }, "読み込み中…"));
    try {
      const { count, items } = await api<Overview>("/api/site/overview");
      if (!current()) return;
      const side = document.querySelector<HTMLElement>(".side-count")!;
      side.textContent = `公開中の辞書 ${num(count)} 件`;
      side.hidden = false;
      host.replaceChildren(
        items.length
          ? h(
              "ul",
              { class: "list cloud tree" },
              items.map((tag) =>
                h(
                  "li",
                  {},
                  tagButton(tag),
                  tag.children.length
                    ? h(
                        "ul",
                        { class: "nested" },
                        tag.children.map((child) => h("li", {}, tagButton(child))),
                        tag.child_count > tag.children.length
                          ? h("li", {}, link(`${tagPath(tag.slug)}#children`, `${tag.name}のカテゴリ ${num(tag.child_count)} 件をすべて見る`, "button more"))
                          : null,
                      )
                    : null,
                ),
              ),
            )
          : h("div", {}, h("p", {}, "まだ辞書がありません。"), link("/submit", "単語を登録する")),
      );
    } catch (error) {
      if (!current()) return;
      host.replaceChildren(
        h("p", { class: "error", role: "alert" }, `読み込めませんでした。${(error as Error).message}`),
        h("button", { type: "button", class: "button", onclick: load }, "もう一度読み込む"),
      );
    }
  };
  void load();
  return host;
}

const manyChildren = (children: unknown[]) => children.length > 12;

function childList(slug: string, name: string, children: { slug: string; name: string }[]): HTMLElement[] {
  const title = h("h2", { id: "children", tabIndex: -1 }, `${name}に含まれるカテゴリ（${num(children.length)} 件）`);
  if (!manyChildren(children)) return [title, h("div", { class: "row related" }, children.map((child) => link(tagPath(child.slug), child.name, "button small")))];
  const results = h("div");
  const input = h("input", { type: "search", maxLength: 50, autocomplete: "off" });
  const show = () => {
    const query = input.value.trim();
    results.replaceChildren(
      pager<Tag>(
        (cursor) => `/api/v1/tags?sort=words&parent=${encodeURIComponent(slug)}&q=${encodeURIComponent(query)}&limit=12&cursor=${cursor}`,
        (tag) => tagButton(tag),
        { cloud: true, empty: () => `「${query}」に一致するカテゴリは、${name}の中にありません。` },
      ),
    );
  };
  show();
  return [
    title,
    h(
      "search",
      {},
      h(
        "form",
        {
          class: "search-form",
          onsubmit: (event: Event) => {
            event.preventDefault();
            show();
          },
        },
        field(`${name}の中からカテゴリを探す`, input),
        h("button", { type: "submit", class: "button" }, "検索する"),
      ),
    ),
    results,
  ];
}

export function home(view: HTMLElement) {
  const results = h("div");
  let shown = 0;
  const input = h("input", { type: "search", name: "q", maxLength: 50, value: new URLSearchParams(location.search).get("q") ?? "" });
  const keep = (query: string) => history.replaceState(history.state, "", query ? `/?q=${encodeURIComponent(query)}` : "/");
  const show = () => {
    const query = input.value.trim();
    const turn = ++shown;
    all.hidden = !query;
    results.replaceChildren(
      query
        ? pager<Tag>(
            (cursor) => `/api/v1/tags?sort=words&q=${encodeURIComponent(query)}&limit=48&cursor=${cursor}`,
            (tag) => tagButton(tag, tag.parent ? pathName(tag.parent.name, "") : ""),
            {
              cloud: true,
              empty: () =>
                h(
                  "div",
                  {},
                  h("p", {}, `「${query}」に一致するカテゴリはありません。`),
                  h("p", { class: "help" }, "ここで探せるのはカテゴリ（辞書）の名前で、単語では探せません。単語は、辞書を開いて「含まれる語」で探せます。"),
                  h("div", { class: "row" }, link("/submit", "単語を登録する")),
                ),
            },
          )
        : overview(() => turn === shown),
    );
  };
  const all = h(
    "button",
    {
      type: "button",
      class: "button",
      hidden: true,
      onclick: () => {
        input.value = "";
        keep("");
        show();
        input.focus();
      },
    },
    "すべての辞書を表示",
  );
  view.className = "home wide";
  view.append(
    h("h1", {}, "カテゴリから辞書を探す"),
    h(
      "search",
      {},
      h(
        "form",
        {
          class: "search-form",
          onsubmit: (event: Event) => {
            event.preventDefault();
            keep(input.value.trim());
            show();
          },
        },
        field("カテゴリの名前", input),
        h("button", { type: "submit", class: "button primary" }, "検索する"),
        all,
      ),
    ),
    results,
  );
  show();
}

export async function fetchTag(view: HTMLElement, slug: string): Promise<Tag | null> {
  try {
    return await api<Tag>(apiTag(slug));
  } catch (error) {
    if (!(error instanceof ApiFailure) || error.status !== 404) throw error;
    view.append(
      h("h1", { "data-failed": "" }, "この辞書はありません"),
      h("p", {}, `カテゴリ「${slug}」の辞書は、まだないか、公開前です。`),
      h("div", { class: "row" }, link("/", "辞書を探す"), link("/submit", "単語を登録する")),
    );
    return null;
  }
}

const GROUPS: Record<string, { label: string; use: string }> = {
  open: { label: "自由に使える語", use: "再配布や商用利用の制限が少ない語です" },
  "by-sa": { label: "CC BY-SA の語", use: "作った辞書を配るときは、同じ条件（CC BY-SA）で公開します" },
  odbl: { label: "ODbL の語", use: "作った辞書を配るときは、出典を示し、同じ条件（ODbL）で共有します" },
  gpl: { label: "GPL の語", use: "作った辞書を配るときは、同じ条件（GPL 2.0）にし、全文と著作権表示を添えます" },
};
const GROUP_ORDER = Object.keys(GROUPS);
export const groupLabel = (group: string) => GROUPS[group]?.label ?? group;
export const sortedGroups = (groups: Record<string, unknown>) => Object.keys(groups).sort((a, b) => GROUP_ORDER.indexOf(a) - GROUP_ORDER.indexOf(b));

export const LICENSES: Record<string, string> = {
  "CC0-1.0": "CC0 1.0（条件なしで使えます）",
  "JP-POST": "日本郵便の郵便番号データ（日本郵便は著作権を主張していません）",
  "CC-BY-SA-4.0": "CC BY-SA 4.0（出典を示し、配るときは同じ条件にします）",
  "ODbL-1.0": "ODbL 1.0（出典を示し、配るときは同じ条件で共有します）",
  "GPL-2.0-only": "GPL 2.0（配るときは同じ条件にし、全文と著作権表示を添えます。無保証です）",
};

const WORDS_PER_PART = 100_000;
const REASONS: Record<string, string> = {
  reading_too_long: "よみが長い",
  reading_starts_with_long_vowel: "よみが長音で始まる",
};

type Format = "microsoft-ime" | "google" | "atok";
const FORMATS: Record<Format, { label: string; os: string; steps: string[] }> = {
  "microsoft-ime": {
    label: "Microsoft IME",
    os: "Windows 向け",
    steps: [
      "ダウンロードした ZIP を展開します",
      "タスクバーの IME のアイコン（あ・A）を右クリックして「単語の追加」を開き、「ユーザー辞書ツール」を押します",
      "「ツール」→「テキスト ファイルからの登録」で、展開した microsoft-ime.txt を選びます",
    ],
  },
  google: {
    label: "Google 日本語入力",
    os: "Windows・Mac 向け",
    steps: [
      "ダウンロードした ZIP を展開します",
      "辞書ツールを開きます（Windows では、言語バーの「ツール」→「プロパティ」→「辞書」タブ→「ユーザ辞書の編集」）",
      "「管理」→「新規辞書にインポート...」で、展開した google.txt を選びます",
    ],
  },
  atok: {
    label: "ATOK",
    os: "Windows・Mac 向け",
    steps: [
      "ダウンロードした ZIP を展開します",
      "ATOK の辞書ユーティリティを起動し、「ツール」→「ファイルから登録・削除」の「単語一括処理」を開きます",
      "「単語ファイル」に展開した atok.txt を指定して「登録」を押します",
    ],
  },
};

type Device = "windows" | "mac" | "ios" | "android" | "other";

function device(): Device {
  const agent = navigator.userAgent;
  if (/iPhone|iPad|iPod/.test(agent) || (/Macintosh/.test(agent) && navigator.maxTouchPoints > 1)) return "ios";
  if (/Android/.test(agent)) return "android";
  if (/Windows/.test(agent)) return "windows";
  if (/Mac OS X/.test(agent)) return "mac";
  return "other";
}

const order = (on: Device): Format[] => (on === "mac" ? ["google", "atok", "microsoft-ime"] : ["microsoft-ime", "google", "atok"]);

const recommended = (on: Device): Format | null => (on === "windows" ? "microsoft-ime" : on === "mac" ? "google" : null);

function formatButtons(release: Release, on: Device, guides: Map<string, HTMLDetailsElement>, below: Node[] = []): Node[] {
  const parts = (format: string) => release.files.filter((f) => f.format === format && f.word_count > 0).length;
  const status = h("p", { class: "download-status", role: "status" });
  const started = (format: string) => {
    const guide = guides.get(format);
    if (guide) guide.open = true;
    status.textContent = guide ? `ダウンロードを始めました。次は IME への取り込みです。「${guide.querySelector("summary")!.textContent}」を開きました。` : "ダウンロードを始めました。";
  };
  const button = (file: Release["files"][number], kind: string, ...children: (Node | string)[]) =>
    h("a", { href: file.url, class: `button ${kind}`, download: "", onclick: () => started(file.format) }, ...children, parts(file.format) > 1 ? h("span", {}, ` (${file.part}/${parts(file.format)})`) : null);
  const best = recommended(on);
  return [
    h(
      "div",
      { class: "formats" },
      order(on).flatMap((format) =>
        release.files
          .filter((f) => f.format === format && f.word_count > 0)
          .map((file) =>
            button(
              file,
              format === best ? "format primary" : "format",
              h("span", {}, FORMATS[format].label),
              h("span", { class: "os" }, format === best ? `${FORMATS[format].os}・この端末におすすめ` : FORMATS[format].os),
            ),
          ),
      ),
    ),
    status,
    ...below,
    h("div", { class: "row json" }, release.files.filter((f) => f.format === "json").map((file) => button(file, "small", "JSON（プログラム向け）"))),
  ];
}

function releaseNotes(release: Release): (HTMLElement | null)[] {
  const excluded = release.files.flatMap((f) =>
    f.excluded.map((e) => `${FORMATS[f.format as Format]?.label ?? f.format}: ${REASONS[e.reason] ?? reasonText(e.reason)} ${num(e.count)} 語を除いています`),
  );
  const split = release.files.some((f) => f.part > 1);
  return [
    split ? h("p", { class: "help" }, `1 ファイル ${num(WORDS_PER_PART)} 語までの IME の制限で分けています。すべて取り込んでください。`) : null,
    ...[...new Set(excluded)].map((text) => h("p", { class: "help" }, text)),
  ];
}

export const licensePath = (slug: string) => `${tagPath(slug)}/license`;

export const licenseLink = (slug: string): HTMLElement =>
  h(
    "div",
    { class: "license-link" },
    h("p", { class: "help" }, "語のライセンスと出典・著作権の表示は、別のページにまとめています。配るときに必要です。"),
    h("div", { class: "row" }, link(licensePath(slug), "ライセンスと出典を見る", "button small")),
  );

export async function licenses(view: HTMLElement, slug: string, current: () => boolean) {
  const info = await fetchTag(view, slug);
  if (!info || !current()) return;
  if (info.slug !== slug) history.replaceState(history.state, "", licensePath(info.slug));
  const all = info.groups ?? {};
  const groups = sortedGroups(all);
  const terms = await Promise.all(groups.map((group) => api<Terms>(`${apiTag(info.slug)}/words?group=${group}&limit=1`)));
  view.append(
    h("h1", {}, `${info.name} の辞書のライセンスと出典`),
    h("p", {}, "辞書の語は、ライセンスごとに別の ZIP に分けています。ZIP には、出典の一覧（SOURCES.txt）と、条件のあるライセンスの案内（LICENSE.txt）も入っています。"),
    ...(groups.length
      ? groups.flatMap((group, i) => [
          h("h2", {}, `${groupLabel(group)}・${num(all[group]?.word_count ?? 0)} 語`),
          h("p", {}, GROUPS[group]?.use ?? ""),
          ...licenseNotes(terms[i]!),
        ])
      : [h("p", {}, "含まれる語はまだありません。")]),
    h("div", { class: "row" }, link(tagPath(info.slug), "辞書に戻る", "button")),
  );
}

function licenseNotes({ license, sources }: Terms): HTMLElement[] {
  return [
    h(
      "p",
      { class: "help" },
      "ライセンス: ",
      license.license_ids.flatMap((id, i) => [h("a", { href: license.license_urls[i] ?? "" }, LICENSES[id] ?? id), " "]),
    ),
    h("ul", { class: "help" }, sources.map((s) => h("li", {}, "出典: ", h("a", { href: s.url }, s.name), `（${s.attribution}）${s.notice}`))),
  ];
}

function downloadPanel(slug: string, version: number, counts: Record<string, { word_count: number }>, groups: string[], releases: Release[]): HTMLElement {
  const on = device();
  const many = groups.length > 1;
  const name = (group: string) => `${groupLabel(group)}・${num(counts[group]?.word_count ?? 0)} 語`;
  const copyButton = (kind: string) => link(`${tagPath(slug)}/copy`, "1 語ずつコピーして iPhone・iPad に入れる", kind);
  const heading = h("h2", { id: "download-heading", tabIndex: -1 }, "ダウンロード");
  const guides = new Map(
    order(on).filter((format) => releases.some((r) => r.files.some((f) => f.format === format && f.word_count > 0))).map((format) => [
      format,
      h(
        "details",
        { class: "steps", open: format === recommended(on) },
        h("summary", {}, `${FORMATS[format].label} の取り込み手順`),
        h("ol", {}, FORMATS[format].steps.map((step) => h("li", {}, step))),
      ),
    ]),
  );
  const panel = h(
    "aside",
    { class: "download-panel", "data-side": "" },
    heading,
    on === "ios"
      ? [copyButton("button primary wide-button"), h("p", { class: "help" }, "下のファイルは Windows・Mac の IME 向けです。iPhone・iPad では、1 語ずつコピーして入れます。")]
      : null,
    on === "android" ? h("p", { class: "help" }, "下のファイルは Windows・Mac の IME 向けです。Android への取り込みは確かめていません。") : null,
    on === "mac" ? h("p", { class: "help" }, "Mac の標準の日本語入力に取り込むファイルはありません。Google 日本語入力か ATOK に取り込みます。") : null,
    many ? h("h3", {}, name(groups[0]!)) : null,
    formatButtons(releases[0]!, on, guides, [...guides.values()]),
    releaseNotes(releases[0]!),
    groups.slice(1).map((group, i) =>
      h(
        "details",
        { class: "license" },
        h("summary", {}, h("span", { class: "name" }, name(group)), h("span", { class: "use" }, GROUPS[group]?.use ?? "")),
        formatButtons(releases[i + 1]!, on, guides),
        releaseNotes(releases[i + 1]!),
      ),
    ),
    on === "ios" ? null : copyButton("button wide-button"),
    many ? h("p", { class: "help" }, "語はライセンスごとの ZIP に分かれています。すべての語を使うときは、それぞれの ZIP を取り込みます。") : null,
    licenseLink(slug),
    h("p", { class: "help" }, `第 ${version} 版（${date(releases[0]!.created_at)} 作成）`),
  );
  panel.setAttribute("aria-labelledby", heading.id);
  return panel;
}

function wordList(slug: string, counts: Record<string, { word_count: number }>, groups: string[]): HTMLElement[] {
  const filled = groups.filter((group) => (counts[group]?.word_count ?? 0) > 0);
  const title = h("h2", {}, "含まれる語");
  if (!filled.length) return [title, h("p", {}, "含まれる語はまだありません。")];
  const results = h("div");
  const input = h("input", { type: "search", maxLength: 50, autocomplete: "off" });
  let query = "";
  const back = h(
    "button",
    {
      type: "button",
      class: "button",
      hidden: true,
      onclick: () => {
        input.value = "";
        show("");
        input.focus();
      },
    },
    "一覧に戻る",
  );
  const show = (next: string) => {
    query = next;
    back.hidden = !query;
    results.replaceChildren(
      ...filled.flatMap((group) => [
        h("h3", {}, query ? `${groupLabel(group)}の検索結果` : `${groupLabel(group)}（${num(counts[group]?.word_count ?? 0)} 語）`),
        pager<Word>(
          (cursor) => `${apiTag(slug)}/words?group=${group}&q=${encodeURIComponent(query)}&cursor=${cursor}`,
          (word) => {
            const report = link(`/report?word=${word.id}&tag=${encodeURIComponent(slug)}`, "指摘", "button small");
            report.setAttribute("aria-label", `${word.surface} について指摘する`);
            return h("div", { class: "word" }, h("span", { class: "text" }, `${word.surface}（${word.reading}）`, h("small", {}, ` ${POS_LABELS[word.pos] ?? word.pos}`)), report);
          },
          { empty: () => (query ? "当てはまる語はありません。よみか単語の一部で探してください。" : "まだありません") },
        ),
      ]),
    );
  };
  show("");
  const search = h(
    "search",
    {},
    h(
      "form",
      {
        class: "search-form",
        onsubmit: (event: Event) => {
          event.preventDefault();
          show(input.value.trim());
        },
      },
      field("よみか単語で探す", input),
      h("button", { type: "submit", class: "button" }, "検索する"),
      back,
    ),
  );
  return [title, search, results];
}

export async function tag(view: HTMLElement, slug: string, current: () => boolean) {
  const info = await fetchTag(view, slug);
  if (!info || !current()) return;
  if (info.slug !== slug) history.replaceState(history.state, "", tagPath(info.slug));
  view.className = "wide";
  const all = info.groups ?? {};
  const groups = sortedGroups(all);
  const total = groups.reduce((sum, group) => sum + (all[group]?.word_count ?? 0), 0);
  const meta = [`${num(total)} 語`, info.updated_at ? `更新日 ${date(info.updated_at)}` : ""].filter(Boolean).join("・");
  const version = info.latest_version;
  const ready = Boolean(version && groups.length);
  const { parent, children = [] } = info;
  view.append(
    h("h1", {}, `${info.name} の辞書`),
    ...(ready ? [link("#download-heading", "ダウンロードへ移る", "button jump")] : []),
    ...(parent
      ? [
          h("p", {}, `${pathName(parent.name, info.name)}。このカテゴリの語は、${parent.name} の辞書にも入ります。`),
          h("div", { class: "row related" }, link(tagPath(parent.slug), `${parent.name} の辞書を開く`, "button small")),
        ]
      : []),
    ...(info.description ? [h("p", {}, info.description)] : []),
    h("p", { class: "help" }, meta),
    ...(children.length && !manyChildren(children) ? childList(info.slug, info.name, children) : []),
  );
  const many = manyChildren(children) ? childList(info.slug, info.name, children) : [];
  if (!version || !groups.length) {
    view.append(h("p", {}, "配布ファイルはまだありません。語が集まると作ります。"), link("/submit", "単語を登録する"), ...many);
    return;
  }
  const releases = await Promise.all(groups.map((group) => api<Release>(`${apiTag(info.slug)}/releases/${version}?group=${group}`)));
  view.append(downloadPanel(info.slug, version, all, groups, releases), ...many, ...wordList(info.slug, all, groups));
}
