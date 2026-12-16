// 画面の部品と API の呼び出し。利用者の文字列は必ず文字として入れる（HTML にしない）。

type Child = Node | string | null | undefined | false;
type Props = Record<string, unknown>;

export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Props = {},
  ...children: (Child | Child[])[]
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (name.startsWith("on")) element.addEventListener(name.slice(2), value as EventListener);
    else if (name in element) Reflect.set(element, name, value);
    else element.setAttribute(name, String(value));
  }
  element.append(...children.flat().filter((c): c is Node | string => Boolean(c)));
  return element;
}

/** ラベルと入力欄の組。 */
export function field(label: string, control: HTMLElement, help?: string): HTMLElement {
  control.id ||= `f-${crypto.randomUUID()}`;
  const hint = help ? h("p", { class: "help", id: `${control.id}-help` }, help) : null;
  if (hint) control.setAttribute("aria-describedby", hint.id);
  return h("div", { class: "field" }, h("label", { htmlFor: control.id }, label), control, hint);
}

export const link = (href: string, text: string, kind = "button") => h("a", { href, class: kind }, text);

export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, init);
  const body = await response.json().catch(() => null);
  if (!response.ok) throw new Error(body?.detail ?? `失敗しました（${response.status}）`);
  return body as T;
}

export const post = <T>(path: string, body: unknown, headers: Record<string, string> = {}) =>
  api<T>(path, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...headers },
    body: JSON.stringify(body),
  });

export const POS_LABELS: Record<string, string> = {
  noun: "名詞",
  "proper-noun": "固有名詞",
  person: "人名",
  surname: "姓",
  "given-name": "名",
  place: "地名",
  organization: "組織",
  "short-reading": "短縮よみ",
};

export const posSelect = (value = "noun") =>
  h(
    "select",
    { name: "pos" },
    Object.entries(POS_LABELS).map(([pos, label]) => h("option", { value: pos, selected: pos === value }, label)),
  );

export interface Config {
  turnstile_site_key: string;
  terms_version: string;
  max_batch: number;
}

let turnstileLoaded: Promise<void> | null = null;

function loadTurnstile(): Promise<void> {
  turnstileLoaded ??= new Promise((resolve, reject) => {
    const script = h("script", { src: "https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit" });
    script.addEventListener("load", () => resolve());
    script.addEventListener("error", () => {
      turnstileLoaded = null;
      script.remove();
      reject(new Error("人の操作の確認を読み込めませんでした"));
    });
    document.head.append(script);
  });
  return turnstileLoaded;
}

/** Turnstile を置き、トークンを返す関数を返す。トークンは 1 回で使い切る。 */
export function turnstile(container: HTMLElement, siteKey: string) {
  let token = "";
  let widget: string | undefined;
  // ウィジェットが後から現れても、下のボタンが動かないようにする
  container.classList.add("turnstile");
  loadTurnstile()
    .then(() => {
      widget = window.turnstile.render(container, { sitekey: siteKey, callback: (t: string) => (token = t) });
    })
    .catch((error: Error) => container.replaceChildren(error.message));
  return {
    token: () => token,
    reset: () => {
      token = "";
      if (widget !== undefined) window.turnstile.reset(widget);
    },
  };
}

declare global {
  interface Window {
    turnstile: {
      render: (element: HTMLElement, options: Record<string, unknown>) => string;
      reset: (widget: string) => void;
    };
  }
}
