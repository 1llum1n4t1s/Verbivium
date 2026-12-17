// 投稿（1 語ずつ・ファイル一括・投稿用 URL）、状態の確認と取り下げ、通報。

import { api, type Config, copyToClipboard, explain, field, h, link, POS_LABELS, posSelect, post, reasonText, turnstile } from "./dom";
import { parseFragment, splitTags } from "./fragment";
import { parseFile } from "./parser";

interface Draft {
  reading: string;
  surface: string;
  pos: string;
  /** 空なら、共通のタグを使う。 */
  tags: string;
  selected: boolean;
}

const PAGE = 100;
const PERSONAL = new Set(["person", "surname", "given-name"]);
/** 一覧に出すときの重複の判定。 */
const keyOf = (word: { reading: string; surface: string; pos: string }) => `${word.reading}\u0000${word.surface}\u0000${word.pos}`;
const MISSING_TAGS = "タグがありません。この語だけのタグか、共通のタグを入れてください";
const SHOWN_ISSUES = 5;

export async function submit(view: HTMLElement) {
  const config = await api<Config>("/api/site/config");
  const { words: linked, via } = parseFragment(location.hash, POS_LABELS);
  const drafts: Draft[] = linked.map((word) => ({ ...word, selected: true }));
  let page = 0;
  /** 送る前の検査で見つかった、語ごとの問題。 */
  let issues = new Map<Draft, string>();
  let verify: ReturnType<typeof turnstile> | null = null;

  const list = h("ul", { class: "list" });
  const summary = h("p", { role: "status" });
  const pages = h("div", { class: "row" });
  const notes = h("div");
  const fileStatus = h("p", { role: "status" });
  const empty = h("p", {}, "まだ語がありません。上でファイルを選ぶか、1 語ずつ足してください。");
  const body = h("div");
  const send = h("button", { type: "submit", class: "button primary" }, "0 語を送る");
  const widget = h("div");

  const personal = h(
    "button",
    {
      type: "button",
      class: "button",
      onclick: () => {
        const waiting = drafts.filter((d) => PERSONAL.has(d.pos) && !d.selected);
        if (!waiting.length || !confirm(`人名 ${waiting.length} 語を選びます。公表されている芸名・著名人の名前だけを送れます。知り合いの名前が混ざっていないか確認してください。`)) return;
        let room = config.max_batch - drafts.filter((d) => d.selected).length;
        for (const draft of waiting) if (room-- > 0) draft.selected = true;
        draw();
      },
    },
    "人名もまとめて選ぶ",
  );

  const draw = () => {
    const last = Math.max(0, Math.ceil(drafts.length / PAGE) - 1);
    page = Math.min(page, last);
    body.hidden = !drafts.length;
    empty.hidden = drafts.length > 0;
    // 人の操作の確認は、送る語ができてから置く（隠れた枠では出せないことがあるため）
    if (drafts.length && !verify) verify = turnstile(widget, config.turnstile_site_key);
    list.replaceChildren(
      ...drafts.slice(page * PAGE, (page + 1) * PAGE).map((draft) => {
        const box = h("input", { type: "checkbox", checked: draft.selected });
        box.addEventListener("change", () => {
          draft.selected = box.checked;
          count();
        });
        const tags = h("input", { type: "text", value: draft.tags, placeholder: "この語だけのタグ" });
        tags.setAttribute("aria-label", `${draft.surface} のタグ`);
        const problem = issues.get(draft);
        let note: HTMLElement | null = null;
        if (problem) {
          note = h("p", { class: "error row-note", id: `issue-${crypto.randomUUID()}` }, problem);
          tags.setAttribute("aria-invalid", "true");
          tags.setAttribute("aria-describedby", note.id);
        }
        tags.addEventListener("input", () => {
          draft.tags = tags.value;
          if (note && tags.value.trim()) {
            issues.delete(draft);
            tags.removeAttribute("aria-invalid");
            tags.removeAttribute("aria-describedby");
            note.remove();
            note = null;
          }
        });
        return h("li", { class: "word" },
          h("label", {}, box, ` ${draft.surface}（${draft.reading}）`, h("small", {}, ` ${POS_LABELS[draft.pos]}`)),
          tags,
          note,
        );
      }),
    );
    const turn = (step: number) => () => {
      page += step;
      draw();
    };
    pages.replaceChildren(
      ...(last
        ? [
            h("button", { type: "button", class: "button", disabled: page === 0, onclick: turn(-1) }, "前へ"),
            h("span", {}, `${page + 1} / ${last + 1}`),
            h("button", { type: "button", class: "button", disabled: page === last, onclick: turn(1) }, "次へ"),
          ]
        : []),
    );
    count();
  };
  const count = () => {
    const selected = drafts.filter((d) => d.selected).length;
    summary.textContent = drafts.length ? `${drafts.length} 語のうち ${selected} 語を送ります（1 回 ${config.max_batch} 語まで）` : "";
    send.textContent = `${selected} 語を送る`;
    personal.hidden = !drafts.some((d) => PERSONAL.has(d.pos) && !d.selected);
  };

  const file = h("input", { type: "file", accept: ".txt,text/plain" });
  file.addEventListener("change", async () => {
    const chosen = file.files?.[0];
    if (!chosen) return;
    try {
      const parsed = await parseFile(chosen);
      // 手で足した語は消さず、同じ「読み・単語・品詞」の語は足さない
      const known = new Set(drafts.map(keyOf));
      let selected = drafts.filter((d) => d.selected).length;
      let added = 0;
      let skipped = 0;
      for (const word of parsed.words) {
        if (known.has(keyOf(word))) {
          skipped++;
          continue;
        }
        known.add(keyOf(word));
        // 私的な語が混ざりやすい人名は、最初は選ばない
        const pick = !PERSONAL.has(word.pos) && selected < config.max_batch;
        if (pick) selected++;
        drafts.push({ ...word, tags: "", selected: pick });
        added++;
      }
      fileStatus.textContent = `${added} 語を追加しました${skipped ? `（すでにある ${skipped} 語は足していません）` : ""}`;
      notes.replaceChildren(
        ...Object.entries(parsed.excluded).map(([reason, n]) => h("p", { class: "help" }, `除いた行: ${reasonText(reason)}（${n}）`)),
        ...(parsed.duplicates ? [h("p", { class: "help" }, `ファイル内の重複: ${parsed.duplicates}`)] : []),
      );
      draw();
    } catch (error) {
      fileStatus.textContent = "";
      notes.replaceChildren(h("p", { class: "error" }, reasonText((error as Error).message)));
    }
    file.value = "";
  });

  const reading = h("input", { type: "text", maxLength: 100, autocomplete: "off" });
  const surface = h("input", { type: "text", maxLength: 200, autocomplete: "off" });
  const pos = posSelect();
  const add = h("form", {
    onsubmit: (event: Event) => {
      event.preventDefault();
      if (!reading.value.trim() || !surface.value.trim()) return;
      drafts.push({ reading: reading.value.trim(), surface: surface.value.trim(), pos: pos.value, tags: "", selected: true });
      reading.value = surface.value = "";
      page = Math.ceil(drafts.length / PAGE) - 1;
      draw();
      reading.focus();
    },
  },
    field("読み", reading, "ひらがな、長音（ー）、中黒（・）"),
    field("単語", surface),
    field("品詞", pos),
    h("button", { type: "submit", class: "button" }, "一覧に足す"),
  );

  const common = h("input", { type: "text", maxLength: 200 });
  const agree = h("input", { type: "checkbox", id: "agree" });
  // 検査で見つかった問題の要約。送るたびに作り直し、そこへフォーカスを移す
  const message = h("div", { class: "summary", tabIndex: -1 });
  const result = h("div", { role: "status" });
  const problems = (heading: string, items: string[], more = "") => {
    message.className = "summary error";
    message.replaceChildren(
      h("p", {}, h("strong", {}, heading)),
      h("ul", {}, items.map((text) => h("li", {}, text)), more ? h("li", {}, more) : null),
    );
    message.focus();
  };
  const copyHost = h("div");
  const showResult = (done: { batch_id: string; withdraw_token: string; queued: number; rejected: { index: number; code: string }[]; next_check_at: string }) => {
    const heading = h("h2", { tabIndex: -1 }, "受け付けました");
    const copied = h("p", { role: "status" });
    const copyKey = h(
      "button",
      {
        type: "button",
        class: "button",
        onclick: async () => {
          copied.textContent = (await copyToClipboard(done.withdraw_token, copyHost)) ? "鍵をコピーしました" : "";
        },
      },
      "鍵をコピー",
    );
    result.replaceChildren(
      heading,
      h("p", {}, `${done.queued} 語が検査待ちです。次の検査は ${new Date(done.next_check_at).toLocaleDateString("ja-JP")} の予定です。`),
      ...(done.rejected.length
        ? [h("ul", {}, done.rejected.map((r) => h("li", {}, `${r.index + 1} 語目は受け付けられません: `, explain(r.code))))]
        : []),
      h("div", { class: "warning" }, h("strong", {}, "この鍵は再表示できません。"), " 取り下げには、受付番号とこの鍵が要ります。この画面を閉じる前に、必ず控えてください。"),
      field("受付番号", h("input", { readOnly: true, value: done.batch_id })),
      field("取り下げ用の鍵", h("input", { readOnly: true, value: done.withdraw_token })),
      h("div", { class: "row" }, copyKey, link("/withdraw", "状態の確認と取り下げ")),
      copied,
      copyHost,
    );
    heading.focus();
  };
  const form = h("form", {
    onsubmit: async (event: Event) => {
      event.preventDefault();
      const shared = splitTags(common.value);
      const chosen = drafts.filter((d) => d.selected);
      const general: string[] = [];
      const found = new Map<Draft, string>();
      if (!chosen.length) general.push("送る語がありません");
      else if (chosen.length > config.max_batch) general.push(`1 回に送れるのは ${config.max_batch} 語までです（今は ${chosen.length} 語）`);
      for (const draft of chosen) if (!splitTags(draft.tags).length && !shared.length) found.set(draft, MISSING_TAGS);
      if (!agree.checked) general.push("同意事項を確認してください");
      if (!verify?.token()) general.push("人の操作の確認が終わるまで待ってください");
      issues = found;
      const total = general.length + found.size;
      if (total) {
        const marked = [...found.keys()];
        // 印の付いた最初の語が見える頁へ移る
        if (marked[0]) page = Math.floor(drafts.indexOf(marked[0]) / PAGE);
        draw();
        const lines = marked.slice(0, SHOWN_ISSUES).map((d) => `${d.surface}（${d.reading}）: ${MISSING_TAGS}`);
        problems(
          `${total} 件の問題があります`,
          [...general, ...lines],
          marked.length > SHOWN_ISSUES ? `ほか ${marked.length - SHOWN_ISSUES} 語にもタグがありません。一覧の印を見てください` : "",
        );
        return;
      }
      message.replaceChildren();
      const words = chosen.map(({ reading, surface, pos, tags }) => ({ reading, surface, pos, tags: splitTags(tags).length ? splitTags(tags) : shared }));
      send.disabled = true;
      try {
        const done = await post<{ batch_id: string; withdraw_token: string; queued: number; rejected: { index: number; code: string }[]; next_check_at: string }>(
          "/api/site/submissions",
          { words, via, terms_version: config.terms_version, turnstile_token: verify!.token() },
        );
        drafts.length = 0;
        draw();
        showResult(done);
      } catch (error) {
        problems("送れませんでした", [(error as Error).message]);
      }
      verify!.reset();
      send.disabled = false;
    },
  },
    field("タグ（全部の語に付ける）", common, "語ごとのタグ欄が空の語に付きます。空白か読点で区切って複数指定できます。新しいタグは確認の後に公開されます"),
    h("ul", {},
      h("li", {}, "投稿した語を CC0 1.0 で公開します。撤回できず、配布済みのファイルは戻りません"),
      h("li", {}, "再利用できない辞書から丸写ししていません"),
      h("li", {}, "私人の氏名・住所・電話番号・メールアドレスは含めません（公表されている芸名・著名人の名前は送れます）"),
      h("li", {}, "内容は AI の検査のため外部の AI サービスに送る場合があります"),
    ),
    h("div", { class: "check" }, agree, h("label", { htmlFor: "agree" }, "上の内容に同意します")),
    widget,
    message,
    send,
  );

  // 品詞では私人と芸能人を見分けられないので、人名を選ぶのは利用者にする
  body.append(summary, personal, list, pages, form);
  view.append(
    h("h1", {}, "単語を投稿する"),
    result,
    h("h2", {}, "1. 語を集める"),
    h("h3", {}, "ファイルから"),
    field("IME から書き出したファイル", file, "Microsoft IME・Google 日本語入力・ATOK のテキスト。ファイルは送らず、選んだ語だけを送ります"),
    fileStatus,
    notes,
    h("h3", {}, "1 語ずつ"),
    add,
    h("h2", {}, "2. 確認して送る"),
    empty,
    body,
  );
  draw();
}

const STATUS_LABELS: Record<string, string> = { queued: "検査待ち", accepted: "受け入れ", rejected: "却下", withdrawn: "取り下げ済み" };

export function withdraw(view: HTMLElement) {
  const batch = h("input", { type: "text", required: true, autocomplete: "off" });
  const token = h("input", { type: "password", autocomplete: "off" });
  const output = h("div", { role: "status" });
  const path = () => `/api/v1/submissions/${encodeURIComponent(batch.value.trim())}`;
  type Status = { items: { index: number; status: string; code?: string }[] };
  const ask = (text: string, control: HTMLElement) => {
    output.replaceChildren(h("p", { class: "error" }, text));
    control.focus();
  };
  const run = async (request: () => Promise<Status>) => {
    try {
      const status = await request();
      output.replaceChildren(
        h("ul", {}, status.items.map((i) => h("li", {}, `${i.index + 1} 語目: ${STATUS_LABELS[i.status] ?? i.status}`, i.code ? [" ", explain(i.code)] : null))),
      );
    } catch (error) {
      output.replaceChildren(h("p", { class: "error" }, (error as Error).message));
    }
  };
  view.append(
    h("h1", {}, "投稿の確認と取り下げ"),
    h("form", {
      onsubmit: (event: Event) => {
        event.preventDefault();
        void run(() => api<Status>(path()));
      },
    },
      field("受付番号", batch),
      field("取り下げ用の鍵（取り下げるとき）", token),
      h("div", { class: "row" },
        h("button", { type: "submit", class: "button" }, "状態を見る"),
        h("button", {
          type: "button",
          class: "button danger",
          onclick: () => {
            if (!batch.value.trim()) return ask("受付番号を入れてください", batch);
            if (!token.value.trim()) return ask("取り下げ用の鍵を入れてください", token);
            if (!confirm("この受付の語をすべて取り下げますか？")) return;
            void run(() => post<Status>(`${path()}/withdraw`, {}, { Authorization: `Bearer ${token.value.trim()}` }));
          },
        }, "この受付の語をすべて取り下げる"),
      ),
    ),
    output,
  );
}

export async function report(view: HTMLElement) {
  const id = new URLSearchParams(location.search).get("word") ?? "";
  const config = await api<Config>("/api/site/config");
  const word = await api<{ reading?: string; surface?: string }>(`/api/v1/words/${encodeURIComponent(id)}`);
  const reason = h("textarea", { required: true, maxLength: 500, rows: 4 });
  const widget = h("div");
  const verify = turnstile(widget, config.turnstile_site_key);
  // 成功は通常の表示、失敗は警告の表示にする
  const done = h("p", { role: "status" });
  const failed = h("p", { role: "alert", class: "error" });
  const show = (ok: boolean, text: string) => {
    done.textContent = ok ? text : "";
    failed.textContent = ok ? "" : text;
  };
  view.append(
    h("h1", {}, "語を通報する"),
    h("p", { class: "big" }, word.surface ? `${word.surface}（${word.reading}）` : "この語は非公開です"),
    h("form", {
      onsubmit: async (event: Event) => {
        event.preventDefault();
        if (!verify.token()) {
          show(false, "人の操作の確認が終わるまで待ってください");
          return;
        }
        try {
          await post("/api/site/reports", { word_id: id, reason: reason.value, turnstile_token: verify.token() });
          show(true, "通報を受け付けました");
          reason.value = "";
        } catch (error) {
          show(false, (error as Error).message);
        }
        verify.reset();
      },
    },
      field("理由", reason),
      widget,
      h("button", { type: "submit", class: "button primary" }, "通報する"),
      done,
      failed,
    ),
  );
}
