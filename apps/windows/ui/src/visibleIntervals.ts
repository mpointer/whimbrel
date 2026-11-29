/**
 * Polls that stop while the window is hidden.
 *
 * Whimbrel lives in the tray: its windows are hidden or minimized most of the day, and some twenty
 * `setInterval` polls (Settings cards, the schedule, the skins revision every window asks for every
 * 5 s) kept asking the shell for data nobody could see. `installVisibleIntervals` replaces
 * `window.setInterval` and `clearInterval` once, at startup, so that:
 *
 * - while `document.hidden` is true every interval is stopped (no timer fires at all, not a skipped one);
 * - when the window shows again each interval that was stopped for at least its own period runs once at
 *   once, so the page is fresh, and then carries on at its period.
 *
 * A poll that must run in a hidden window (a delete or a download that someone is waiting on) uses
 * {@link setAlwaysInterval}, which is the browser's own `setInterval`.
 */

type Handler = (...args: unknown[]) => void;

interface Entry {
  handler: Handler;
  args: unknown[];
  ms: number;
  /** The browser's timer while the window shows; null while it is stopped. */
  raw: number | null;
  /** When the timer was stopped, to tell a long hide from a flicker. */
  stoppedAt: number | null;
}

/** Ids handed out are far above anything the browser gives, so `clearInterval` can tell them apart. */
const FIRST_ID = 1_000_000_000;

/** What the installer touches, so a test can give it a fake window. */
export interface TimerHost {
  setInterval: (handler: TimerHandler, timeout?: number, ...args: unknown[]) => number;
  clearInterval: (id: number | undefined) => void;
  document: Pick<Document, "hidden" | "addEventListener" | "removeEventListener">;
  now?: () => number;
}

/** The browser's own `setInterval`, taken before the install, for a poll that must keep running while the window is hidden. */
const nativeSetInterval = typeof globalThis.setInterval === "function" ? globalThis.setInterval.bind(globalThis) : null;
export const setAlwaysInterval = ((handler: TimerHandler, timeout?: number, ...args: unknown[]) =>
  (nativeSetInterval ?? setInterval)(handler, timeout, ...args)) as typeof setInterval;

/** Installs the hidden-window behavior on `host` (the window). Returns a function that puts it back. */
export function installVisibleIntervals(host: TimerHost = window as unknown as TimerHost): () => void {
  const originalSet = host.setInterval;
  const originalClear = host.clearInterval;
  const rawSet = originalSet.bind(host);
  const rawClear = originalClear.bind(host);
  const now = host.now ?? (() => Date.now());
  const entries = new Map<number, Entry>();
  let nextId = FIRST_ID;

  const start = (entry: Entry) => {
    entry.raw = rawSet(() => entry.handler(...entry.args), entry.ms);
    entry.stoppedAt = null;
  };
  const stop = (entry: Entry) => {
    if (entry.raw != null) rawClear(entry.raw);
    entry.raw = null;
    entry.stoppedAt = now();
  };

  const onVisibility = () => {
    if (host.document.hidden) {
      entries.forEach((entry) => entry.raw != null && stop(entry));
      return;
    }
    const at = now();
    // A copy: a catch-up run may start or clear intervals of its own.
    [...entries.values()].forEach((entry) => {
      if (entry.raw != null) return;
      const away = entry.stoppedAt == null ? 0 : at - entry.stoppedAt;
      start(entry);
      if (away >= entry.ms) entry.handler(...entry.args);
    });
  };
  host.document.addEventListener("visibilitychange", onVisibility);

  host.setInterval = ((handler: TimerHandler, timeout?: number, ...args: unknown[]) => {
    // A string handler is eval'd by the browser; nobody here uses one, so it passes straight through.
    if (typeof handler !== "function") return rawSet(handler, timeout, ...args);
    const id = nextId++;
    const entry: Entry = { handler: handler as Handler, args, ms: timeout ?? 0, raw: null, stoppedAt: null };
    entries.set(id, entry);
    if (host.document.hidden) entry.stoppedAt = now();
    else start(entry);
    return id;
  }) as TimerHost["setInterval"];
  host.clearInterval = (id: number | undefined) => {
    const entry = id == null ? undefined : entries.get(id);
    if (entry) {
      if (entry.raw != null) rawClear(entry.raw);
      entries.delete(id as number);
      return;
    }
    rawClear(id);
  };

  return () => {
    host.document.removeEventListener("visibilitychange", onVisibility);
    entries.forEach((entry) => entry.raw != null && rawClear(entry.raw));
    entries.clear();
    host.setInterval = originalSet;
    host.clearInterval = originalClear;
  };
}
