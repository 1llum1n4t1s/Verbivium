import type { Category } from "./category";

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

export function field(label: string, control: HTMLElement, help?: string): HTMLElement {
  control.id ||= `f-${crypto.randomUUID()}`;
  const hint = help ? h("p", { class: "help", id: `${control.id}-help` }, help) : null;
  if (hint) control.setAttribute("aria-describedby", hint.id);
  return h("div", { class: "field" }, h("label", { htmlFor: control.id }, label), control, hint);
}

export const link = (href: string, text: string, kind = "button") => h("a", { href, class: kind }, text);

export const num = (value: number) => value.toLocaleString("ja-JP");
export const date = (value: string) => new Date(value).toLocaleDateString("ja-JP");
export const dateTime = (value: string) => new Date(value).toLocaleString("ja-JP", { dateStyle: "medium", timeStyle: "short" });

const CODES: Record<string, { reason: string; action: string }> = {
  personal_info: { reason: "私人の氏名・住所・電話番号・メールアドレスなどに見えます", action: "登録できるのは、公表されている名前だけです" },
  invalid_word: { reason: "よみか単語に、使えない文字や長さがあります", action: "よみはひらがな、長音（ー）、中黒（・）だけにして、登録し直してください" },
  invalid_reading: { reason: "よみが単語の読み方に合いません", action: "よみを直して、登録し直してください" },
  invalid_pos: { reason: "品詞が語に合いません", action: "品詞を直して、登録し直してください" },
  inappropriate: { reason: "単語か、カテゴリとの組み合わせに、公開できない内容があります", action: "この内容は公開できません" },
  invalid_category: { reason: "カテゴリが語に合わないか、希望の名前が使えません", action: "一覧から選び直すか、希望の名前を直して登録し直してください" },
  invalid_tags: { reason: "カテゴリの指定が正しくありません", action: "カテゴリを選んで、登録し直してください" },
  duplicate: { reason: "同じカテゴリに、すでに同じ語があります", action: "追加の対応は要りません" },
  hidden: { reason: "この語は非公開になりました", action: "公開が必要なら、内容を直して登録し直してください" },
};

export function explain(code: string): string {
  const known = CODES[code];
  return known ? `${known.reason}。${known.action}` : "理由を表示できません。時間をおいて、もう一度試してください";
}

export function reasonText(reason: string): string {
  if (/^[a-z][a-z0-9_]*$/.test(reason)) return CODES[reason]?.reason ?? "理由を表示できません";
  return reason.replaceAll("語句", "単語").replace(/読み(?=[がにはを])/g, "よみ");
}

export const focusLost = (from: Element) => [from, document.body, null].includes(document.activeElement);

export function manualCopy(text: string): HTMLElement {
  const input = h("input", { type: "text", readOnly: true, value: text });
  input.setAttribute("aria-label", "コピーする文字列");
  const box = h("div", { class: "field" }, input, h("p", { class: "help" }, "自動でコピーできませんでした。長押しでコピーしてください。"));
  queueMicrotask(() => {
    input.focus();
    input.select();
  });
  return box;
}

export async function copyToClipboard(text: string, host: HTMLElement): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    host.replaceChildren();
    return true;
  } catch {
    host.replaceChildren(manualCopy(text));
    return false;
  }
}

export class ApiFailure extends Error {
  constructor(readonly status: number, message: string, readonly code?: string) {
    super(message);
  }
}

export const surelyRefused = (error: unknown) => error instanceof ApiFailure && error.code !== undefined && error.code !== "internal";

export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, init).catch(() => {
    throw new Error("通信できませんでした。接続を確かめてください");
  });
  const body = await response.json().catch(() => {
    if (response.ok && response.status !== 204) throw new Error("応答を最後まで読めませんでした");
    return null;
  });
  if (!response.ok) throw new ApiFailure(response.status, body?.detail ?? `失敗しました（${response.status}）`, body?.code);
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

export const PERSONAL = new Set(["person", "surname", "given-name"]);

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
  submissions_open: boolean;
  next_check_at: string | null;
  categories: Category[];
}

let siteConfig: Promise<Config> | null = null;

export function loadConfig(): Promise<Config> {
  siteConfig ??= api<Config>("/api/site/config").catch((error) => {
    siteConfig = null;
    throw error;
  });
  return siteConfig;
}

export type Me = { logged_in: false } | { logged_in: true; created_at: string; user_key: string };

let me: Promise<Me> | null = null;

export function loadMe(): Promise<Me> {
  me ??= api<Me>("/api/site/me").catch((error) => {
    me = null;
    throw error;
  });
  return me;
}

export function forgetMe() {
  me = null;
}

export function statusText(item: { status: string; published?: unknown }): string {
  if (item.status === "accepted") return item.published ? "公開中" : "公開の準備中";
  return { queued: "検査待ち", rejected: "公開しない", withdrawn: "取り下げ済み" }[item.status] ?? "確認中";
}

let turnstileLoaded: Promise<void> | null = null;

function loadTurnstile(): Promise<void> {
  turnstileLoaded ??= new Promise((resolve, reject) => {
    const script = h("script", { src: "https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit" });
    script.addEventListener("load", () => resolve());
    script.addEventListener("error", () => {
      turnstileLoaded = null;
      script.remove();
      reject(new Error("人の操作の確認を読み込めませんでした。通信を確かめて、画面を読み直してください"));
    });
    document.head.append(script);
  });
  return turnstileLoaded;
}

export function turnstile(container: HTMLElement, siteKey: string, verified?: () => void) {
  let token = "";
  let widget: string | undefined;
  container.classList.add("turnstile", "waiting");
  loadTurnstile()
    .then(() => {
      widget = window.turnstile.render(container, {
        sitekey: siteKey,
        theme: "light",
        callback: (t: string) => {
          token = t;
          container.classList.remove("waiting");
          verified?.();
        },
        "expired-callback": () => {
          token = "";
          container.classList.add("waiting");
        },
      });
    })
    .catch((error: Error) => {
      container.classList.remove("waiting");
      container.replaceChildren(error.message);
    });
  return {
    token: () => token,
    reset: () => {
      token = "";
      if (widget === undefined) return;
      container.classList.add("waiting");
      if (container.isConnected) window.turnstile.reset(widget);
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
