// 画面の部品と API の呼び出し。利用者の文字列は必ず文字として入れる（HTML にしない）。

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

/** ラベルと入力欄の組。 */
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

/** 内部のコードを、日本語の理由と対処にする。コードそのものは画面に出さない。 */
const CODES: Record<string, { reason: string; action: string }> = {
  personal_info: { reason: "私人の氏名・住所・電話番号・メールアドレスなどに見えます", action: "登録できるのは、公表されている名前だけです" },
  invalid_word: { reason: "よみか単語に、使えない文字や長さがあります", action: "よみはひらがな、長音（ー）、中黒（・）だけにして、登録し直してください" },
  invalid_reading: { reason: "よみが単語の読み方に合いません", action: "よみを直して、登録し直してください" },
  invalid_pos: { reason: "品詞が語に合いません", action: "品詞を直して、登録し直してください" },
  inappropriate: { reason: "単語か、カテゴリとの組み合わせに、公開できない内容があります", action: "この内容は公開できません" },
  invalid_category: { reason: "カテゴリか、希望の名前が使えません", action: "一覧から選び直すか、希望の名前を直して登録し直してください" },
  // 以前の形式で登録した語にだけ残る
  invalid_tags: { reason: "カテゴリの指定が正しくありません", action: "カテゴリを選んで、登録し直してください" },
  duplicate: { reason: "同じカテゴリに、すでに同じ語があります", action: "追加の対応は要りません" },
  hidden: { reason: "この語は非公開になりました", action: "公開が必要なら、内容を直して登録し直してください" },
  verification_failed: { reason: "人の操作の確認が通りませんでした", action: "確認が終わってから、もう一度送ってください" },
  rate_limited: { reason: "短い間に操作が多すぎます", action: "1 分ほど待ってから、もう一度試してください" },
  invalid_request: { reason: "送った内容が受け付けられませんでした", action: "入力を見直してください" },
  invalid_token: { reason: "鍵が正しくありません", action: "受付番号と取り下げ用の鍵を確かめてください" },
  login_required: { reason: "ログインが要ります", action: "Google でログインしてから、もう一度試してください" },
  not_found: { reason: "見つかりませんでした", action: "受付番号や URL を確かめてください" },
  unavailable: { reason: "この操作はまだ使えません", action: "時間をおいて、もう一度試してください" },
  internal: { reason: "サーバー側で失敗しました", action: "時間をおいて、もう一度試してください" },
};

/** コードの説明。知らないコードは汎用の文言にする。 */
export function explain(code: string): string {
  const known = CODES[code];
  return known ? `${known.reason}。${known.action}` : "理由を表示できません。時間をおいて、もう一度試してください";
}

/** 除外の理由。コードなら対応表で直し、日本語は画面の言葉（よみ・単語）にそろえる。 */
export function reasonText(reason: string): string {
  if (/^[a-z][a-z0-9_]*$/.test(reason)) return CODES[reason]?.reason ?? "理由を表示できません";
  return reason.replaceAll("語句", "単語").replace(/読み(?=[がにはを])/g, "よみ");
}

/** 手動でコピーするための、選択済みの欄。 */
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

/** クリップボードへ入れる。失敗したら host に手動コピーの欄を出して false を返す。 */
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

/** API が返した失敗。`status` で、ログイン切れなどを見分ける。 */
export class ApiFailure extends Error {
  constructor(readonly status: number, message: string) {
    super(message);
  }
}

export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, init);
  const body = await response.json().catch(() => null);
  if (!response.ok) throw new ApiFailure(response.status, body?.detail ?? `失敗しました（${response.status}）`);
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

/** 私的な語が混ざりやすい品詞。 */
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

/** サイトの設定。失敗したら次の呼び出しで取り直す。 */
export function loadConfig(): Promise<Config> {
  siteConfig ??= api<Config>("/api/site/config").catch((error) => {
    siteConfig = null;
    throw error;
  });
  return siteConfig;
}

export type Me = { logged_in: false } | { logged_in: true; created_at: string; user_key: string };

let me: Promise<Me> | null = null;

/** ログインしているか。ログアウト・削除・ログイン切れで `forgetMe` を呼んで取り直す。 */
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

/** 登録した語の状態を、結果の言葉にする。受け入れた語は、版に入るまで公開の準備中。 */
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

/** Turnstile を置き、トークンを返す関数を返す。トークンは 1 回で使い切る。 */
export function turnstile(container: HTMLElement, siteKey: string, verified?: () => void) {
  let token = "";
  let widget: string | undefined;
  // ウィジェットが後から現れても、下のボタンが動かないようにする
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
      window.turnstile.reset(widget);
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
