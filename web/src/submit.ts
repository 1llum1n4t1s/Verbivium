import { loginMessage, loginPanel } from "./account";
import { categoryName, findCategory, ordered, pickCategory, restoreChoice } from "./category";
import { collector, keyOf } from "./collector";
import { changedElsewhere, type Draft, draftEpoch, draftsOf, endingSettled, loadDrafts, saveDrafts, sendingSettled, setGuard, settleEnding } from "./drafts";
import { ApiFailure, api, explain, field, focusLost, forgetMe, h, link, loadConfig, loadMe, num, POS_LABELS, post, statusText, turnstile } from "./dom";
import { parseFragment } from "./fragment";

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

let latestList = 0;

export async function submit(view: HTMLElement, current: () => boolean) {
  let epoch: number;
  let me: Awaited<ReturnType<typeof loadMe>>;
  do {
    await sendingSettled();
    await endingSettled();
    if (!current()) return;
    epoch = draftEpoch();
    forgetMe();
    me = await loadMe();
    if (!current()) return;
  } while (epoch !== draftEpoch());
  const notice = loginMessage();
  restoreHash();
  const { words: linked, via } = parseFragment(location.hash, POS_LABELS);
  const list = ++latestList;
  settleEnding(me.logged_in);
  const saved = me.logged_in ? draftsOf(me.user_key) : loadDrafts();
  epoch = draftEpoch();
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
  const owner = me.user_key;
  const config = await loadConfig();
  if (!current()) return;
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

  let doubtful = Boolean(saved?.unconfirmed);
  const doubt = h(
    "div",
    { class: "summary error", role: "alert", tabIndex: -1, hidden: !doubtful },
    h("p", {}, h("strong", {}, "送った結果を確かめられませんでした")),
    h("p", {}, "登録されている場合があります。送り直す前に、", h("a", { href: "/me", target: "_blank" }, "登録した単語（別のタブ）"), "で確かめてください。一覧は残っています。"),
    h("button", { type: "button", class: "button small", onclick: () => {
      doubtful = false;
      doubt.hidden = true;
      save();
      buttons.find((button) => button.tabIndex === 0)?.focus();
    } }, "確かめました"),
  );
  const unconfirmed = () => {
    doubtful = true;
    doubt.hidden = false;
    save();
    doubt.focus();
  };

  let posting = 0;
  let timer = 0;
  const save = () => {
    clearTimeout(timer);
    if (list !== latestList) return false;
    if (epoch !== draftEpoch() || changedElsewhere()) {
      for (const item of items) item.warn("ほかの画面で下書きが変わったため、ここの一覧は保存できません。画面を読み直してください。");
      return false;
    }
    const [files, typed] = items;
    const ok = saveDrafts({ owner, file, direct, common: { file: files!.shared(), direct: typed!.shared() }, via: source, linked: fromLink, unconfirmed: doubtful || posting > 0 });
    for (const item of items) item.warn(ok ? "" : "一覧が大きすぎて、下書きを保存できません。この画面を移ったり閉じたりすると、一覧は消えます。");
    return ok;
  };
  const inDoubt = (on: boolean) => {
    posting += on ? 1 : -1;
    save();
  };
  const changed = (now = false) => {
    clearTimeout(timer);
    if (now) save();
    else timer = setTimeout(save, 400) as unknown as number;
  };
  const items = [
    { title: "ファイルから", ...collector({ config, kind: "file", drafts: file, via: "", linked: false, shared: restoreChoice(config.categories, saved?.common.file), changed, owner, inDoubt, unconfirmed }) },
    { title: "1 語ずつ", ...collector({ config, kind: "direct", drafts: direct, via: source, linked: fromLink, shared: restoreChoice(config.categories, saved?.common.direct), changed, owner, inDoubt, unconfirmed }) },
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
  view.append(h("h1", {}, "単語を登録する"), ...(notice ? [notice] : []), doubt, bar, ...items.map((item) => item.panel));
  select(linked.length || (!file.length && direct.length) ? 1 : 0);
  for (const item of items) if (item.panel.hidden) item.shown();
  if ((file.length || direct.length) && save() && linked.length) history.replaceState(history.state, "", location.pathname + location.search);
  const question = () => {
    if (!view.isConnected) return null;
    const total = file.length + direct.length;
    const ok = save();
    const typing = items.some((item) => item.typing()) ? "入力途中の内容は残りません。" : "";
    if (!total) return typing && `${typing}この画面を離れますか？`;
    return typing + (ok
      ? `未送信の語が ${num(total)} 語あります。この画面を離れますか？下書きはこのタブに残り、「単語を登録する」に戻ると続きから送れます。`
      : `未送信の語が ${num(total)} 語あります。下書きを保存できないため、離れると一覧は消えます。離れますか？`);
  };
  setGuard(question, () => !view.isConnected || (save() && !items.some((item) => item.typing())));
}

export function withdraw(view: HTMLElement) {
  const batch = h("input", { type: "text", required: true, autocomplete: "off" });
  const token = h("input", { type: "password", autocomplete: "off" });
  const output = h("div", { role: "status" });
  const path = () => `/api/v1/submissions/${encodeURIComponent(batch.value.trim())}`;
  type Status = { items: { index: number; status: string; code?: string; published?: unknown }[] };
  let latest = 0;
  let withdrawing = false;
  const ask = (text: string, control: HTMLElement) => {
    latest++;
    output.replaceChildren(h("p", { class: "error" }, text));
    control.focus();
  };
  const run = async (request: () => Promise<Status>, done = "") => {
    if (withdrawing) return;
    withdrawing = done !== "";
    const id = ++latest;
    output.replaceChildren(h("p", { class: "loading" }, "確認中…"));
    try {
      const status = await request();
      if (id !== latest) return;
      output.replaceChildren(
        h("p", {}, done),
        h("ul", {}, status.items.map((i) => h("li", {}, `${num(i.index + 1)} 語目: ${statusText(i)}${i.code ? `。${explain(i.code)}` : ""}`))),
      );
    } catch (error) {
      if (id !== latest) return;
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
    } finally {
      if (done) withdrawing = false;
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
            if (withdrawing) return;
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
  const order = ordered(config.categories).map((c) => c.slug);
  const rank = (slug: string) => (order.includes(slug) ? order.indexOf(slug) : order.length);
  const tags = (word.tags ?? []).toSorted((a, b) => rank(a) - rank(b));
  const reasons = REASONS.filter((reason) => reason.kind !== "category" || tags.length > 0);
  const choices = reasons.map((reason) => h("input", { type: "radio", name: "reason", value: reason.kind }));
  const categoryChoices = tags.map((slug) => h("input", { type: "radio", name: "category", value: slug }));
  const hinted = query.get("tag") ? findCategory(config.categories, query.get("tag")!)?.slug : undefined;
  const first = categoryChoices.find((input) => input.value === hinted) ?? (categoryChoices.length === 1 ? categoryChoices[0] : undefined);
  if (first) first.checked = true;
  const detail = h("textarea", { maxLength: 480, rows: 4 });
  const widget = h("div");
  const verify = turnstile(widget, config.turnstile_site_key);
  const send = h("button", { type: "submit", class: "button primary" }, "指摘を送る");
  const done = h("div", { role: "status" });
  const failed = h("p", { role: "alert", class: "error" });
  const refuse = (text: string) => {
    failed.textContent = text;
  };
  const reasonError = h("p", { class: "error", id: "report-reason-error" });
  const detailError = h("p", { class: "error", id: "report-detail-error" });
  const categoryError = h("p", { class: "error", id: "report-category-error" });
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
      const held = document.activeElement === send;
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
      if (held && !form.hidden && focusLost(send)) send.focus();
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
