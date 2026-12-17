// パスに応じて画面を切り替える。

import { copy, home, tag } from "./browse";
import { h, link } from "./dom";
import { report, submit, withdraw } from "./submit";

let latest = 0;
let initial = true;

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

async function render() {
  const id = ++latest;
  const main = document.querySelector("main")!;
  main.setAttribute("aria-busy", "true");
  main.replaceChildren(h("p", { class: "loading", role: "status" }, "読み込み中…"));
  const view = h("div");
  try {
    const [first, slug, sub] = location.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    if (!first) home(view);
    else if (first === "tags" && slug && !sub) await tag(view, slug);
    else if (first === "tags" && slug && sub === "copy") await copy(view, slug);
    else if (first === "submit") await submit(view);
    else if (first === "withdraw") withdraw(view);
    else if (first === "report") await report(view);
    else view.append(h("h1", {}, "ページがありません"), link("/", "タグの一覧へ"));
  } catch (error) {
    view.replaceChildren(
      h("h1", {}, "読み込めませんでした"),
      h("p", { class: "error", role: "alert" }, (error as Error).message),
      link("/", "タグの一覧へ"),
    );
  }
  if (id !== latest) return;
  main.replaceChildren(view);
  main.removeAttribute("aria-busy");
  markNav();
  const heading = view.querySelector("h1");
  const name = heading?.textContent?.replace(/^#\s*/, "").trim();
  document.title = name ? `${name} — Verbivium` : "Verbivium";
  if (heading && !initial) {
    heading.tabIndex = -1;
    heading.focus();
    scrollTo(0, 0);
  }
  initial = false;
}

document.addEventListener("click", (event) => {
  if (event.defaultPrevented || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const anchor = (event.target as Element).closest("a");
  if (!anchor || anchor.origin !== location.origin || anchor.hasAttribute("download")) return;
  event.preventDefault();
  history.pushState(null, "", anchor.href);
  void render();
});
addEventListener("popstate", () => void render());
void render();
