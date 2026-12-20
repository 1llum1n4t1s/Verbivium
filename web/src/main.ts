// パスに応じて画面を切り替える。

import { mypage } from "./account";
import { home, licenses, tag } from "./browse";
import { copy } from "./copy";
import { developers } from "./developers";
import { confirmLeave, setGuard } from "./drafts";
import { api, h, link, loadConfig, num } from "./dom";
import { privacy, terms } from "./legal";
import { report, submit, withdraw } from "./submit";

let latest = 0;
let initial = true;

// 左右 2 列にする幅。style.css の同じ値と合わせる
const wide = matchMedia("(min-width: 60rem)");
let side: { element: Element; home: Comment } | null = null;

/** 広い画面ではダウンロードを左の列へ置き、狭い画面では本文の流れへ戻す。DOM では本文の後ろに置く。 */
function arrange() {
  if (!side) return;
  if (wide.matches) document.querySelector(".side-foot")!.prepend(side.element);
  else side.home.after(side.element);
}

/** 左の列に、公開中の辞書の数を添える。数えきれないときと読めないときは出さない。 */
function showCount() {
  api<{ items: { word_count: number }[]; next_cursor: string | null }>("/api/v1/tags?limit=200").then(
    (page) => {
      if (page.next_cursor) return;
      const count = document.querySelector<HTMLElement>(".side-count")!;
      // 語がまだない辞書は準備中なので、数えない
      count.textContent = `公開中の辞書 ${num(page.items.filter((tag) => tag.word_count > 0).length)} 件`;
      count.hidden = false;
    },
    () => {},
  );
}

/** 現在の画面に当たるナビのリンクへ aria-current を付ける。 */
function markNav() {
  const path = location.pathname;
  for (const anchor of document.querySelectorAll<HTMLAnchorElement>("nav a")) {
    const href = anchor.getAttribute("href")!;
    const here = href === "/" ? path === "/" || path.startsWith("/tags/") : path === href;
    if (here) anchor.setAttribute("aria-current", "page");
    else anchor.removeAttribute("aria-current");
  }
}

/** 検索エンジン向けに、正規の URL と、載せない画面の印を付ける。 */
function describe(view: HTMLElement) {
  const head = document.head;
  head.querySelector('link[rel="canonical"]')?.remove();
  head.querySelector('meta[name="robots"]')?.remove();
  const listed = /^\/(terms|privacy|developers|tags\/[^/]+)?$/.test(location.pathname) && !view.querySelector("[data-failed]");
  if (listed) head.append(h("link", { rel: "canonical", href: location.origin + location.pathname }));
  else head.append(h("meta", { name: "robots", content: "noindex" }));
}

async function render() {
  const id = ++latest;
  const main = document.querySelector("main")!;
  setGuard(null);
  main.setAttribute("aria-busy", "true");
  // 辞書の画面では主な操作がダウンロードやコピーなので、登録のボタンを控える（style.css）。読み込み中に色が変わらないよう先に付ける
  document.body.toggleAttribute("data-tags", location.pathname.startsWith("/tags/"));
  side = null;
  document.querySelector(".side-foot aside")?.remove();
  main.replaceChildren(h("p", { class: "loading", role: "status" }, "読み込み中…"));
  const view = h("div");
  try {
    const [first, slug, sub] = location.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    // 登録の受付前は、取り下げの入口を出さない（登録の入口は常に出し、押すと準備中を伝える）
    const posting = await loadConfig().then((c) => c.submissions_open, () => false);
    for (const element of document.querySelectorAll<HTMLElement>("[data-posting]")) element.hidden = !posting;
    if (!first) home(view);
    else if (first === "tags" && slug && !sub) await tag(view, slug);
    else if (first === "tags" && slug && sub === "copy") await copy(view, slug);
    else if (first === "tags" && slug && sub === "license") await licenses(view, slug);
    else if (first === "submit" && !posting)
      view.append(h("h1", {}, "登録は準備中です"), h("p", {}, "登録の受付を準備しています。始まるまで、辞書の検索とダウンロードをご利用ください。"), link("/", "辞書を探す"));
    else if (first === "submit") await submit(view);
    else if (first === "me" && !slug) await mypage(view);
    else if (first === "developers" && !slug) developers(view);
    else if (first === "terms" && !slug) terms(view);
    else if (first === "privacy" && !slug) privacy(view);
    else if (first === "withdraw") withdraw(view);
    else if (first === "report") await report(view);
    else view.append(h("h1", { "data-failed": "" }, "ページがありません"), link("/", "辞書を探す"));
  } catch (error) {
    view.replaceChildren(
      h("h1", { "data-failed": "" }, "読み込めませんでした"),
      h("p", { class: "error", role: "alert" }, (error as Error).message),
      link("/", "辞書を探す"),
    );
  }
  if (id !== latest) return;
  main.replaceChildren(view);
  main.removeAttribute("aria-busy");
  document.body.toggleAttribute("data-sub", location.pathname !== "/");
  const element = view.querySelector("[data-side]");
  if (element) {
    const home = document.createComment("side");
    element.before(home);
    side = { element, home };
  }
  arrange();
  markNav();
  describe(view);
  const heading = view.querySelector("h1");
  const name = heading?.textContent?.trim();
  document.title = location.pathname === "/" ? "Verbivium — IME のユーザー辞書を共有する" : name ? `${name} — Verbivium` : "Verbivium";
  if (heading && !initial) {
    heading.tabIndex = -1;
    heading.focus({ preventScroll: true });
    // 1 列のときは上に左の列の内容があるので、本文の先頭へ寄せる
    if (wide.matches) scrollTo(0, 0);
    else main.scrollIntoView();
  }
  initial = false;
}

// 戻る・進むを取り消せるように、履歴の何番目にいるかを覚えておく
let at = (history.state as { at?: number } | null)?.at ?? 0;
history.replaceState({ at }, "");
/** 取り消しのために自分で戻したときは、描き直さない。 */
let restoring = false;

document.addEventListener("click", (event) => {
  if (event.defaultPrevented || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const anchor = (event.target as Element).closest("a");
  if (!anchor || anchor.origin !== location.origin || anchor.hasAttribute("download") || anchor.target === "_blank") return;
  event.preventDefault();
  const fragment = anchor.getAttribute("href")!;
  // 同じ画面の中の移動は、URL を変えない
  if (fragment.startsWith("#")) {
    const target = document.querySelector<HTMLElement>(fragment);
    target?.focus({ preventScroll: true });
    // 固定した左の列の中は、本文を動かさずに列だけを送る
    const column = target?.closest(".side-foot");
    if (column && getComputedStyle(column).position === "sticky") column.scrollTop = 0;
    else target?.scrollIntoView();
    return;
  }
  if (!confirmLeave()) return;
  history.pushState({ at: ++at }, "", anchor.href);
  void render();
});
addEventListener("popstate", (event) => {
  // URL の # を書き換えたときは状態が無い。同じ画面なので、番号だけ付けて描き直す
  if (event.state === null) {
    history.replaceState({ at: ++at }, "");
    void render();
    return;
  }
  const to = (event.state as { at: number }).at;
  if (restoring) {
    restoring = false;
    return;
  }
  if (to !== at && !confirmLeave()) {
    restoring = true;
    history.go(at - to);
    return;
  }
  at = to;
  void render();
});
wide.addEventListener("change", arrange);
// 左の列のダウンロードは、見出しの高さの下に固定する
const header = document.querySelector("header")!;
new ResizeObserver(() => document.querySelector<HTMLElement>(".layout")!.style.setProperty("--side-head", `${header.offsetHeight}px`)).observe(header);
showCount();
void render();
