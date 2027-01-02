import { field, h } from "./dom";

export interface Category {
  slug: string;
  name: string;
  parent: string | null;
  aliases: string[];
}

export interface Choice {
  category: string;
  request: string;
}

export const OTHER = ":other";

export const requestName = (text: string) => text.trim().replace(/^[#＃]+/, "").normalize("NFKC").trim();

export function findCategory(categories: Category[], text: string): Category | undefined {
  const slug = requestName(text).toLowerCase();
  return categories.find((c) => c.slug === slug || c.aliases.includes(slug));
}

export const pathName = (parent: string | undefined, name: string) => (parent ? `${parent} › ${name}` : name);

export function categoryName(categories: Category[], slug: string): string {
  const found = findCategory(categories, slug);
  return found ? pathName(categories.find((c) => c.slug === found.parent)?.name, found.name) : slug;
}

export function ordered(categories: Category[]): Category[] {
  const byName = categories.toSorted((a, b) => a.name.localeCompare(b.name, "ja"));
  return byName.filter((c) => !c.parent).flatMap((parent) => [parent, ...byName.filter((c) => c.parent === parent.slug)]);
}

export function pickCategory(categories: Category[], category: string, tags: string[]): string {
  const hits = tags.map((tag) => findCategory(categories, tag)).filter((found) => found !== undefined);
  return (findCategory(categories, category) ?? hits.find((found) => found.parent) ?? hits[0])?.slug ?? "";
}

const RESERVED = new Set(["その他", "そのた", "未分類", "なし", "other", "misc", "none"]);

export function requestProblem(text: string): string | null {
  const name = requestName(text);
  if (!name) return "希望するカテゴリの名前を入力してください";
  if (!/^[\p{Alphabetic}\p{N}\-_ー・]{1,20}$/u.test(name)) return "希望の名前は、空白を入れずに 20 文字までにしてください。記号は - _ ・ が使えます";
  const folded = name.toLowerCase().replace(/[ァ-ヶ]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0x60));
  return RESERVED.has(folded) ? `「${name}」は希望の名前にできません。分野の名前を入力してください` : null;
}

export function choiceProblem(categories: Category[], { category, request }: Choice): string | null {
  if (category === OTHER) return requestProblem(request);
  return categories.some((c) => c.slug === category) ? null : "カテゴリを選んでください";
}

export const payloadOf = ({ category, request }: Choice) => (category === OTHER ? { category_request: requestName(request) } : { category });

export function restoreChoice(categories: Category[], saved: Partial<Choice> | undefined): Choice {
  if (saved?.category === OTHER) return { category: OTHER, request: saved.request ?? "" };
  return { category: findCategory(categories, saved?.category ?? "")?.slug ?? "", request: "" };
}

export const fold = (text: string) => text.normalize("NFKC").toLowerCase().replace(/[ァ-ヶ]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0x60));

const FILTER_FROM = 20;
const OPEN_CHILDREN = 8;

export interface Listed {
  slug: string;
  label: string;
  more?: number;
}

export function listed(categories: Category[], query: string, chosen: string): Listed[] {
  const entry = (c: Category) => ({ slug: c.slug, label: categoryName(categories, c.slug) });
  const needle = fold(requestName(query));
  const all = ordered(categories);
  if (needle) return all.filter((c) => c.slug === chosen || [c.name, c.slug, ...c.aliases].some((name) => fold(name).includes(needle))).map(entry);
  return all
    .filter((c) => !c.parent)
    .flatMap((parent) => {
      const children = all.filter((c) => c.parent === parent.slug);
      if (children.length <= OPEN_CHILDREN) return [parent, ...children].map(entry);
      const kept = children.filter((c) => c.slug === chosen);
      return [...[parent, ...kept].map(entry), { slug: "", label: `${parent.name} › ほか ${children.length - kept.length} 件（名前で絞り込むと出ます）`, more: children.length }];
    });
}

export function categoryField(categories: Category[], initial: Partial<Choice>, label: string, blank: string, help?: string) {
  const select = h(
    "select",
    {},
  );
  const filter = h("input", { type: "search", maxLength: 50, autocomplete: "off" });
  const found = h("p", { class: "help", role: "status" });
  const fill = (chosen: string) => {
    const items = listed(categories, filter.value, chosen);
    select.replaceChildren(
      h("option", { value: "" }, blank),
      ...items.map((c) => h("option", { value: c.slug, disabled: Boolean(c.more) }, c.label)),
      h("option", { value: OTHER }, "その他（一覧に無いカテゴリを希望する）"),
    );
    select.value = chosen;
    if (!filter.value.trim()) return found.replaceChildren();
    const hits = listed(categories, filter.value, "").length;
    found.textContent = hits ? `${hits} 件に絞り込みました。下の欄から選んでください` : "一致するカテゴリはありません。無いときは、下の欄で「その他」を選んで希望できます";
  };
  filter.addEventListener("input", () => fill(select.value));
  filter.addEventListener("keydown", (event) => {
    if (event.key === "Enter") event.preventDefault();
  });
  const narrowing = categories.length >= FILTER_FROM ? [field("カテゴリを名前で絞り込む", filter), found] : [];
  const request = h("input", { type: "text", maxLength: 41, autocomplete: "off" });
  const requested = field("希望するカテゴリの名前", request, "20 文字まで。週 1 回の検査で、同じ意味のカテゴリがあればそこに入れ、無ければ作ります。決まるまで公開しません");
  const sync = () => {
    requested.hidden = select.value !== OTHER;
  };
  select.addEventListener("input", sync);
  const set = (choice: Partial<Choice>) => {
    filter.value = "";
    fill(choice.category ?? "");
    request.value = choice.request ?? "";
    sync();
  };
  set(initial);
  const target = () => (select.value === OTHER ? request : select);
  return {
    node: h("div", {}, narrowing, field(label, select, help), requested),
    select,
    request,
    set,
    target,
    value: (): Choice => ({ category: select.value, request: select.value === OTHER ? request.value.trim() : "" }),
    mark: (invalid: boolean) => {
      select.removeAttribute("aria-invalid");
      request.removeAttribute("aria-invalid");
      if (invalid) target().setAttribute("aria-invalid", "true");
    },
  };
}
