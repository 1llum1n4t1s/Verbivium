// カテゴリの選択欄と、その値。表記ゆれで辞書が割れないように自由入力はせず、合うものが無いときだけ希望の名前を送る。

import { field, h } from "./dom";

export interface Category {
  slug: string;
  name: string;
  /** 親の slug。 */
  parent: string | null;
  /** 別名の slug。 */
  aliases: string[];
}

export interface Choice {
  /** slug か `OTHER`。空は未選択。 */
  category: string;
  /** 「その他」で希望する名前。 */
  request: string;
}

/** 「その他」の値。slug に使えない文字を入れて、カテゴリと重ならないようにする。 */
export const OTHER = ":other";

/** 希望の名前を送る形にする（前後の空白と先頭の # を除き、NFKC）。大文字小文字は残す。 */
export const requestName = (text: string) => text.trim().replace(/^[#＃]+/, "").normalize("NFKC").trim();

/** slug か別名に当たるカテゴリ。サーバーの `normalize_tag` と同じ形にして比べる。 */
export function findCategory(categories: Category[], text: string): Category | undefined {
  const slug = requestName(text).toLowerCase();
  return categories.find((c) => c.slug === slug || c.aliases.includes(slug));
}

/** 「ゲーム › FF14」の形の名前。 */
export const pathName = (parent: string | undefined, name: string) => (parent ? `${parent} › ${name}` : name);

/** slug の表示名。一覧に無い slug（過去の投稿）はそのまま出す。 */
export function categoryName(categories: Category[], slug: string): string {
  const found = findCategory(categories, slug);
  return found ? pathName(categories.find((c) => c.slug === found.parent)?.name, found.name) : slug;
}

/** 名前順の親の後ろに、それぞれの子を置く。 */
export function ordered(categories: Category[]): Category[] {
  const byName = [...categories].sort((a, b) => a.name.localeCompare(b.name, "ja"));
  return byName.filter((c) => !c.parent).flatMap((parent) => [parent, ...byName.filter((c) => c.parent === parent.slug)]);
}

/** 投稿用 URL の指定から選ぶ。`category` が一覧に無ければ旧形式の `tags` を手掛かりにし、子があれば子を選ぶ。当たらなければ空。 */
export function pickCategory(categories: Category[], category: string, tags: string[]): string {
  const hits = tags.map((tag) => findCategory(categories, tag)).filter((found) => found !== undefined);
  return (findCategory(categories, category) ?? hits.find((found) => found.parent) ?? hits[0])?.slug ?? "";
}

// サーバーが希望の名前に使わせない語
const RESERVED = new Set(["その他", "そのた", "未分類", "なし", "other", "misc", "none"]);

/** 希望の名前を送れない理由。送れるなら null。 */
export function requestProblem(text: string): string | null {
  const name = requestName(text);
  if (!name) return "希望するカテゴリの名前を入力してください";
  if (!/^[\p{Alphabetic}\p{N}\-_ー・]{1,20}$/u.test(name)) return "希望の名前は、空白を入れずに 20 文字までにしてください。記号は - _ ・ が使えます";
  // サーバーと同じく、大文字小文字とかなカナを区別せずに比べる
  const folded = name.toLowerCase().replace(/[ァ-ヶ]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0x60));
  return RESERVED.has(folded) ? `「${name}」は希望の名前にできません。分野の名前を入力してください` : null;
}

/** この指定で送れない理由。送れるなら null。 */
export function choiceProblem(categories: Category[], { category, request }: Choice): string | null {
  if (category === OTHER) return requestProblem(request);
  return categories.some((c) => c.slug === category) ? null : "カテゴリを選んでください";
}

/** 投稿の本文に載せる形。`choiceProblem` が null の指定に使う。 */
export const payloadOf = ({ category, request }: Choice) => (category === OTHER ? { category_request: requestName(request) } : { category });

/** 下書きから戻す。一覧に無い slug と、以前の形式の下書きは未選択にする。 */
export function restoreChoice(categories: Category[], saved: Partial<Choice> | undefined): Choice {
  if (saved?.category === OTHER) return { category: OTHER, request: saved.request ?? "" };
  return { category: findCategory(categories, saved?.category ?? "")?.slug ?? "", request: "" };
}

/** カテゴリの選択欄と、「その他」を選んだときに出す希望の名前の欄。`blank` は未選択の選択肢の文言。 */
export function categoryField(categories: Category[], initial: Partial<Choice>, label: string, blank: string, help?: string) {
  const select = h(
    "select",
    {},
    h("option", { value: "" }, blank),
    ordered(categories).map((c) => h("option", { value: c.slug }, categoryName(categories, c.slug))),
    h("option", { value: OTHER }, "その他（一覧に無いカテゴリを希望する）"),
  );
  // 上限は正規化の後の文字数で調べるので、欄には余裕を持たせる
  const request = h("input", { type: "text", maxLength: 41, autocomplete: "off" });
  const requested = field("希望するカテゴリの名前", request, "20 文字まで。週 1 回の検査で、同じ意味のカテゴリがあればそこに入れ、無ければ作ります。決まるまで公開しません");
  const sync = () => {
    requested.hidden = select.value !== OTHER;
  };
  select.addEventListener("input", sync);
  const set = (choice: Partial<Choice>) => {
    select.value = choice.category ?? "";
    request.value = choice.request ?? "";
    sync();
  };
  set(initial);
  /** 直す欄。 */
  const target = () => (select.value === OTHER ? request : select);
  return {
    node: h("div", {}, field(label, select, help), requested),
    select,
    request,
    set,
    target,
    value: (): Choice => ({ category: select.value, request: select.value === OTHER ? request.value.trim() : "" }),
    /** 直す欄に印を付ける。false なら外す。 */
    mark: (invalid: boolean) => {
      select.removeAttribute("aria-invalid");
      request.removeAttribute("aria-invalid");
      if (invalid) target().setAttribute("aria-invalid", "true");
    },
  };
}
