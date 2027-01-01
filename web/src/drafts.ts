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
  ending?: boolean;
}

const KEY = "verbivium:drafts";

let known: string | null = null;

let epoch = 0;

export const draftEpoch = () => epoch;

function stored(): string | null {
  try {
    return sessionStorage.getItem(KEY);
  } catch {
    return null;
  }
}

export const changedElsewhere = () => stored() !== known;

export function loadDrafts(): Saved | null {
  const text = stored();
  if (text !== known) epoch++;
  known = text;
  try {
    return text ? (JSON.parse(text) as Saved) : null;
  } catch {
    return null;
  }
}

export function draftsOf(owner: string): Saved | null {
  const saved = loadDrafts();
  if (!saved || saved.owner === owner) return saved;
  endDrafts();
  return null;
}

export function endDrafts() {
  epoch++;
  clearDrafts();
}

export function saveDrafts(saved: Saved): boolean {
  if (!saved.file.length && !saved.direct.length) {
    clearDrafts();
    return true;
  }
  try {
    const text = JSON.stringify(saved);
    sessionStorage.setItem(KEY, text);
    known = text;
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

let ending: Promise<void> | null = null;

export async function whileEnding(work: () => Promise<void>) {
  const { promise, resolve } = Promise.withResolvers<void>();
  ending = promise;
  try {
    await work();
  } finally {
    ending = null;
    resolve();
  }
}

export const isEnding = () => ending !== null;

export async function endingSettled() {
  while (ending) await ending;
}

export function markEnding() {
  const saved = loadDrafts();
  if (saved) saveDrafts({ ...saved, ending: true });
}

export function settleEnding(loggedIn: boolean) {
  const saved = loadDrafts();
  if (!saved?.ending) return;
  if (loggedIn) saveDrafts({ ...saved, ending: false });
  else endDrafts();
}

export function clearDrafts() {
  try {
    sessionStorage.removeItem(KEY);
  } catch {}
  known = stored();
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

addEventListener("pageshow", (event) => {
  if (event.persisted) keep?.();
});

export function confirmLeave(): boolean {
  const text = question?.();
  return !text || confirm(text);
}

export const confirmRedraw = () => keep?.() !== false || confirmLeave();
