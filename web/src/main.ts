import { mypage } from "./account";
import { home, licenses, tag } from "./browse";
import { copy } from "./copy";
import { developers } from "./developers";
import { confirmLeave, confirmRedraw, setGuard } from "./drafts";
import { api, h, link, loadConfig, num } from "./dom";
import { privacy, terms } from "./legal";
import { report, submit, withdraw } from "./submit";

let latest = 0;
let initial = true;

const wide = matchMedia("(min-width: 60rem)");
let side: { element: Element; home: Comment } | null = null;

function arrange() {
  if (!side) return;
  if (wide.matches) document.querySelector(".side-foot")!.prepend(side.element);
  else side.home.after(side.element);
}

let counted = false;

function showCount() {
  if (counted) return;
  counted = true;
  api<{ items: { word_count: number }[]; next_cursor: string | null }>("/api/v1/tags?limit=200").then(
    (page) => {
      if (page.next_cursor) return;
      const count = document.querySelector<HTMLElement>(".side-count")!;
      count.textContent = `公開中の辞書 ${num(page.items.filter((tag) => tag.word_count > 0).length)} 件`;
      count.hidden = false;
    },
    () => {
      counted = false;
    },
  );
}

function markNav() {
  const path = location.pathname;
  for (const anchor of document.querySelectorAll<HTMLAnchorElement>("nav a")) {
    const href = anchor.getAttribute("href")!;
    const here = href === "/" ? path === "/" || path.startsWith("/tags/") : path === href;
    if (here) anchor.setAttribute("aria-current", "page");
    else anchor.removeAttribute("aria-current");
  }
}

function describe(view: HTMLElement) {
  const head = document.head;
  head.querySelector('link[rel="canonical"]')?.remove();
  head.querySelector('meta[name="robots"]')?.remove();
  const listed = /^\/(terms|privacy|developers|tags\/[^/]+)?$/.test(location.pathname) && !view.querySelector("[data-failed]");
  if (listed) head.append(h("link", { rel: "canonical", href: location.origin + location.pathname }));
  else head.append(h("meta", { name: "robots", content: "noindex" }));
}

function showPosting(open: boolean) {
  for (const element of document.querySelectorAll<HTMLElement>("[data-posting]")) element.hidden = !open;
}

function segments(): string[] | null {
  try {
    return location.pathname.split("/").filter(Boolean).map(decodeURIComponent);
  } catch {
    return null;
  }
}

async function render() {
  const id = ++latest;
  const current = () => id === latest;
  const main = document.querySelector("main")!;
  setGuard(null);
  main.setAttribute("aria-busy", "true");
  document.body.toggleAttribute("data-tags", location.pathname.startsWith("/tags/"));
  side = null;
  document.querySelector(".side-foot aside")?.remove();
  main.replaceChildren(h("p", { class: "loading", role: "status" }, "読み込み中…"));
  const view = h("div");
  try {
    const [first, slug, sub] = segments() ?? ["not-found"];
    void loadConfig().then((c) => showPosting(c.submissions_open), () => showPosting(false));
    if (!first) {
      showCount();
      home(view);
    }
    else if (first === "tags" && slug && !sub) await tag(view, slug, current);
    else if (first === "tags" && slug && sub === "copy") await copy(view, slug, current);
    else if (first === "tags" && slug && sub === "license") await licenses(view, slug, current);
    else if (first === "submit") {
      if ((await loadConfig()).submissions_open) await submit(view, current);
      else view.append(h("h1", {}, "登録は準備中です"), h("p", {}, "登録の受付を準備しています。始まるまで、辞書の検索とダウンロードをご利用ください。"), link("/", "辞書を探す"));
    } else if (first === "me" && !slug) await mypage(view);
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
    if (wide.matches) scrollTo(0, 0);
    else main.scrollIntoView();
  }
  initial = false;
}

let at = (history.state as { at?: number } | null)?.at ?? 0;
history.replaceState({ at }, "");
let restoring = false;

document.addEventListener("click", (event) => {
  if (event.defaultPrevented || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const anchor = (event.target as Element).closest("a");
  if (!anchor || anchor.origin !== location.origin || anchor.hasAttribute("download") || anchor.target === "_blank") return;
  event.preventDefault();
  const fragment = anchor.getAttribute("href")!;
  if (fragment.startsWith("#")) {
    const target = document.querySelector<HTMLElement>(fragment);
    target?.focus({ preventScroll: true });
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
  if (event.state === null) {
    if (!confirmRedraw()) {
      restoring = true;
      history.go(-1);
      return;
    }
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
const header = document.querySelector("header")!;
new ResizeObserver(() => document.querySelector<HTMLElement>(".layout")!.style.setProperty("--side-head", `${header.offsetHeight}px`)).observe(header);
void render();
