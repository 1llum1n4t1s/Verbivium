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

/** タグ名の前の「#」。読み上げには含めない。 */
export const hash = () => h("span", { "aria-hidden": "true" }, "# ");

/** 内部のコードを、日本語の理由と対処にする。 */
const CODES: Record<string, { reason: string; action: string }> = {
  personal_info: { reason: "私人の氏名・住所・電話番号・メールアドレスなどに見えます", action: "公表されている名前だけを送ります。該当する語は外してください" },
  invalid_word: { reason: "読みか語句に、使えない文字や長さがあります", action: "読みはひらがな、長音（ー）、中黒（・）だけにしてください" },
  invalid_reading: { reason: "読みに使えない文字があります", action: "読みはひらがな、長音（ー）、中黒（・）だけにしてください" },
  invalid_tags: { reason: "タグの形が正しくありません", action: "タグは 32 文字までの文字・数字・-・_ で、1 語に 10 個までです" },
  duplicate: { reason: "同じタグにすでに同じ語があります", action: "対応は要りません" },
  hidden: { reason: "この語は非公開になりました", action: "公開が必要なら、内容を直して投稿し直してください" },
  verification_failed: { reason: "人の操作の確認が通りませんでした", action: "確認が終わってから、もう一度送ってください" },
  rate_limited: { reason: "短い間に操作が多すぎます", action: "1 分ほど待ってから、もう一度試してください" },
  invalid_request: { reason: "送った内容が受け付けられませんでした", action: "入力を見直してください" },
  invalid_token: { reason: "鍵が正しくありません", action: "受付番号と取り下げ用の鍵を確かめてください" },
  not_found: { reason: "見つかりませんでした", action: "受付番号や URL を確かめてください" },
  unavailable: { reason: "この操作はまだ使えません", action: "時間をおいて、もう一度試してください" },
  internal: { reason: "サーバー側で失敗しました", action: "時間をおいて、もう一度試してください" },
};

/** コードの説明。知らないコードは汎用の文言にして、コードを小さく添える。 */
export function explain(code: string): HTMLElement {
  const known = CODES[code];
  return h(
    "span",
    {},
    known ? `${known.reason}。${known.action}` : "理由を表示できません。時間をおいて、もう一度試してください",
    " ",
    h("small", {}, `（${code}）`),
  );
}

/** 除外の理由。日本語ならそのまま、コードなら対応表で直す。 */
export function reasonText(reason: string): string {
  return /^[a-z][a-z0-9_]*$/.test(reason) ? (CODES[reason]?.reason ?? reason) : reason;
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
  container.classList.add("turnstile", "waiting");
  loadTurnstile()
    .then(() => {
      widget = window.turnstile.render(container, {
        sitekey: siteKey,
        callback: (t: string) => {
          token = t;
          container.classList.remove("waiting");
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
