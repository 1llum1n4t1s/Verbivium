import { apiTag, fetchTag, groupLabel, licenseLink, type Page, sortedGroups, tagPath, type Word } from "./browse";
import { api, copyToClipboard, field, focusLost, h, link, num } from "./dom";

const LIMIT = 200;

function stored(key: string): number {
  try {
    return Number(localStorage.getItem(key)) || 0;
  } catch {
    return 0;
  }
}

export async function copy(view: HTMLElement, slug: string, stillHere: () => boolean) {
  const info = await fetchTag(view, slug);
  if (!info || !stillHere()) return;
  if (info.slug !== slug) history.replaceState(history.state, "", `${tagPath(info.slug)}/copy`);
  const all = info.groups ?? {};
  const groups = sortedGroups(all);
  const group = groups[0];
  const title = h("h1", {}, `${info.name} の辞書を iPhone に入れる`);
  if (!group || !all[group]?.word_count) {
    view.append(title, h("p", {}, "コピーできる語はまだありません。"), link(tagPath(info.slug), "辞書に戻る"));
    return;
  }

  let total = all[group].word_count;
  const cache = new Map<number, Word>();
  const cursors = new Map<number, string>();
  const load = async (position: number): Promise<Word | undefined> => {
    let back = false;
    let at = position;
    while (total > 0) {
      at = Math.max(0, Math.min(at, total - 1));
      const found = cache.get(at);
      if (found) return found;
      const cursor = cursors.get(at);
      const start: number = !cursor && (back || cache.has(at + 1)) ? Math.max(0, at - LIMIT + 1) : at;
      const page: Page<Word> = await api<Page<Word>>(`${apiTag(info.slug)}/words?group=${group}&limit=${LIMIT}&${cursor ? `cursor=${cursor}` : `offset=${start}`}`);
      page.items.forEach((word, i) => cache.set(start + i, word));
      if (page.next_cursor) cursors.set(start + page.items.length, page.next_cursor);
      else total = start + page.items.length;
      back = !page.items.length;
    }
    return undefined;
  };

  const key = `copy:${info.slug}`;
  let queue: Word[] | null = null;
  let queueIndex = 0;
  let index = stored(key) || stored(`copy:${slug}`);
  let current: Word | undefined;
  let latest = 0;
  let moving = -1;

  const surface = h("p", { class: "big" });
  const reading = h("p", { class: "big" });
  const position = h("p", { role: "status" });
  const status = h("p", { role: "status", class: "status-line" });
  const finished = h("p", { role: "status", class: "finished" });
  const manual = h("div");
  const resumed = h("p", { class: "warning", hidden: true });
  const queued = h("div", { class: "warning", hidden: true });

  const here = () => (queue ? queueIndex : index);
  const show = async (list: Word[] | null, target: number, announce = "") => {
    const id = ++latest;
    let word: Word | undefined;
    let at = target;
    try {
      if (list) word = list[(at = Math.max(0, Math.min(at, list.length - 1)))];
      else {
        word = await load(at);
        at = Math.max(0, Math.min(at, total - 1));
      }
    } catch (error) {
      if (id === latest) status.textContent = `語を読み込めませんでした。${(error as Error).message}。もう一度押してください`;
      return false;
    }
    if (id !== latest) return false;
    queue = list;
    queued.hidden = !list;
    if (list) queueIndex = at;
    else index = at;
    current = word;
    const length = list ? list.length : total;
    surface.textContent = word?.surface ?? "";
    reading.textContent = word?.reading ?? "";
    position.textContent = !word ? "語がありません" : list ? `選んだ語の ${num(at + 1)} / ${num(length)} 語目` : `${num(at + 1)} / ${num(length)} 語目`;
    const pressed = document.activeElement;
    first.disabled = previous.disabled = at <= 0;
    next.disabled = advance.disabled = at >= length - 1;
    const end = Boolean(word) && at >= length - 1;
    finished.textContent = !end ? "" : list ?`選んだ ${num(length)} 語をすべて表示し終えました。` : `全 ${num(length)} 語を表示し終えました。`;
    after.hidden = !end;
    restart.disabled = at <= 0;
    if (end && (pressed === next || pressed === advance)) (after.firstElementChild as HTMLElement).focus();
    else if (pressed === previous && previous.disabled) (next.disabled ? wordButton : next).focus({ preventScroll: true });
    status.textContent = announce;
    manual.replaceChildren();
    if (list) return true;
    try {
      localStorage.setItem(key, String(at));
    } catch {}
    return true;
  };

  const go = async (at: number, announce = "") => {
    if (moving === latest) return false;
    const showing = show(queue, at, announce);
    const id = (moving = latest);
    const shown = await showing;
    if (moving === id) moving = -1;
    if (shown) resumed.hidden = true;
    return shown;
  };
  const move = (step: number) => {
    if (step < 0 ? previous.disabled : next.disabled) return;
    void go(here() + (current ? step : 0));
  };

  const rewind = () =>
    void go(0).then((shown) => {
      if (!shown) return;
      position.scrollIntoView({ block: "nearest" });
      wordButton.focus({ preventScroll: true });
    });
  const first = h("button", { type: "button", class: "button", onclick: rewind }, "最初から");
  const restart = h("button", { type: "button", class: "button", onclick: rewind }, "最初から");
  const after = h("div", { class: "row", hidden: true }, link(tagPath(info.slug), "辞書に戻る"), restart);
  const previous = h("button", { type: "button", class: "button", onclick: () => move(-1) }, "前の語");
  const next = h("button", { type: "button", class: "button", onclick: () => move(1) }, "次の語");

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

  const copied = async (label: string, text: string) => {
    const ok = await copyToClipboard(text, manual);
    status.textContent = ok ? `${label}をコピーしました` : `${label}をコピーできませんでした`;
    return ok;
  };
  const copyButton = (label: string, pick: (word: Word) => string, kind = "button") =>
    h(
      "button",
      {
        type: "button",
        class: kind,
        onclick: () => {
          if (current) void copied(label, pick(current));
        },
      },
      `${label}をコピー`,
    );
  let copying = false;
  const advance = h(
    "button",
    {
      type: "button",
      class: "button primary",
      onclick: async () => {
        const word = current;
        if (!word || copying || moving === latest) return;
        copying = true;
        if (await copied("よみ", word.reading)) await go(here() + 1, `よみ「${word.reading}」をコピーして、次の語を表示しました`);
        copying = false;
      },
    },
    "よみをコピーして次の語へ",
  );

  const number = h("input", { type: "number", min: "1", inputMode: "numeric", autocomplete: "off" });
  const numberError = h("p", { class: "error", role: "alert" });
  const jump = h(
    "form",
    {
      class: "search-form",
      noValidate: true,
      onsubmit: (event: Event) => {
        event.preventDefault();
        const n = Number(number.value);
        const all = queue ? queue.length : total;
        if (!Number.isInteger(n) || n < 1 || n > all) {
          numberError.textContent = `1〜${num(all)} の数を入れてください`;
          number.focus();
          return;
        }
        numberError.textContent = "";
        void go(n - 1, `${num(n)} 語目へ移りました`);
      },
    },
    field("何語目へ移るか", number),
    h("button", { type: "submit", class: "button" }, "移動する"),
  );

  const query = h("input", { type: "search", maxLength: 50, autocomplete: "off" });
  const results = h("ul", { class: "list" });
  const found: Word[] = [];
  const picked = new Map<string, Word>();
  let pending: { group: string; cursor: string }[] = [];
  let searched = "";
  const searchStatus = h("p", { role: "status" });
  const start = (words: Word[]) => {
    resumed.hidden = true;
    queued.replaceChildren(
      h("p", {}, `選んだ ${num(words.length)} 語を順に表示しています。`),
      h(
        "button",
        {
          type: "button",
          class: "button",
          onclick: () =>
            void show(null, index, "すべての語に戻りました").then((shown) => {
              if (shown) wordButton.focus({ preventScroll: true });
            }),
        },
        "すべての語に戻る",
      ),
    );
    void show(words, 0).then(() => {
      position.scrollIntoView();
      wordButton.focus({ preventScroll: true });
    });
  };
  const startPicked = h("button", { type: "button", class: "button", onclick: () => start([...picked.values()]) });
  const startFound = h("button", { type: "button", class: "button", onclick: () => start([...found]) });
  const actions = h("div", { class: "row" }, startPicked, startFound);
  const count = () => {
    startPicked.textContent = `選んだ ${num(picked.size)} 語を順に表示する`;
    startPicked.disabled = !picked.size;
    startFound.textContent = `検索結果 ${num(found.length)} 語を順に表示する`;
    startFound.hidden = !found.length;
    actions.hidden = !found.length && !picked.size;
  };
  const more = h("button", { type: "button", class: "button", hidden: true }, "続きを表示");
  const heading = h("h2", { tabIndex: -1 }, "語を探して順に表示する");
  let generation = 0;
  const read = async () => {
    const asked = generation;
    const held = document.activeElement === more;
    let added: HTMLInputElement | undefined;
    more.disabled = true;
    searchStatus.textContent = "探しています…";
    const wanted = searched;
    try {
      const pages = await Promise.all(
        pending.map(async (part) => ({
          group: part.group,
          page: await api<Page<Word>>(`${apiTag(info.slug)}/words?group=${part.group}&limit=50&q=${encodeURIComponent(wanted)}&cursor=${part.cursor}`),
        })),
      );
      if (asked !== generation) return;
      for (const { page } of pages) {
        for (const word of page.items) {
          found.push(word);
          const box = h("input", { type: "checkbox", checked: picked.has(word.id) });
          box.addEventListener("change", () => {
            if (box.checked) picked.set(word.id, word);
            else picked.delete(word.id);
            count();
          });
          added ??= box;
          results.append(h("li", { class: "word" }, h("label", { class: "pick" }, box, h("span", {}, `${word.surface}（${word.reading}）`))));
        }
      }
      pending = pages.flatMap(({ group, page }) => (page.next_cursor ? [{ group, cursor: page.next_cursor }] : []));
      searchStatus.textContent = found.length ? "" : `「${wanted}」に当てはまる語はありません。よみか単語の一部で探してください。`;
    } catch (error) {
      if (asked !== generation) return;
      searchStatus.textContent = `探せませんでした。${(error as Error).message}。もう一度押してください`;
    }
    results.hidden = !found.length;
    more.hidden = !pending.length;
    more.disabled = false;
    count();
    if (held && focusLost(more)) (added ?? (more.hidden ? heading : more)).focus();
  };
  more.addEventListener("click", read);
  const search = h(
    "search",
    {},
    h(
      "form",
      {
        class: "search-form",
        onsubmit: (event: Event) => {
          event.preventDefault();
          searched = query.value.trim();
          found.length = 0;
          results.replaceChildren();
          generation++;
          pending = [];
          more.hidden = true;
          results.hidden = true;
          count();
          if (!searched) {
            searchStatus.textContent = "よみか単語を入れてください";
            query.focus();
            return;
          }
          pending = groups.map((group) => ({ group, cursor: "" }));
          void read();
        },
      },
      field("よみか単語で探す", query),
      h("button", { type: "submit", class: "button" }, "検索する"),
    ),
  );
  results.hidden = true;
  count();

  const wordButton = copyButton("単語", (w) => w.surface, "button primary");
  if (index > 0) resumed.hidden = false;
  view.append(
    title,
    h("p", { class: "help" }, "設定 → 一般 → キーボード → ユーザ辞書 を開き、「単語」と「よみ」に貼り付けます。"),
    ...(groups.length > 1 ? [h("p", { class: "help" }, `順送りするのは「${groupLabel(group)}」です。ほかの語は、下の検索で選べます。`)] : []),
    resumed,
    queued,
    position,
    surface,
    wordButton,
    reading,
    h("div", { class: "row" }, copyButton("よみ", (w) => w.reading), advance),
    status,
    manual,
    h("div", { class: "row" }, previous, next),
    finished,
    after,
    h("details", { class: "steps move" }, h("summary", {}, "移動（最初から・番号を指定）"), h("div", { class: "row" }, first), jump, numberError, h("p", { class: "help" }, "← → キーでも前後へ移れます。")),
    heading,
    search,
    searchStatus,
    results,
    more,
    actions,
    licenseLink(info.slug),
    h("p", {}, link(tagPath(info.slug), "辞書に戻る")),
  );
  if (!(await show(null, index))) resumed.hidden = true;
  if (!resumed.hidden) resumed.textContent = `前回の続き（${num(index + 1)} 語目）から表示しています。「移動」の中の「最初から」で 1 語目に戻れます。`;
}
