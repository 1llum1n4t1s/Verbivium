// 未送信の一覧の下書き（このタブの sessionStorage）と、画面を離れる前の確認。

import type { Choice } from "./category";

/** `category` が空なら、全部の語に付けるカテゴリを使う。 */
export interface Draft extends Choice {
  reading: string;
  surface: string;
  pos: string;
  selected: boolean;
}

export interface Saved {
  /** 下書きを作った利用者（`/api/site/me` の `user_key`）。 */
  owner: string;
  file: Draft[];
  direct: Draft[];
  common: { file: Choice; direct: Choice };
  /** 投稿用 URL の送り元。 */
  via: string;
  /** 投稿用 URL から読み込んだ語がある。 */
  linked: boolean;
}

const KEY = "verbivium:drafts";

export function loadDrafts(): Saved | null {
  try {
    const text = sessionStorage.getItem(KEY);
    return text ? (JSON.parse(text) as Saved) : null;
  } catch {
    return null;
  }
}

/** `owner` の下書き。別の利用者の下書きは、消して null を返す。 */
export function draftsOf(owner: string): Saved | null {
  const saved = loadDrafts();
  if (!saved || saved.owner === owner) return saved;
  clearDrafts();
  return null;
}

/** 語が無ければ消す。大きすぎるなどで保存できないときは false。古い下書きは残さない。 */
export function saveDrafts(saved: Saved): boolean {
  if (!saved.file.length && !saved.direct.length) {
    clearDrafts();
    return true;
  }
  try {
    sessionStorage.setItem(KEY, JSON.stringify(saved));
    return true;
  } catch {
    clearDrafts();
    return false;
  }
}

export function clearDrafts() {
  try {
    sessionStorage.removeItem(KEY);
  } catch {}
}

/** 離れる前に確かめる文。確かめなくてよければ null。 */
let question: (() => string | null) | null = null;

const beforeUnload = (event: BeforeUnloadEvent) => {
  if (!question?.()) return;
  event.preventDefault();
  event.returnValue = true;
};

export function setGuard(next: (() => string | null) | null) {
  question = next;
  if (next) addEventListener("beforeunload", beforeUnload);
  else removeEventListener("beforeunload", beforeUnload);
}

/** 画面の中で移る前の確認。移ってよければ true。 */
export function confirmLeave(): boolean {
  const text = question?.();
  return !text || confirm(text);
}
