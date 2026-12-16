// 投稿（1 語ずつ・ファイル一括・投稿用 URL）、状態の確認と取り下げ、通報。

import { api, type Config, field, h, link, POS_LABELS, posSelect, post, turnstile } from "./dom";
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
export async function submit(view: HTMLElement) {
  const config = await api<Config>("/api/site/config");
  const { words: linked, via } = parseFragment(location.hash, POS_LABELS);
  const drafts: Draft[] = linked.map((word) => ({ ...word, selected: true }));
  let page = 0;

  const list = h("ul", { class: "list" });
  const summary = h("p", { role: "status" });
  const pages = h("div", { class: "row" });
  const notes = h("div");

  const draw = () => {
    const last = Math.max(0, Math.ceil(drafts.length / PAGE) - 1);
    page = Math.min(page, last);
    list.replaceChildren(
      ...drafts.slice(page * PAGE, (page + 1) * PAGE).map((draft) => {
        const box = h("input", { type: "checkbox", checked: draft.selected });
        box.addEventListener("change", () => {
          draft.selected = box.checked;
          count();
        });
        const tags = h("input", { type: "text", value: draft.tags, placeholder: "共通のタグ" });
        tags.setAttribute("aria-label", `${draft.surface} のタグ`);
        tags.addEventListener("input", () => (draft.tags = tags.value));
        return h("li", { class: "word" },
          h("label", {}, box, ` ${draft.surface}（${draft.reading}）`, h("small", {}, ` ${POS_LABELS[draft.pos]}`)),
          tags,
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
  };

  const file = h("input", { type: "file", accept: ".txt,text/plain" });
  file.addEventListener("change", async () => {
    const chosen = file.files?.[0];
    if (!chosen) return;
    try {
      const parsed = await parseFile(chosen);
      let selected = 0;
      drafts.length = 0;
      for (const word of parsed.words) {
        // 私的な語が混ざりやすい人名は、最初は選ばない
        const pick = !PERSONAL.has(word.pos) && selected < config.max_batch;
        if (pick) selected++;
        drafts.push({ ...word, tags: "", selected: pick });
      }
      notes.replaceChildren(
        ...Object.entries(parsed.excluded).map(([reason, n]) => h("p", { class: "help" }, `除いた行: ${reason}（${n}）`)),
        ...(parsed.duplicates ? [h("p", { class: "help" }, `ファイル内の重複: ${parsed.duplicates}`)] : []),
      );
      page = 0;
      draw();
    } catch (error) {
      notes.replaceChildren(h("p", { class: "error" }, (error as Error).message));
    }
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
  const widget = h("div");
  const verify = turnstile(widget, config.turnstile_site_key);
  const message = h("p", { role: "alert", class: "error" });
  const result = h("div");
  const send = h("button", { type: "submit", class: "button primary" }, "投稿する");
  const form = h("form", {
    onsubmit: async (event: Event) => {
      event.preventDefault();
      const shared = splitTags(common.value);
      const words = drafts
        .filter((d) => d.selected)
        .map(({ reading, surface, pos, tags }) => ({ reading, surface, pos, tags: splitTags(tags).length ? splitTags(tags) : shared }));
      const problem = !words.length
        ? "送る語がありません"
        : words.length > config.max_batch
          ? `1 回に送れるのは ${config.max_batch} 語までです`
          : words.some((w) => !w.tags.length)
            ? "タグを 1 つ以上付けてください"
            : !agree.checked
              ? "同意事項を確認してください"
              : !verify.token()
                ? "人の操作の確認が終わるまで待ってください"
                : "";
      message.textContent = problem;
      if (problem) return;
      send.disabled = true;
      try {
        const done = await post<{ batch_id: string; withdraw_token: string; queued: number; rejected: { index: number; code: string }[]; next_check_at: string }>(
          "/api/site/submissions",
          { words, via, terms_version: config.terms_version, turnstile_token: verify.token() },
        );
        drafts.length = 0;
        draw();
        result.replaceChildren(
          h("h2", {}, "受け付けました"),
          h("p", {}, `${done.queued} 語が検査待ちです。次の検査は ${new Date(done.next_check_at).toLocaleDateString("ja-JP")} の予定です。`),
          ...done.rejected.map((r) => h("p", { class: "help" }, `${r.index + 1} 語目は受け付けられません（${r.code}）`)),
          h("p", {}, "取り下げには次の 2 つが要ります。この画面を閉じると鍵は表示できません。"),
          field("受付番号", h("input", { readOnly: true, value: done.batch_id })),
          field("取り下げ用の鍵", h("input", { readOnly: true, value: done.withdraw_token })),
          link("/withdraw", "状態の確認と取り下げ"),
        );
      } catch (error) {
        message.textContent = (error as Error).message;
      }
      verify.reset();
      send.disabled = false;
    },
  },
    field("タグ（全部の語に付ける）", common, "空白か読点で区切って複数指定できます。新しいタグは確認の後に公開されます"),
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

  view.append(
    h("h1", {}, "単語を投稿する"),
    h("p", {}, link("/withdraw", "投稿の確認と取り下げ")),
    h("h2", {}, "ファイルから一括で"),
    field("IME から書き出したファイル", file, "Microsoft IME・Google 日本語入力・ATOK のテキスト。ファイルは送らず、選んだ語だけを送ります"),
    notes,
    // 品詞では私人と芸能人を見分けられないので、選ぶのは利用者にする
    h("button", {
      type: "button",
      class: "button",
      onclick: () => {
        const waiting = drafts.filter((d) => PERSONAL.has(d.pos) && !d.selected);
        if (!waiting.length || !confirm(`人名 ${waiting.length} 語を選びます。公表されている芸名・著名人の名前だけを送れます。知り合いの名前が混ざっていないか確認してください。`)) return;
        let room = config.max_batch - drafts.filter((d) => d.selected).length;
        for (const draft of waiting) if (room-- > 0) draft.selected = true;
        draw();
      },
    }, "人名もまとめて選ぶ"),
    h("h2", {}, "1 語ずつ"),
    add,
    h("h2", {}, "送る語"),
    summary,
    list,
    pages,
    form,
    result,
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
  const run = async (request: () => Promise<Status>) => {
    try {
      const status = await request();
      output.replaceChildren(
        h("ul", {}, status.items.map((i) => h("li", {}, `${i.index + 1} 語目: ${STATUS_LABELS[i.status] ?? i.status}${i.code ? `（${i.code}）` : ""}`))),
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
            if (!token.value || !confirm("この受付の語をすべて取り下げますか？")) return;
            void run(() => post<Status>(`${path()}/withdraw`, {}, { Authorization: `Bearer ${token.value.trim()}` }));
          },
        }, "すべて取り下げる"),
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
  const message = h("p", { role: "alert" });
  view.append(
    h("h1", {}, "語を通報する"),
    h("p", { class: "big" }, word.surface ? `${word.surface}（${word.reading}）` : "この語は非公開です"),
    h("form", {
      onsubmit: async (event: Event) => {
        event.preventDefault();
        if (!verify.token()) {
          message.textContent = "人の操作の確認が終わるまで待ってください";
          return;
        }
        try {
          await post("/api/site/reports", { word_id: id, reason: reason.value, turnstile_token: verify.token() });
          message.textContent = "通報を受け付けました";
          reason.value = "";
        } catch (error) {
          message.textContent = (error as Error).message;
        }
        verify.reset();
      },
    },
      field("理由", reason),
      widget,
      h("button", { type: "submit", class: "button primary" }, "通報する"),
      message,
    ),
  );
}
