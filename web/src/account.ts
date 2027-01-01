import { type Category, categoryName } from "./category";
import { draftsOf, endDrafts, endingSettled, isEnding, isSending, markEnding, sendingSettled, settleEnding, whileEnding } from "./drafts";
import { ApiFailure, api, date, dateTime, explain, focusLost, forgetMe, h, link, loadConfig, loadMe, type Me, num, POS_LABELS, post, statusText, surelyRefused } from "./dom";

export type ReturnTo = "/submit" | "/me";

export const startUrl = (returnTo: ReturnTo) => `/api/site/auth/google/start?return=${returnTo}`;

export function googleButton(text: string, onclick: () => void) {
  return h("button", { type: "button", class: "button google", onclick }, h("img", { src: "/google-g.svg", alt: "", width: 20, height: 20 }), text);
}

const LOGIN_MESSAGES: Record<string, string> = {
  unavailable: "ログインはまだ使えません。時間をおいて、もう一度試してください",
  expired: "ログインの手続きの時間が切れました。もう一度ログインしてください",
  cancelled: "ログインを取りやめました",
  failed: "ログインできませんでした。もう一度試してください",
};

export function loginMessage(): HTMLElement | null {
  const query = new URLSearchParams(location.search);
  const text = LOGIN_MESSAGES[query.get("login") ?? ""];
  if (!query.has("login")) return null;
  query.delete("login");
  const rest = query.size ? `?${query}` : "";
  history.replaceState(history.state, "", location.pathname + rest + location.hash);
  return text ? h("p", { class: "error", role: "alert" }, text) : null;
}

export function loginPanel(returnTo: ReturnTo, before?: () => void): HTMLElement {
  return h("div", { class: "login" },
    h("ol", {},
      h("li", {}, "Google でログインする"),
      h("li", {}, "IME から書き出したファイルを選ぶか、1 語ずつ入力する"),
      h("li", {}, "カテゴリを選び、同意して送る"),
      h("li", {}, "週 1 回の AI の検査を通った語が公開される"),
    ),
    h("p", {}, "登録した語は CC0 1.0（誰でも条件なしで使える扱い）で公開します。公開した語は撤回できません。"),
    h("p", {}, "登録にはログインが要ります（検索・ダウンロード・指摘には要りません）。Google から受け取って保存するのは利用者 ID だけで、メールアドレス・名前・アイコンは受け取りません。"),
    h("div", { class: "row" },
      googleButton("Google でログイン", () => {
        before?.();
        location.assign(startUrl(returnTo));
      }),
    ),
    h("div", { class: "row" }, link("/terms", "利用規約", "button small"), link("/privacy", "プライバシーポリシー", "button small")),
  );
}

interface Batch {
  batch_id: string;
  created_at: string;
  total: number;
  queued: number;
  accepted: number;
  rejected: number;
  withdrawn: number;
  words: string[];
  tags: string[];
}

interface Item {
  index: number;
  status: string;
  code?: string;
  published?: unknown;
  reading: string;
  surface: string;
  pos: string;
  tags: string[];
  category_request: string | null;
}

const namesOf = (categories: Category[], slugs: string[]) => [...new Set(slugs.map((slug) => categoryName(categories, slug)))].join("・");

const open =(item: Item) => item.status === "queued" || item.status === "accepted";

const BADGES: Record<string, string> = {
  検査待ち: "waiting",
  公開中: "live",
  公開の準備中: "preparing",
  公開しない: "refused",
  取り下げ済み: "gone",
};
const wordOf = (item: Item) => (item.surface ? `${item.surface}（${item.reading}）` : `${num(item.index + 1)} 語目（内容は残っていません）`);

function question(targets: Item[]): string {
  const SHOWN = 10;
  const rest = targets.length > SHOWN ? `\nほか ${num(targets.length - SHOWN)} 語` : "";
  return `次の ${num(targets.length)} 語を取り下げますか？\n${targets.slice(0, SHOWN).map(wordOf).join("\n")}${rest}\n\n取り下げは元に戻せません。配布済みのファイルからは消えません。`;
}

function heading(categories: Category[], batch: Batch): (HTMLElement | null)[] {
  const words = batch.words.length ? `「${batch.words.join("」「")}」${batch.total > batch.words.length ? "ほか" : ""}` : "内容は残っていません";
  const counts = ([["検査待ち", batch.queued], ["公開（準備中を含む）", batch.accepted], ["公開しない", batch.rejected], ["取り下げ済み", batch.withdrawn]] as const)
    .filter(([, n]) => n > 0)
    .map(([label, n]) => `${label} ${num(n)}`)
    .join("・");
  return [
    h("span", { class: "name" }, `${dateTime(batch.created_at)}　${words}`),
    batch.tags.length ? h("span", { class: "use" }, namesOf(categories, batch.tags)) : null,
    h("span", { class: "use" }, `全 ${num(batch.total)} 語: ${counts}`),
  ];
}

function batchPanel(categories: Category[], batch: Batch, failed: (error: unknown, host: HTMLElement) => void) {
  const summary = h("summary", {});
  const showHeading = () => summary.replaceChildren(...heading(categories, batch).filter((node) => node !== null));
  showHeading();
  const body = h("div");
  const path = `/api/site/me/submissions/${encodeURIComponent(batch.batch_id)}`;

  let withdrawing = false;
  const PAGE = 500;
  const draw = (items: Item[]) => {
    const tally = (status: string) => items.filter((item) => item.status === status).length;
    Object.assign(batch, { queued: tally("queued"), accepted: tally("accepted"), rejected: tally("rejected"), withdrawn: tally("withdrawn") });
    batch.words = items.filter((item) => item.surface).slice(0, 3).map((item) => item.surface);
    showHeading();
    const chosen = new Set<number>();
    let shown = PAGE;
    const only = h("select", {}, ["", ...Object.keys(BADGES)].map((value) => h("option", { value }, value || "すべての状態")));
    const visible = () => (only.value ? items.filter((item) => statusText(item) === only.value) : items);
    const list = h("ul", { class: "list" });
    const none = h("p", {}, "この状態の語はありません。");
    const message = h("p", { role: "status" });
    const picked = h("button", {
      type: "button",
      class: "button",
      onclick: () => {
        const targets = items.filter((item) => chosen.has(item.index));
        if (!targets.length) {
          message.textContent = "取り下げる語を選んでください";
          return;
        }
        void withdraw(targets.map((item) => item.index), question(targets));
      },
    });
    const count = () => {
      picked.textContent = `選んだ ${num(chosen.size)} 語を取り下げる`;
    };
    const withdraw = async (indexes: number[] | undefined, text: string) => {
      if (withdrawing || !confirm(text)) return;
      withdrawing = true;
      message.textContent = "取り下げています…";
      try {
        const done = await post<{ items: Item[] }>(`${path}/withdraw`, indexes ? { items: indexes } : {});
        draw(done.items);
        body.prepend(h("p", { role: "status" }, "取り下げました"));
        summary.focus();
      } catch (error) {
        failed(error, message);
      } finally {
        withdrawing = false;
      }
    };
    const row = (item: Item) => {
      const box = h("input", { type: "checkbox", disabled: !open(item), checked: chosen.has(item.index) });
      box.addEventListener("change", () => {
        if (box.checked) chosen.add(item.index);
        else chosen.delete(item.index);
        message.textContent = "";
        count();
      });
      return h("li", { class: "word" },
        h("label", { class: "pick" }, box, h("span", {}, wordOf(item), h("small", {}, ` ${[POS_LABELS[item.pos], namesOf(categories, item.tags)].join(" ")}`))),
        h("span", { class: `badge ${BADGES[statusText(item)] ?? ""}` }, statusText(item)),
        item.category_request && !item.tags.length
          ? h("p", { class: "help row-note" }, item.status === "queued" ? `カテゴリ決定待ち（希望: ${item.category_request}）` : `希望したカテゴリ: ${item.category_request}`)
          : null,
        item.code ? h("p", { class: "help row-note" }, explain(item.code)) : null,
      );
    };
    const more = h("button", {
      type: "button",
      class: "button",
      onclick: () => {
        const added = visible().slice(shown, shown + PAGE).map(row);
        list.append(...added);
        shown += PAGE;
        more.hidden = shown >= visible().length;
        (added.map((entry) => entry.querySelector<HTMLInputElement>("input:enabled")).find(Boolean) ?? summary).focus();
      },
    }, "続きを表示");
    const render = () => {
      const rows = visible();
      list.replaceChildren(...rows.slice(0, shown).map(row));
      list.hidden = !rows.length;
      none.hidden = rows.length > 0;
      more.hidden = shown >= rows.length;
      count();
    };
    only.addEventListener("change", () => {
      shown = PAGE;
      render();
    });
    const remaining = items.filter(open);
    body.replaceChildren(
      h("div", { class: "field" }, h("label", {}, "状態で絞り込む", only)),
      ...(remaining.length
        ? [h("div", { class: "row" },
            h("button", {
              type: "button",
              class: "button small",
              onclick: () => {
                for (const item of visible().filter(open)) chosen.add(item.index);
                render();
              },
            }, "表示中の語をすべて選ぶ"),
            h("button", {
              type: "button",
              class: "button small",
              onclick: () => {
                chosen.clear();
                render();
              },
            }, "選択をすべて外す"),
          )]
        : []),
      none,
      list,
      more,
      ...(remaining.length
        ? [
            h("div", { class: "action-bar pick-bar" },
              h("p", { class: "help" }, `${dateTime(batch.created_at)}${batch.words.length ? `「${batch.words[0]}」${batch.total > 1 ? "ほか" : ""}` : ""}の受付`),
              picked,
              message,
            ),
            h("div", { class: "row" },
              h("button", { type: "button", class: "button danger", onclick: () => void withdraw(undefined, question(remaining)) }, "この受付をすべて取り下げる"),
            ),
          ]
        : [message]),
    );
    render();
  };

  const load = async () => {
    body.replaceChildren(h("p", { class: "loading", role: "status" }, "読み込み中…"));
    try {
      draw((await api<{ items: Item[] }>(path)).items);
    } catch (error) {
      loaded = false;
      failed(error, body);
    }
  };
  const details = h("details", { class: "batch" }, summary, body);
  let loaded = false;
  details.addEventListener("toggle", () => {
    if (!details.open || loaded) return;
    loaded = true;
    void load();
  });
  return details;
}

interface Listing {
  items: Batch[];
  next: string | null;
}

const listing = (before?: string) => api<Listing>(`/api/site/me/submissions${before ? `?before=${encodeURIComponent(before)}` : ""}`);

const expired = (error: unknown) => error instanceof ApiFailure && error.status === 401;
const EXPIRED = "ログインが切れました。もう一度ログインしてください";

function batchList(categories: Category[], first: Listing, failed: (error: unknown, host: HTMLElement) => void) {
  if (!first.items.length) return h("p", {}, "まだ登録はありません。");
  let next = first.next;
  const panels = h("div", {}, first.items.map((batch) => batchPanel(categories, batch, failed)));
  const message = h("p", { role: "status" });
  const more = h("button", {
    type: "button",
    class: "button",
    hidden: !next,
    onclick: async () => {
      more.disabled = true;
      try {
        const page = await listing(next!);
        const added = page.items.map((batch) => batchPanel(categories, batch, failed));
        panels.append(...added);
        next = page.next;
        more.hidden = !next;
        message.replaceChildren();
        added[0]?.querySelector("summary")?.focus();
      } catch (error) {
        failed(error, message);
        more.disabled = false;
        if (focusLost(more)) more.focus();
        return;
      }
      more.disabled = false;
    },
  }, "続きを表示");
  return h("div", {}, panels, more, message);
}

export async function mypage(view: HTMLElement) {
  await endingSettled();
  forgetMe();
  const notice = loginMessage();
  const content = h("div");
  view.append(h("h1", {}, "登録した単語"), ...(notice ? [notice] : []), content);
  const anonymous = () =>
    h("details", { class: "batch anonymous" },
      h("summary", {}, "ログインなしで登録した語がある方へ"),
      h("p", {}, "受付番号と取り下げ用の鍵で、状態の確認と取り下げができます。"),
      link("/withdraw", "ログインなしで登録した語の取り下げ"),
    );

  let acting = false;
  let lost = false;
  const draw = async (me: Me) => {
    settleEnding(me.logged_in);
    if (!me.logged_in) {
      content.replaceChildren(loginPanel("/me"), anonymous());
      return;
    }
    draftsOf(me.user_key);
    const failed = (error: unknown, host: HTMLElement) => {
      if (expired(error)) {
        reload(EXPIRED).catch(() => host.replaceChildren(h("span", { class: "error" }, "ログインが切れました。画面を読み直してください")));
        return;
      }
      host.replaceChildren(h("span", { class: "error" }, `${(error as Error).message}。時間をおいて、もう一度試してください`));
    };
    let first: Listing;
    try {
      first = await listing();
    } catch (error) {
      if (!expired(error)) throw error;
      forgetMe();
      content.replaceChildren(h("p", { class: "error", role: "alert" }, EXPIRED), loginPanel("/me"), anonymous());
      return;
    }
    const { categories } = await loadConfig();
    const message = h("p", { role: "status" });
    const deleteMessage = h("p", { role: "status" });
    const act = async (path: string, done: string, at = message, unseen = done) => {
      acting = true;
      try {
        await finish(path, done, at, unseen);
      } finally {
        acting = false;
      }
    };
    const loggedOut = async () => {
      lost = true;
      forgetMe();
      const now = await loadMe().catch(() => {
        throw new Error("結果を確かめられませんでした。済んでいる場合があります");
      });
      return !now.logged_in;
    };
    const finish = async (path: string, done: string, at: HTMLElement, unseen: string) => {
      let outcome = done;
      const request = async () => {
        at.textContent = isSending() ? "単語の送信が終わるのを待っています…" : "実行しています…";
        await sendingSettled();
        at.textContent = "実行しています…";
        forgetMe();
        const now = await loadMe();
        settleEnding(now.logged_in);
        if (!now.logged_in) outcome = lost ? "ログインしていません。前の操作が済んでいる場合があります" : "ログインが切れたため、実行しませんでした";
        else if (now.user_key !== me.user_key) outcome = "ログインしている利用者が変わったため、実行しませんでした";
        else {
          markEnding();
          try {
            await post(path, {});
          } catch (error) {
            if (surelyRefused(error)) settleEnding(true);
            if (surelyRefused(error) || !(await loggedOut())) throw error;
            outcome = unseen;
          }
          endDrafts();
        }
      };
      try {
        await whileEnding(request);
      } catch (error) {
        failed(error, at);
        return;
      }
      try {
        await reload(outcome);
      } catch {
        content.replaceChildren(h("p", { role: "alert" }, `${outcome}。画面を読み直してください`));
      }
    };
    const unsent = () => {
      const saved = draftsOf(me.user_key);
      return saved ? saved.file.length + saved.direct.length : 0;
    };
    const logout = () => {
      if (acting || isEnding()) return;
      const words = unsent();
      if (words && !confirm(`ログアウトしますか？\n未送信の下書き ${num(words)} 語は消えます。`)) return;
      void act("/api/site/auth/logout", "ログアウトしました");
    };
    content.replaceChildren(
      h("p", {}, `ログインしています（${date(me.created_at)} から）。`),
      h("div", { class: "row" },
        h("button", { type: "button", class: "button", onclick: logout }, "ログアウト"),
        link("/submit", "単語を登録する"),
      ),
      message,
      h("h2", {}, "受付の一覧"),
      batchList(categories, first, failed),
      h("details", { class: "batch account" },
        h("summary", {}, "アカウントの削除"),
        h("p", {}, "登録した語は残ります（CC0 は撤回できません）。消したい語は先に取り下げてください。"),
        h("button", {
          type: "button",
          class: "button danger",
          onclick: () => {
            if (acting || isEnding()) return;
            const words = unsent();
            const drafted = words ? `\n未送信の下書き ${num(words)} 語も消えます。` : "";
            if (!confirm(`アカウントを削除しますか？この操作は元に戻せません。\n登録した語は残ります（CC0 は撤回できません）。消したい語は先に取り下げてください。${drafted}`)) return;
            void act("/api/site/me/delete", "アカウントを削除しました", deleteMessage, "ログインしていません。アカウントの削除は済んでいる場合があります");
          },
        }, "アカウントを削除"),
        deleteMessage,
      ),
      anonymous(),
    );
  };

  const reload = async (done: string) => {
    forgetMe();
    await draw(await loadMe());
    const status = h("p", { role: "status", tabIndex: -1 }, done);
    content.prepend(status);
    status.focus();
  };

  await draw(await loadMe());
}
