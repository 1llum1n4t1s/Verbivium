import type { Choice } from "./category";

export interface Draft extends Choice {
  reading: string;
  surface: string;
  pos: string;
  selected: boolean;
}

export interface Saved {
  owner: string;
  file: Draft[];
  direct: Draft[];
  common: { file: Choice; direct: Choice };
  via: string;
  linked: boolean;
  unconfirmed?: boolean;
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

export function draftsOf(owner: string): Saved | null {
  const saved = loadDrafts();
  if (!saved || saved.owner === owner) return saved;
  clearDrafts();
  return null;
}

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

const inFlight = new Set<Promise<void>>();

export async function whileSending(work: () => Promise<void>) {
  const { promise, resolve } = Promise.withResolvers<void>();
  inFlight.add(promise);
  try {
    await work();
  } finally {
    inFlight.delete(promise);
    resolve();
  }
}

export const isSending = () => inFlight.size > 0;

export async function sendingSettled() {
  while (inFlight.size) await Promise.all(inFlight);
}

export function clearDrafts() {
  try {
    sessionStorage.removeItem(KEY);
  } catch {}
}

let question: (() => string | null) | null = null;

const beforeUnload = (event: BeforeUnloadEvent) => {
  if (!question?.()) return;
  event.preventDefault();
  event.returnValue = true;
};

let keep: (() => boolean) | null = null;

export function setGuard(next: (() => string | null) | null, save: (() => boolean) | null = null) {
  question = next;
  keep = save;
  if (next) addEventListener("beforeunload", beforeUnload);
  else removeEventListener("beforeunload", beforeUnload);
}

export function confirmLeave(): boolean {
  const text = question?.();
  return !text || confirm(text);
}

export const confirmRedraw = () => keep?.() !== false || confirmLeave();
