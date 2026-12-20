// 投稿（ファイル・1 語ずつ・投稿用 URL）、鍵での状態の確認と取り下げ、指摘。

import { loginMessage, loginPanel } from "./account";
import { categoryName, findCategory, ordered, pickCategory, restoreChoice } from "./category";
import { collector, keyOf } from "./collector";
import { type Draft, draftsOf, loadDrafts, saveDrafts, setGuard } from "./drafts";
import { ApiFailure, api, explain, field, forgetMe, h, link, loadConfig, loadMe, num, POS_LABELS, post, statusText, turnstile } from "./dom";
import { parseFragment } from "./fragment";

/** ログインで画面を離れる間、投稿用 URL の語を置いておく場所。 */
const SAVED_HASH = "verbivium:submit-hash";
const SAVED_FOR = 30 * 60 * 1000;

function keepHash() {
  if (location.hash) sessionStorage.setItem(SAVED_HASH, JSON.stringify({ hash: location.hash, at: Date.now() }));
  else sessionStorage.removeItem(SAVED_HASH);
}

function restoreHash() {
  const saved = sessionStorage.getItem(SAVED_HASH);
  if (!saved || location.hash) return;
  sessionStorage.removeItem(SAVED_HASH);
  const { hash, at } = JSON.parse(saved) as { hash: string; at: number };
  if (Date.now() - at < SAVED_FOR) history.replaceState(history.state, "", location.pathname + location.search + hash);
}

export async function submit(view: HTMLElement) {
  // 別のタブでログインし直した後でも下書きの持ち主を取り違えないように、取り直す
  forgetMe();
  const me = await loadMe();
  const notice = loginMessage();
  restoreHash();
  const { words: linked, via } = parseFragment(location.hash, POS_LABELS);
  const saved = me.logged_in ? draftsOf(me.user_key) : loadDrafts();
  if (!me.logged_in) {
    const waiting = (saved?.file.length ?? 0) + (saved?.direct.length ?? 0);
    view.append(
      h("h1", {}, "単語を登録する"),
      ...(notice ? [notice] : []),
      ...(linked.length ? [h("p", { class: "warning" }, `投稿用 URL の ${linked.length} 語（送り元: ${via || "指定なし"}）は、ログインの後に表示します。`)] : []),
      ...(waiting ? [h("p", { class: "warning" }, `下書きの ${num(waiting)} 語は、ログインの後に表示します。`)] : []),
      loginPanel("/submit", keepHash),
    );
    return;
  }
  const config = await loadConfig();
  const restore = (d: Draft): Draft => ({ reading: d.reading, surface: d.surface, pos: d.pos, selected: d.selected, ...restoreChoice(config.categories, d) });
  const file: Draft[] = saved?.file.map(restore) ?? [];
  const direct: Draft[] = saved?.direct.map(restore) ?? [];
  const known = new Set(direct.map(keyOf));
  for (const { category, tags, ...word } of linked) {
    if (known.has(keyOf(word))) continue;
    known.add(keyOf(word));
    direct.push({ ...word, category: pickCategory(config.categories, category, tags), request: "", selected: true });
  }
  const source = via || saved?.via || "";
  const fromLink = linked.length > 0 || Boolean(saved?.linked && saved.direct.length);

  let timer = 0;
  /** 保存できたら true。 */
  const save = () => {
    clearTimeout(timer);
    const [files, typed] = items;
    const ok = saveDrafts({ owner: me.user_key, file, direct, common: { file: files!.shared(), direct: typed!.shared() }, via: source, linked: fromLink });
    for (const item of items) item.warn(ok ? "" : "一覧が大きすぎて、下書きを保存できません。この画面を移ったり閉じたりすると、一覧は消えます。");
    return ok;
  };
  /** 打っている間はまとめて保存し、`now` ならすぐ保存する。 */
  const changed = (now = false) => {
    clearTimeout(timer);
    if (now) save();
    else timer = setTimeout(save, 400) as unknown as number;
  };
  const items = [
    { title: "ファイルから", ...collector({ config, kind: "file", drafts: file, via: "", linked: false, shared: restoreChoice(config.categories, saved?.common.file), changed }) },
    { title: "1 語ずつ", ...collector({ config, kind: "direct", drafts: direct, via: source, linked: fromLink, shared: restoreChoice(config.categories, saved?.common.direct), changed }) },
  ];
  const buttons = items.map(({ title, panel }, index) => {
    const button = h("button", { type: "button", class: "button", role: "tab", id: `tab-${index}`, onclick: () => select(index) }, title);
    panel.id = `panel-${index}`;
    panel.setAttribute("role", "tabpanel");
    panel.setAttribute("aria-labelledby", button.id);
    button.setAttribute("aria-controls", panel.id);
    return button;
  });
  const select = (chosen: number) => {
    items.forEach((item, index) => {
      const button = buttons[index]!;
      button.setAttribute("aria-selected", String(index === chosen));
      button.tabIndex = index === chosen ? 0 : -1;
      item.panel.hidden = index !== chosen;
    });
    items[chosen]!.shown();
  };
  const bar = h("div", {
    class: "tabs",
    role: "tablist",
    onkeydown: (event: KeyboardEvent) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const next = (buttons.indexOf(event.target as HTMLButtonElement) + 1) % buttons.length;
      select(next);
      buttons[next]!.focus();
    },
  }, buttons);
  bar.setAttribute("aria-label", "語の集め方");
  view.append(h("h1", {}, "単語を登録する"), ...(notice ? [notice] : []), bar, ...items.map((item) => item.panel));
  // 投稿用 URL で開いたときや下書きがあるときは、語が入っている方を出す
  select(linked.length || (!file.length && direct.length) ? 1 : 0);
  // 出さなかったタブの一覧も描いておく
  for (const item of items) if (item.panel.hidden) item.shown();
  if (file.length || direct.length) save();
  setGuard(() => {
    // 別の画面に移った後で読み込みが終わったときは、何も聞かない
    if (!view.isConnected) return null;
    const total = file.length + direct.length;
    const ok = save();
    if (!total) return null;
    return ok
      ? `未送信の語が ${num(total)} 語あります。この画面を離れますか？下書きはこのタブに残り、「単語を登録する」に戻ると続きから送れます。`
      : `未送信の語が ${num(total)} 語あります。下書きを保存できないため、離れると一覧は消えます。離れますか？`;
  });
}

export function withdraw(view: HTMLElement) {
  const batch = h("input", { type: "text", required: true, autocomplete: "off" });
  const token = h("input", { type: "password", autocomplete: "off" });
  const output = h("div", { role: "status" });
  const path = () => `/api/v1/submissions/${encodeURIComponent(batch.value.trim())}`;
  type Status = { items: { index: number; status: string; code?: string; published?: unknown }[] };
  const ask = (text: string, control: HTMLElement) => {
    output.replaceChildren(h("p", { class: "error" }, text));
    control.focus();
  };
  const run = async (request: () => Promise<Status>, done = "") => {
    output.replaceChildren(h("p", { class: "loading" }, "確認中…"));
    try {
      const status = await request();
      output.replaceChildren(
        h("p", {}, done),
        h("ul", {}, status.items.map((i) => h("li", {}, `${num(i.index + 1)} 語目: ${statusText(i)}${i.code ? `。${explain(i.code)}` : ""}`))),
      );
    } catch (error) {
      if (error instanceof ApiFailure && error.status === 404) {
        output.replaceChildren(
          h("p", { class: "error" }, "この受付番号は見つかりませんでした。次を確かめてください。"),
          h(
            "ul",
            {},
            h("li", {}, "受付番号に、抜けや余分な文字がないか（登録の直後に表示した番号です）"),
            h("li", {}, "ログインして登録した語ではないか（その場合は「登録した単語」から取り下げます）"),
          ),
          link("/me", "登録した単語へ"),
        );
      } else if (error instanceof ApiFailure && error.status === 401) {
        ask("取り下げ用の鍵が違います。写し間違いがないか確かめてください", token);
      } else {
        output.replaceChildren(h("p", { class: "error" }, `${(error as Error).message}。時間をおいて、もう一度試してください`));
      }
    }
  };
  view.append(
    h("h1", {}, "ログインなしで登録した語の取り下げ"),
    h("p", {}, "登録の直後に受付番号と取り下げ用の鍵を表示した語は、ここで確認して取り下げます。ログインして登録した語は「登録した単語」にあります。"),
    h("p", {}, link("/me", "登録した単語")),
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
            if (!confirm("この受付の語をすべて取り下げますか？\n取り下げは元に戻せません。配布済みのファイルからは消えません。")) return;
            void run(() => post<Status>(`${path()}/withdraw`, {}, { Authorization: `Bearer ${token.value.trim()}` }), "取り下げました");
          },
        }, "この受付の語をすべて取り下げる"),
      ),
    ),
    output,
  );
}

/** 指摘の理由。`kind` は API の値で、並びは画面の並び。 */
const REASONS = [
  { kind: "reading", label: "よみが違う" },
  { kind: "surface", label: "単語の表記が違う" },
  { kind: "category", label: "カテゴリが違う" },
  { kind: "private", label: "個人情報が含まれている" },
  { kind: "offensive", label: "公開に向かない内容がある" },
  { kind: "other", label: "その他" },
] as const;

export async function report(view: HTMLElement) {
  const query = new URLSearchParams(location.search);
  const id = query.get("word") ?? "";
  let word: { reading?: string; surface?: string; tags?: string[]; removed?: string };
  try {
    word = await api(`/api/v1/words/${encodeURIComponent(id)}`);
  } catch (error) {
    if (!(error instanceof ApiFailure) || error.status !== 404) throw error;
    view.append(h("h1", { "data-failed": "" }, "この語はありません"), h("p", {}, "取り下げや削除で、なくなった可能性があります。"), link("/", "辞書を探す"));
    return;
  }
  const config = await loadConfig();
  const tag = query.get("tag") || word.tags?.[0];
  const name = tag && (findCategory(config.categories, tag)?.name ?? tag);
  const back = () => (tag ? link(`/tags/${encodeURIComponent(tag)}`, `${name} の辞書へ戻る`) : link("/", "辞書を探す"));
  if (word.removed) {
    view.append(h("h1", {}, "語について指摘する"), h("p", {}, "この語は公開していません。"), h("p", {}, back()));
    return;
  }
  // 公開中の正本のカテゴリ（子と親の両方）。無ければ「カテゴリが違う」は選べない
  const order = ordered(config.categories).map((c) => c.slug);
  const rank = (slug: string) => (order.includes(slug) ? order.indexOf(slug) : order.length);
  const tags = [...(word.tags ?? [])].sort((a, b) => rank(a) - rank(b));
  const reasons = REASONS.filter((reason) => reason.kind !== "category" || tags.length > 0);
  const choices = reasons.map((reason) => h("input", { type: "radio", name: "reason", value: reason.kind }));
  const categoryChoices = tags.map((slug) => h("input", { type: "radio", name: "category", value: slug }));
  // `?tag` が語の公開中のカテゴリならそれを、カテゴリが 1 つだけならそれを、最初から選ぶ
  const hinted = query.get("tag") ? findCategory(config.categories, query.get("tag")!)?.slug : undefined;
  const first = categoryChoices.find((input) => input.value === hinted) ?? (categoryChoices.length === 1 ? categoryChoices[0] : undefined);
  if (first) first.checked = true;
  const detail = h("textarea", { maxLength: 480, rows: 4 });
  const widget = h("div");
  const verify = turnstile(widget, config.turnstile_site_key);
  const send = h("button", { type: "submit", class: "button primary" }, "指摘を送る");
  // 成功は通常の表示、失敗は警告の表示にする
  const done = h("div", { role: "status" });
  // 欄の誤りは欄の直下に出し、それ以外の失敗は送信ボタンの前に出す
  const failed = h("p", { role: "alert", class: "error" });
  const refuse = (text: string) => {
    failed.textContent = text;
  };
  const reasonError = h("p", { class: "error", id: "report-reason-error" });
  const detailError = h("p", { class: "error", id: "report-detail-error" });
  const categoryError = h("p", { class: "error", id: "report-category-error" });
  // 「カテゴリが違う」を選んだときだけ、どのカテゴリについてかを尋ねる
  const categorySet = h(
    "fieldset",
    { hidden: true },
    h("legend", {}, "どのカテゴリについての指摘ですか"),
    categoryChoices.map((input) => h("label", { class: "check" }, input, categoryName(config.categories, input.value))),
    categoryError,
  );
  const categoryInvalid = (text: string) => {
    categoryError.textContent = text;
    for (const input of categoryChoices) {
      if (text) input.setAttribute("aria-describedby", categoryError.id);
      else input.removeAttribute("aria-describedby");
    }
  };
  for (const input of categoryChoices) input.addEventListener("change", () => categoryInvalid(""));
  const detailField = field("くわしい内容（「その他」のときは必須）", detail, "個人情報（氏名・住所・電話番号・メールアドレスなど）は書かないでください");
  detail.after(detailError);
  const helpId = detail.getAttribute("aria-describedby")!;
  const reasonInvalid = (text: string) => {
    reasonError.textContent = text;
    for (const input of choices) {
      if (text) input.setAttribute("aria-describedby", reasonError.id);
      else input.removeAttribute("aria-describedby");
    }
  };
  const detailInvalid = (text: string) => {
    detailError.textContent = text;
    if (text) detail.setAttribute("aria-invalid", "true");
    else detail.removeAttribute("aria-invalid");
    detail.setAttribute("aria-describedby", text ? `${detailError.id} ${helpId}` : helpId);
  };
  detail.addEventListener("input", () => detailInvalid(""));
  for (const input of choices)
    input.addEventListener("change", () => {
      reasonInvalid("");
      categorySet.hidden = input.value !== "category" || !input.checked;
      if (input.value !== "category") categoryInvalid("");
      if (input.value !== "other") detailInvalid("");
    });
  const form = h("form", {
    onsubmit: async (event: Event) => {
      event.preventDefault();
      const choice = choices.find((input) => input.checked)?.value;
      const picked = categoryChoices.find((input) => input.checked)?.value;
      const text = detail.value.trim();
      refuse("");
      if (!choice) {
        reasonInvalid("理由を 1 つ選んでください");
        choices[0]!.focus();
        return;
      }
      if (choice === "category" && !picked) {
        categoryInvalid("どのカテゴリについての指摘か選んでください");
        categoryChoices[0]!.focus();
        return;
      }
      if (choice === "other" && !text) {
        detailInvalid("「その他」を選んだときは、くわしい内容を書いてください");
        detail.focus();
        return;
      }
      if (!verify.token()) return refuse("人の操作の確認が終わってから、もう一度押してください");
      send.disabled = true;
      send.textContent = "送信中…";
      try {
        await post("/api/site/reports", {
          word_id: id,
          kind: choice,
          ...(choice === "category" ? { tag: picked } : {}),
          ...(text ? { detail: text } : {}),
          turnstile_token: verify.token(),
        });
        form.hidden = true;
        const heading = h("p", { tabIndex: -1 }, h("strong", {}, "指摘を受け付けました。結果はお知らせしません"));
        done.replaceChildren(heading);
        heading.focus();
      } catch (error) {
        refuse(`${(error as Error).message}。時間をおいて、もう一度試してください`);
        verify.reset();
      }
      send.disabled = false;
      send.textContent = "指摘を送る";
    },
  },
    h("fieldset", {}, h("legend", {}, "理由"), choices.map((input) => h("label", { class: "check" }, input, reasons.find((reason) => reason.kind === input.value)!.label)), reasonError),
    categorySet,
    detailField,
    h("p", { class: "help" }, "指摘は AI が判定し、当たっていれば語を非公開にするか、そのカテゴリから外します。人は確認しません（判断できないものは運営者が見ます）。判定のため、語と「その他」の内容を外部の AI サービスに送ります。"),
    widget,
    failed,
    send,
  );
  view.append(
    h("h1", {}, "語について指摘する"),
    h("p", { class: "big" }, `${word.surface}（${word.reading}）`),
    form,
    done,
    h("p", {}, back()),
  );
}
