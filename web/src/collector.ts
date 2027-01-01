import { googleButton, startUrl } from "./account";
import { type Category, categoryField, categoryName, type Choice, choiceProblem, OTHER, payloadOf, requestName } from "./category";
import { type Draft, whileSending } from "./drafts";
import { ApiFailure, type Config, date, explain, field, forgetMe, h, link, loadMe, num, PERSONAL, POS_LABELS, posSelect, post, reasonText, surelyRefused, turnstile } from "./dom";
import { ParserUnavailable, parseFile } from "./parser";

export type Kind = "file" | "direct";

export const keyOf = (word: { reading: string; surface: string; pos: string }) => `${word.reading}\u0000${word.surface}\u0000${word.pos}`;

const PAGE = 100;
const SHOWN_ISSUES = 5;
const SHOWN_REFUSED = 50;
const UNDECIDED = "直している語を決定するか、やめてください";

interface Sent {
  batch_id: string;
  queued: number;
  rejected: { index: number; code: string }[];
  next_check_at: string;
}

const EXPORTS = [
  {
    name: "Microsoft IME",
    steps: [
      "タスクバーの IME のアイコン（あ・A）を右クリックして「単語の追加」を開き、「ユーザー辞書ツール」を押します",
      "「ツール」→「一覧の出力」を選びます",
      "保存先を決めて「保存」を押し、できたテキストファイルを上で選びます",
    ],
  },
  {
    name: "Google 日本語入力",
    steps: [
      "辞書ツールを開きます（Windows では、言語バーの「ツール」→「プロパティ」→「辞書」タブ→「ユーザ辞書の編集」）",
      "書き出す辞書を選び、「管理」→「選択した辞書をエクスポート...」を選びます",
      "保存先を決めて保存し、できたテキストファイルを上で選びます",
    ],
  },
  {
    name: "ATOK",
    steps: [
      "ATOK の辞書ユーティリティを起動し、「ツール」→「単語・用例の一覧出力」を選びます",
      "「単語出力」で出力ファイルの名前を決め、「種類」は「登録単語」だけにします",
      "「実行」を押し、できたテキストファイルを上で選びます",
    ],
  },
];

const exportGuides = () => [
  h("p", { class: "help" }, "書き出し方は IME ごとに開いて確かめられます。版によって、画面の名前が違うことがあります。"),
  ...EXPORTS.map(({ name, steps }) => h("details", { class: "steps" }, h("summary", {}, `${name} からの書き出し方`), h("ol", {}, steps.map((step) => h("li", {}, step))))),
];

const fold = (text: string) => text.normalize("NFKC").toLowerCase().replace(/[ァ-ヶ]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0x60));

function wordFields(categories: Category[], initial: Partial<Draft>, categoryLabel: string, required: boolean) {
  const surface = h("input", { type: "text", maxLength: 200, autocomplete: "off", value: initial.surface ?? "" });
  const reading = h("input", { type: "text", maxLength: 100, autocomplete: "off", value: initial.reading ?? "" });
  const pos = posSelect(initial.pos);
  const category = categoryField(categories, initial, categoryLabel, required ? "選んでください" : "まとめて選んだカテゴリを使う");
  const person = h("p", { class: "warning" }, "私人の名前は登録できません。公表されている芸名・著名人の名前だけを登録してください。");
  const warn = () => {
    person.hidden = !PERSONAL.has(pos.value);
  };
  pos.addEventListener("change", warn);
  warn();
  const missing = h("p", { class: "error", role: "alert" });
  const problems = () => {
    const choice = category.value();
    return {
      empty: [surface, reading].filter((input) => !input.value.trim()),
      wrong: required || choice.category ? choiceProblem(categories, choice) : null,
    };
  };
  for (const input of [surface, reading, category.select, category.request]) {
    input.addEventListener("input", () => {
      input.removeAttribute("aria-invalid");
      const { empty, wrong } = problems();
      if (!empty.length && !wrong) missing.textContent = "";
    });
  }
  const check = () => {
    const { empty, wrong } = problems();
    for (const input of empty) input.setAttribute("aria-invalid", "true");
    category.mark(Boolean(wrong));
    const names = empty.map((input) => (input === surface ? "単語" : "よみ")).join("と");
    missing.textContent = [names && `${names}を入力してください`, wrong].filter(Boolean).join("。");
    (empty[0] ?? (wrong ? category.target() : undefined))?.focus();
    return !empty.length && !wrong;
  };
  const value = () => ({ surface: surface.value.trim(), reading: reading.value.trim(), pos: pos.value, ...category.value() });
  const nodes = [
    field("単語", surface),
    field("よみ", reading, "ひらがな、長音（ー）、中黒（・）。カタカナはひらがなに直ります"),
    field("品詞", pos),
    person,
    category.node,
    missing,
  ];
  return { surface, reading, category, check, value, nodes };
}

export interface Options {
  config: Config;
  kind: Kind;
  drafts: Draft[];
  via: string;
  linked: boolean;
  shared: Choice;
  changed: (now?: boolean) => void;
  owner: string;
  inDoubt: (on: boolean) => void;
  unconfirmed: () => void;
}

export function collector({ config, kind, drafts, via, linked, shared, changed, owner, inDoubt, unconfirmed }: Options) {
  const panel = h("div", { class: "panel" });
  let page = 0;
  let sending = false;
  let attempted = false;
  let issues = new Set<Draft>();
  const refused = new Map<Draft, string>();
  let editing: { draft: Draft; row: HTMLElement; fields: ReturnType<typeof wordFields>; note: HTMLElement; dirty: () => boolean } | null = null;
  let verify: ReturnType<typeof turnstile> | null = null;
  const editButtons = new Map<Draft, HTMLButtonElement>();

  const hasCommon = kind === "file" || (linked && drafts.some((d) => !d.category));
  const { categories } = config;
  const common = categoryField(
    categories,
    shared,
    kind === "file" ? "カテゴリ（読み込んだ語の全部に付ける）" : "カテゴリ（カテゴリの無い語に付ける）",
    "選んでください",
    "語ごとに変えるときは、一覧の「直す」で選びます",
  );
  const choiceOf = (draft: Draft): Choice => (draft.category || !hasCommon ? draft : common.value());
  const problemOf = (draft: Draft) => choiceProblem(categories, choiceOf(draft));

  const list = h("ul", { class: "list drafts" });
  const none = h("p", {}, "条件に合う語はありません。絞り込みを変えてください。");
  const summary = h("p", { role: "status" });
  const bulkNote = h("p", { class: "help", role: "status" });
  const storage = h("p", { class: "warning", role: "alert", hidden: true });
  const pagers = [h("div", { class: "row pager" }), h("div", { class: "row pager" })] as const;
  const notes = h("div");
  const fileStatus = h("p", { role: "status" });
  const added = h("p", { role: "status" });
  const empty = h("p", {}, kind === "file" ? "まだ語がありません。上でファイルを選んでください。" : "まだ語がありません。上の欄から 1 語ずつ足してください。");
  const body = h("div");
  const send = h("button", { type: "submit", class: "button primary send" }, "0 語を送る");
  send.setAttribute("form", `send-${kind}`);
  const widget = h("div");
  const agree = h("input", { type: "checkbox", id: `agree-${kind}` });
  const toAgree = h(
    "button",
    {
      type: "button",
      class: "button small",
      onclick: () => {
        agree.scrollIntoView({ block: "center" });
        agree.focus({ preventScroll: true });
      },
    },
    "同意の欄へ",
  );
  const bar = h("div", { class: "action-bar send-bar", hidden: true }, send, toAgree);
  const message = h("div", { class: "summary", tabIndex: -1 });
  const result = h("div", { role: "status" });

  const search = h("input", { type: "search", autocomplete: "off" });
  const only = h(
    "select",
    {},
    [["all", "すべての語"], ["selected", "選んだ語"], ["unselected", "選んでいない語"], ["problem", "問題のある語"]].map(([value, label]) => h("option", { value }, label!)),
  );

  const matches = () => {
    const query = fold(search.value.trim());
    return drafts.filter((d) => {
      if (query && !fold(d.surface).includes(query) && !fold(d.reading).includes(query)) return false;
      if (only.value === "selected") return d.selected;
      if (only.value === "unselected") return !d.selected;
      if (only.value === "problem") return issues.has(d) || refused.has(d);
      return true;
    });
  };
  const showAll = () => {
    search.value = "";
    only.value = "all";
  };

  const selectedCount = () => drafts.reduce((n, d) => n + (d.selected ? 1 : 0), 0);

  const count = (shown: number) => {
    const selected = selectedCount();
    summary.textContent = drafts.length
      ? `${num(drafts.length)} 語のうち ${num(selected)} 語を送ります${shown !== drafts.length ? `（表示の条件に合うのは ${num(shown)} 語）` : ""}`
      : "";
    if (!sending) {
      send.textContent = `${num(selected)} 語を送る`;
      send.disabled = !selected;
    }
    toAgree.hidden = !selected || agree.checked;
    bar.hidden = !drafts.length;
    personal.hidden = !drafts.some((d) => PERSONAL.has(d.pos) && !d.selected);
  };

  const jump = (text: string, go: () => void) => h("button", { type: "button", class: "button small", onclick: go }, text);

  const validate = () => {
    const chosen = drafts.filter((d) => d.selected);
    const found = new Set(chosen.filter(problemOf));
    const general: { text: string; go: () => void }[] = [];
    if (!chosen.length) general.push({ text: "送る語がありません。一覧で送る語を選んでください", go: () => search.focus() });
    else if (chosen.length > config.max_batch)
      general.push({ text: `1 回に送れるのは ${num(config.max_batch)} 語までです（今は ${num(chosen.length)} 語）。選ぶ語を減らしてください`, go: () => search.focus() });
    if (!agree.checked) general.push({ text: "同意事項を読んで、「上の内容に同意します」にチェックを入れてください", go: () => agree.focus() });
    if (editing?.dirty()) general.push({ text: UNDECIDED, go: () => goEditing() });
    if (!verify?.token()) general.push({ text: "人の操作の確認が終わってから、もう一度送ってください", go: () => widget.scrollIntoView({ block: "center" }) });
    return { chosen, found, general };
  };

  const showSummary = (general: { text: string; go: () => void }[]) => {
    const marked = [...issues];
    common.mark(hasCommon && marked.some((d) => !d.category));
    const total = general.length + (marked.length ? 1 : 0);
    message.className = total ? "summary error" : "summary";
    if (!total) return message.replaceChildren();
    message.replaceChildren(
      h("p", {}, h("strong", {}, `直すところが ${total} 件あります`)),
      h(
        "ul",
        {},
        general.map(({ text, go }) => h("li", {}, text, h("div", { class: "row" }, jump("直す場所へ", go)))),
        marked.length
          ? h(
              "li",
              {},
              `${num(marked.length)} 語のカテゴリが決まっていません。${hasCommon ? `全部の語に付ける欄を直してください（${problemOf(marked[0]!)}）` : "語ごとの「直す」で選んでください"}`,
              h(
                "div",
                { class: "row" },
                hasCommon
                  ? jump("全部の語に付ける欄へ", () => common.target().focus())
                  : [
                      ...marked.slice(0, SHOWN_ISSUES).map((draft) => jump(`「${draft.surface}」を直す`, () => fix(draft))),
                      marked.length > SHOWN_ISSUES ? h("span", {}, "ほかの語は、絞り込みの「問題のある語」で見られます") : null,
                    ],
              ),
            )
          : null,
      ),
    );
  };

  const refresh = () => {
    if (!attempted) return;
    const { found, general } = validate();
    const same = found.size === issues.size && [...found].every((d) => issues.has(d));
    issues = found;
    showSummary(general);
    if (!same) draw();
  };

  const touched = () => {
    changed();
    refresh();
  };

  const heading = h("h2", { tabIndex: -1 }, "2. 確認して送る");

  const focusFrom = (at: number) => {
    const rendered = (d: Draft) => editButtons.has(d);
    const near = drafts.slice(at).find(rendered) ?? drafts.slice(0, at).findLast(rendered);
    (near ? editButtons.get(near)! : heading).focus();
  };

  const goEditing = (focus: "surface" | "category" = "surface") => {
    if (!editing) return;
    const { draft, fields } = editing;
    let at = matches().indexOf(draft);
    if (at < 0) {
      clearTimeout(waiting);
      showAll();
      at = drafts.indexOf(draft);
    }
    page = Math.floor(at / PAGE);
    draw();
    (focus === "category" ? fields.category.target() : fields.surface).focus();
  };

  const open = (draft: Draft, focus: "surface" | "category" = "surface") => {
    if (editing?.draft === draft) return goEditing(focus);
    if (editing?.dirty()) {
      editing.note.textContent = UNDECIDED;
      return goEditing();
    }
    const fields = wordFields(categories, draft, "この語のカテゴリ", !hasCommon);
    const initial = JSON.stringify(fields.value());
    const note = h("p", { class: "error", role: "alert" });
    const close = () => {
      editing = null;
      draw();
      refresh();
      const button = editButtons.get(draft);
      if (button) button.focus();
      else focusFrom(drafts.indexOf(draft));
    };
    const form = h(
      "form",
      {
        oninput: () => {
          note.textContent = "";
        },
        onsubmit: (event: Event) => {
          event.preventDefault();
          if (!fields.check()) return;
          Object.assign(draft, fields.value());
          if (refused.delete(draft)) draft.selected = true;
          issues.delete(draft);
          close();
          touched();
        },
      },
      fields.nodes,
      note,
      h("div", { class: "row" }, h("button", { type: "submit", class: "button primary" }, "決定"), h("button", { type: "button", class: "button", onclick: close }, "やめる")),
    );
    editing = { draft, row: h("li", { class: "word editing" }, form), fields, note, dirty: () => JSON.stringify(fields.value()) !== initial };
    draw();
    (focus === "category" ? fields.category.target() : fields.surface).focus();
  };

  const fix = (draft: Draft) => {
    showAll();
    page = Math.floor(drafts.indexOf(draft) / PAGE);
    open(draft, "category");
  };

  const remove = (draft: Draft) => {
    if (!confirm(`「${draft.surface}（${draft.reading}）」を一覧から削除しますか？`)) return;
    const at = drafts.indexOf(draft);
    drafts.splice(at, 1);
    issues.delete(draft);
    refused.delete(draft);
    if (editing?.draft === draft) editing = null;
    draw();
    touched();
    focusFrom(at);
  };

  const row = (draft: Draft): HTMLElement => {
    if (editing?.draft === draft) return editing.row;
    const box = h("input", { type: "checkbox", checked: draft.selected });
    box.addEventListener("change", () => {
      draft.selected = box.checked;
      count(matches().length);
      touched();
    });
    const own = draft.category === OTHER ? `その他（希望: ${requestName(draft.request)}）` : draft.category && categoryName(categories, draft.category);
    const problem = refused.get(draft) ?? (issues.has(draft) && !hasCommon ? problemOf(draft) : null);
    const edit = h("button", { type: "button", class: "button small", onclick: () => open(draft) }, "直す");
    edit.setAttribute("aria-label", `${draft.surface} を直す`);
    editButtons.set(draft, edit);
    const drop = h("button", { type: "button", class: "button small", onclick: () => remove(draft) }, "削除");
    drop.setAttribute("aria-label", `${draft.surface} を削除`);
    return h(
      "li",
      { class: "word" },
      h(
        "label",
        { class: "pick" },
        box,
        h(
          "span",
          {},
          `${draft.surface}（${draft.reading}）`,
          h("small", {}, ` ${POS_LABELS[draft.pos] ?? draft.pos}`),
          own ? h("small", {}, ` ${own}`) : null,
        ),
      ),
      h("span", { class: "row" }, edit, drop),
      problem ? h("p", { class: "error row-note" }, problem) : null,
    );
  };

  const hold = () => {
    for (const button of list.querySelectorAll<HTMLButtonElement | HTMLInputElement | HTMLSelectElement>(".word > .row > button, .editing button[type=submit], .editing input, .editing select")) button.disabled = sending;
  };

  const draw = () => {
    const shown = matches();
    const last = Math.max(0, Math.ceil(shown.length / PAGE) - 1);
    page = Math.max(0, Math.min(page, last));
    body.hidden = !drafts.length;
    empty.hidden = drafts.length > 0;
    if (drafts.length && !verify && !panel.hidden) verify = turnstile(widget, config.turnstile_site_key, () => refresh());
    editButtons.clear();
    list.replaceChildren(...shown.slice(page * PAGE, (page + 1) * PAGE).map(row));
    list.hidden = !shown.length;
    none.hidden = shown.length > 0;
    pagers.forEach((pager, position) => {
      const turn = (step: number) => () => {
        page += step;
        draw();
        const buttons = pager.querySelectorAll("button");
        const same = buttons[step < 0 ? 0 : 1];
        (same && !same.disabled ? same : buttons[step < 0 ? 1 : 0])?.focus({ preventScroll: true });
        if (position === 1) summary.scrollIntoView();
      };
      pager.replaceChildren(
        ...(last
          ? [
              h("button", { type: "button", class: "button small", disabled: page === 0, onclick: turn(-1) }, "前の 100 語"),
              h("span", {}, `${page + 1} / ${last + 1}`),
              h("button", { type: "button", class: "button small", disabled: page === last, onclick: turn(1) }, "次の 100 語"),
            ]
          : []),
      );
      pager.hidden = !last;
    });
    hold();
    count(shown.length);
  };

  const personal = h(
    "button",
    {
      type: "button",
      class: "button small",
      onclick: () => {
        const waiting = drafts.filter((d) => PERSONAL.has(d.pos) && !d.selected);
        if (!waiting.length || !confirm(`人名 ${num(waiting.length)} 語を選びます。公表されている芸名・著名人の名前だけを送れます。知り合いの名前が混ざっていないか確認してください。`)) return;
        let room = config.max_batch - selectedCount();
        for (const draft of waiting) if (room-- > 0) draft.selected = true;
        draw();
        touched();
        if (!personal.hidden) return;
        const box = waiting.map((d) => editButtons.get(d)?.closest("li")?.querySelector("input")).find(Boolean);
        (box ?? heading).focus();
      },
    },
    "人名もまとめて選ぶ",
  );

  const selectShown = () => {
    let room = config.max_batch - selectedCount();
    let names = 0;
    let over = 0;
    for (const draft of matches()) {
      if (draft.selected) continue;
      if (PERSONAL.has(draft.pos)) names++;
      else if (room <= 0) over++;
      else {
        draft.selected = true;
        room--;
      }
    }
    bulkNote.textContent = [
      names ? `人名 ${num(names)} 語は選んでいません。「人名もまとめて選ぶ」で選びます。` : "",
      over ? `1 回に送れるのは ${num(config.max_batch)} 語までのため、${num(over)} 語は選んでいません。` : "",
    ].join("");
    draw();
    touched();
  };
  const clearShown = () => {
    for (const draft of matches()) draft.selected = false;
    bulkNote.textContent = "";
    draw();
    touched();
  };

  let waiting = 0;
  const narrow = () => {
    page = 0;
    draw();
  };
  search.addEventListener("input", () => {
    clearTimeout(waiting);
    waiting = setTimeout(narrow, 200) as unknown as number;
  });
  only.addEventListener("change", narrow);
  common.node.addEventListener("input", touched);
  agree.addEventListener("change", () => {
    count(matches().length);
    refresh();
  });

  const file = h("input", { type: "file", accept: ".txt,text/plain" });
  const read = async (chosen: File) => {
    fileStatus.textContent = "読み込み中…";
    notes.replaceChildren();
    try {
      const parsed = await parseFile(chosen);
      const known = new Set(drafts.map(keyOf));
      let selected = selectedCount();
      let fresh = 0;
      let skipped = 0;
      for (const word of parsed.words) {
        if (known.has(keyOf(word))) {
          skipped++;
          continue;
        }
        known.add(keyOf(word));
        const pick = !PERSONAL.has(word.pos) && selected < config.max_batch;
        if (pick) selected++;
        drafts.push({ ...word, category: "", request: "", selected: pick });
        fresh++;
      }
      fileStatus.textContent = `${num(fresh)} 語を追加しました${skipped ? `（すでにある ${num(skipped)} 語は足していません）` : ""}`;
      notes.replaceChildren(
        ...Object.entries(parsed.excluded).map(([reason, n]) => h("p", { class: "help" }, `除いた行: ${reasonText(reason)}（${num(n)} 行）`)),
        ...(parsed.duplicates ? [h("p", { class: "help" }, `ファイル内の重複: ${num(parsed.duplicates)} 行`)] : []),
      );
      showAll();
      draw();
      touched();
    } catch (error) {
      fileStatus.textContent = "";
      notes.replaceChildren(h("p", { class: "error", role: "alert" }, `ファイルを読み込めませんでした。${reasonText((error as Error).message)}。${error instanceof ParserUnavailable ? "" : "IME の辞書ツールで書き出したテキストファイルを選んでください。"}`));
    }
  };
  file.addEventListener("change", async () => {
    const chosen = file.files?.[0];
    if (!chosen) return;
    await read(chosen);
    file.value = "";
  });
  const zone = h(
    "div",
    {
      class: "drop",
      ondragover: (event: DragEvent) => {
        event.preventDefault();
        zone.classList.add("over");
      },
      ondragleave: () => zone.classList.remove("over"),
      ondrop: (event: DragEvent) => {
        event.preventDefault();
        zone.classList.remove("over");
        const dropped = event.dataTransfer?.files[0];
        if (dropped) void read(dropped);
      },
    },
    field("IME から書き出したファイル", file, "ボタンで選ぶか、ここへドラッグします。Microsoft IME・Google 日本語入力・ATOK のテキストに対応します。ファイルは送らず、選んだ語だけを送ります"),
  );

  const adding = wordFields(categories, {}, "カテゴリ", !hasCommon);
  const add = h(
    "form",
    {
      onsubmit: (event: Event) => {
        event.preventDefault();
        if (!adding.check()) return;
        const word = adding.value();
        drafts.push({ ...word, selected: selectedCount() < config.max_batch });
        adding.surface.value = adding.reading.value = "";
        showAll();
        page = Math.floor((drafts.length - 1) / PAGE);
        draw();
        added.textContent = `「${word.surface}（${word.reading}）」を下の一覧に足しました`;
        adding.surface.focus();
        touched();
      },
    },
    adding.nodes,
    h("button", { type: "submit", class: "button" }, "一覧に足す"),
    added,
  );

  const discard = (gone: Set<Draft>) => {
    let kept = 0;
    for (const draft of drafts) if (!gone.has(draft)) drafts[kept++] = draft;
    drafts.length = kept;
  };

  const leftover = (unchosen: Draft[]) => {
    const note = h("p", { tabIndex: -1 }, `選ばなかった ${num(unchosen.length)} 語は一覧に残っています。`);
    const actions = h(
      "div",
      { class: "row" },
      h(
        "button",
        {
          type: "button",
          class: "button small",
          onclick: () => {
            const targets = new Set(unchosen.filter((d) => !d.selected));
            const gone = new Set(drafts.filter((d) => targets.has(d)));
            if (gone.size && !confirm(`選ばなかった ${num(gone.size)} 語を一覧から消しますか？\n消した語は元に戻せません。IME の辞書と読み込んだファイルは変わりません。`)) return;
            discard(gone);
            if (editing && gone.has(editing.draft)) editing = null;
            page = 0;
            draw();
            changed(true);
            refresh();
            note.textContent = gone.size ? `選ばなかった ${num(gone.size)} 語を一覧から消しました。` : "消す語はありません。";
            actions.remove();
            note.focus();
          },
        },
        "残りを消す",
      ),
    );
    return h("div", {}, note, actions);
  };

  const showResult = (done: Sent, turned: Draft[], unchosen: Draft[]) => {
    const heading = h("h2", { tabIndex: -1 }, "受け付けました");
    result.replaceChildren(
      heading,
      h("p", {}, `${num(done.queued)} 語が検査待ちです。次の検査は ${date(done.next_check_at)} の予定です。`),
      ...(turned.length
        ? [
            h("p", { class: "error" }, `次の ${num(turned.length)} 語は受け付けませんでした。一覧に残しています。「直す」で直すと送り直せます。`),
            h(
              "ul",
              {},
              turned.slice(0, SHOWN_REFUSED).map((draft) => h("li", {}, `「${draft.surface}（${draft.reading}）」: ${refused.get(draft)}`)),
              turned.length > SHOWN_REFUSED ? h("li", {}, `ほか ${num(turned.length - SHOWN_REFUSED)} 語は、一覧の印を見てください`) : null,
            ),
          ]
        : []),
      ...(unchosen.length ? [leftover(unchosen)] : []),
      link("/me", "登録した単語を確認・取り下げる"),
    );
    heading.focus();
  };

  const form = h(
    "form",
    {
      id: `send-${kind}`,
      onsubmit: async (event: Event) => {
        event.preventDefault();
        if (sending) return;
        attempted = true;
        const { chosen, found, general } = validate();
        issues = found;
        if (general.length || found.size) {
          showAll();
          const first = found.values().next().value;
          if (first && !hasCommon) page = Math.floor(drafts.indexOf(first) / PAGE);
          draw();
          showSummary(general);
          message.focus();
          return;
        }
        showSummary([]);
        const unchosen = drafts.filter((d) => !d.selected);
        const words = chosen.map((d) => ({ reading: d.reading, surface: d.surface, pos: d.pos, ...payloadOf(choiceOf(d)) }));
        sending = true;
        send.disabled = true;
        send.textContent = "送信中…";
        hold();
        result.replaceChildren();
        const release = () => {
          verify!.reset();
          sending = false;
          hold();
          count(matches().length);
        };
        await whileSending(async () => {
          let done: Sent;
          let posted = false;
          try {
            forgetMe();
            const now = await loadMe();
            if (now.logged_in && now.user_key !== owner) throw new Error("ログインしている利用者が変わったため、送りませんでした");
            posted = true;
            inDoubt(true);
            done = await post<Sent>("/api/site/submissions", { words, via, terms_version: config.terms_version, turnstile_token: verify!.token() });
          } catch (error) {
            attempted = false;
            if (posted) inDoubt(false);
            if (posted && !surelyRefused(error)) {
              message.className = "";
              message.replaceChildren();
              unconfirmed();
              release();
              return;
            }
            message.className = "summary error";
            message.replaceChildren(
              h("p", {}, h("strong", {}, "送れませんでした")),
              h("p", {}, `${(error as Error).message}。一覧は残っています。`),
            );
            if (error instanceof ApiFailure && error.status === 401) {
              forgetMe();
              message.append(
                h("p", {}, "別のタブでログインしてから、もう一度送ってください。"),
                googleButton("別のタブで Google にログイン", () => void window.open(startUrl("/me"), "_blank", "noopener")),
              );
            }
            release();
            message.focus();
            return;
          }
          attempted = false;
          inDoubt(false);
          const turned = done.rejected.map((r) => ({ draft: chosen[r.index]!, code: r.code }));
          const gone = new Set(chosen);
          refused.clear();
          for (const { draft, code } of turned) {
            gone.delete(draft);
            draft.selected = false;
            refused.set(draft, explain(code));
          }
          discard(gone);
          issues = new Set();
          editing = null;
          page = 0;
          common.set({});
          fileStatus.textContent = added.textContent = bulkNote.textContent = "";
          notes.replaceChildren();
          changed(true);
          release();
          showAll();
          draw();
          if (linked && panel.isConnected) history.replaceState(history.state, "", location.pathname + location.search);
          showResult(done, turned.map(({ draft }) => draft), unchosen);
        }).finally(() => {
          if (sending) release();
        });
      },
    },
    h(
      "ul",
      {},
      h("li", {}, "登録した語を CC0 1.0 で公開します。撤回できず、配布済みのファイルは戻りません"),
      h("li", {}, "「その他」で送る希望の名前も CC0 1.0 で受け付け、カテゴリの名前や別名として公開することがあります"),
      h("li", {}, "再利用できない辞書から丸写ししていません"),
      h("li", {}, "私人の氏名・住所・電話番号・メールアドレスは含めません（公表されている芸名・著名人の名前は送れます）"),
      h("li", {}, "内容は AI の検査のため外部の AI サービスに送る場合があります"),
    ),
    h(
      "div",
      { class: "row" },
      h("a", { href: "/terms", target: "_blank", class: "button small" }, "利用規約（別のタブ）"),
      h("a", { href: "/privacy", target: "_blank", class: "button small" }, "プライバシーポリシー（別のタブ）"),
    ),
    h("div", { class: "check" }, agree, h("label", { htmlFor: agree.id }, "上の内容に同意します")),
    widget,
    config.next_check_at ? h("p", {}, `次の検査は ${date(config.next_check_at)} の予定です。検査を通った語が公開されます。`) : null,
    message,
  );

  body.append(
    storage,
    summary,
    h(
      "div",
      { class: "tools" },
      field("単語かよみで絞り込む", search),
      field("表示する語", only),
    ),
    h(
      "div",
      { class: "row" },
      h("button", { type: "button", class: "button small", onclick: selectShown }, "表示条件の語をすべて選ぶ"),
      h("button", { type: "button", class: "button small", onclick: clearShown }, "表示条件の語をすべて外す"),
      personal,
    ),
    bulkNote,
    pagers[0],
    none,
    list,
    pagers[1],
    form,
  );

  const source =
    kind === "file"
      ? [zone, ...exportGuides(), fileStatus, notes, common.node]
      : [
          linked ? h("p", { class: "warning" }, `投稿用 URL の語を読み込みました（送り元: ${via || "指定なし"}）。内容を確かめてから送ってください。`) : null,
          add,
          hasCommon ? common.node : null,
        ];
  panel.append(
    result,
    h("h2", {}, "1. 語を集める"),
    ...source.filter((node) => node !== null),
    heading,
    empty,
    body,
    bar,
  );
  return {
    panel,
    shown: draw,
    shared: common.value,
    typing: () => Boolean(editing?.dirty() || adding.surface.value.trim() || adding.reading.value.trim()),
    warn: (text: string) => {
      storage.textContent = text;
      storage.hidden = !text;
    },
  };
}
