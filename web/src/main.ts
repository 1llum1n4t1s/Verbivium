// パスに応じて画面を切り替える。

import { copy, home, tag } from "./browse";
import { h, link } from "./dom";
import { report, submit, withdraw } from "./submit";

async function render() {
  const view = h("div");
  document.querySelector("main")!.replaceChildren(view);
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
    view.append(h("p", { class: "error", role: "alert" }, (error as Error).message), link("/", "タグの一覧へ"));
  }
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
