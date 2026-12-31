// The Clients tab of Home as plain functions (docs/superpowers/plans/2026-12-27-home-client-threads.md, Task 7). The core
// decides status and order; this places marks on the two week lane and writes the words.

import type { ThreadMarkView, ThreadRowView } from "../../generated/types";
import { t } from "../../l10n";
import { customerKindLabel, type WorkWord } from "../../workWord";

export type HomeTab = "clients" | "today";

const TAB_KEY = "whimbrel.home.tab";
const PIN_KEY = "whimbrel.home.pinnedTopics";

/** Kept on this computer only. Storage can be refused; then nothing is remembered. */
function stored(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}
function store(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Not remembered.
  }
}

/** The tab Home opens on: the last one, Clients the first time. */
export const lastTab = (): HomeTab => (stored(TAB_KEY) === "today" ? "today" : "clients");
export const rememberTab = (tab: HomeTab): void => store(TAB_KEY, tab);

export function pinnedKeys(): string[] {
  try {
    const list: unknown = JSON.parse(stored(PIN_KEY) ?? "[]");
    return Array.isArray(list) ? list.filter((k): k is string => typeof k === "string") : [];
  } catch {
    return [];
  }
}
export const rememberPins = (keys: readonly string[]): void => store(PIN_KEY, JSON.stringify(keys));

/** Pinned rows first, each group in the order it came in. */
export const pinnedFirst = (rows: readonly ThreadRowView[], pins: readonly string[]): ThreadRowView[] => [
  ...rows.filter((r) => pins.includes(r.topic.key)),
  ...rows.filter((r) => !pins.includes(r.topic.key)),
];

/** How many rows show before "Show all". */
export const VISIBLE_ROWS = 8;

/** Local midnight seven days ago to the local end of the day seven days ahead. */
export function threadsWindow(now: number): { start: number; end: number } {
  const day = (offset: number) => {
    const d = new Date(now);
    d.setHours(0, 0, 0, 0);
    d.setDate(d.getDate() + offset);
    return d.getTime();
  };
  return { start: day(-7), end: day(8) - 1 };
}

/** `YYYY-MM-DD` as a local date. */
export function localDate(day: string): Date {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d);
}

/** Days from today: negative is the past. Whole days, across a clock change too. */
export function dayOffset(day: string, now: number): number {
  const today = new Date(now);
  today.setHours(0, 0, 0, 0);
  return Math.round((localDate(day).getTime() - today.getTime()) / 86_400_000);
}

export const LANE_SPAN = 7;
/** The part of the lane's width one day takes; today is in the middle. */
export const DAY_STEP = 6.6;
export const lanePosition = (offset: number): number => 50 + Math.max(-LANE_SPAN, Math.min(LANE_SPAN, offset)) * DAY_STEP;

export interface PlacedMark {
  mark: ThreadMarkView;
  offset: number;
  /** Which of its day's marks this is, centred on zero, so marks of one day sit side by side. */
  nudge: number;
  /** Kept below about 700 px: the last contact, today and the next date. */
  narrow: boolean;
}

export function placeMarks(marks: readonly ThreadMarkView[], now: number): PlacedMark[] {
  const offsets = marks.map((mark) => dayOffset(mark.day, now));
  const contact = Math.max(...marks.map((m, i) => (offsets[i] < 0 && (m.kind === "meeting" || m.kind === "email") ? offsets[i] : -Infinity)));
  const next = Math.min(...offsets.filter((o) => o > 0));
  // One mark each, as on the Mac: the newest contact before today, and the first date ahead.
  const contactAt = marks.reduce((at, m, i) => (offsets[i] === contact && (m.kind === "meeting" || m.kind === "email") ? i : at), -1);
  const nextAt = offsets.indexOf(next);
  const seen = new Map<number, number>();
  return marks.map((mark, i) => {
    const offset = offsets[i];
    const index = seen.get(offset) ?? 0;
    seen.set(offset, index + 1);
    const total = offsets.filter((o) => o === offset).length;
    return { mark, offset, nudge: index - (total - 1) / 2, narrow: offset === 0 || i === nextAt || i === contactAt };
  });
}

export const shortDay = (date: Date, locale: string): string => date.toLocaleDateString(locale, { weekday: "short", month: "short", day: "numeric" });

export function markKindName(kind: ThreadMarkView["kind"]): string {
  switch (kind) {
    case "meeting":
      return t("Meeting");
    case "screen_work":
      return t("Screen work");
    case "email":
      return t("Email");
    case "note":
      return t("Note");
    case "next_meeting":
      return t("Coming meeting");
    case "due":
      return t("Due");
  }
}

export const MARK_KINDS: readonly ThreadMarkView["kind"][] = ["meeting", "screen_work", "email", "note", "next_meeting", "due"];

/** "Meeting: Weekly call, Wed, Jan 6": the hover help and the spoken name. */
export function markName(mark: ThreadMarkView, locale: string): string {
  const kind = markKindName(mark.kind);
  const day = shortDay(localDate(mark.day), locale);
  return mark.count > 1 ? t("{kind}: {count}, {day}", { kind, count: mark.count, day }) : t("{kind}: {title}, {day}", { kind, title: mark.title, day });
}

/** The word at the end of a row. A word always goes with the color. */
export function statusText(row: ThreadRowView, locale: string, now: number): string {
  switch (row.status) {
    case "overdue":
      return t("{count} overdue", { count: Math.max(1, row.overdue) });
    case "due_soon":
      return row.dueDate ? t("Due {day}", { day: localDate(row.dueDate).toLocaleDateString(locale, { weekday: "short" }) }) : t("Due");
    case "waiting":
      return t("Waiting on them");
    case "on_track":
      return t("On track");
    case "quiet": {
      if (row.quietHereOnly) return t("Quiet on this computer");
      const since = row.lastActivityUnixMs;
      const days = row.quietDays ?? (since == null ? 10 : Math.floor((now - since) / 86_400_000));
      return t("Quiet {count} days", { count: days });
    }
  }
}

/** The row as one sentence, for a screen reader. */
export function rowSentence(row: ThreadRowView, locale: string, now: number): string {
  let text = t("{name}. {status}. You owe {mine}, owed to you {owed}.", {
    name: row.topic.name,
    status: statusText(row, locale, now),
    mine: row.youOwe,
    owed: row.owedToYou,
  });
  if (row.nextMeeting) {
    const start = new Date(row.nextMeeting.startUnixMs);
    const time = start.toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
    const today = start.toDateString() === new Date(now).toDateString();
    text += ` ${t("Next meeting {when}.", { when: today ? time : `${shortDay(start, locale)} ${time}` })}`;
  }
  return row.excluded ? `${text} ${t("Not sent to hosted AI")}.` : text;
}

export function kindLabel(kind: string | null | undefined, word: WorkWord): string | null {
  switch (kind) {
    case "customer":
      return customerKindLabel(word);
    case "product":
      return t("Product");
    case "project":
      return t("Project");
    case "subject":
      return t("Subject");
    default:
      return null;
  }
}

/** "with Dana, Lee +2"; null with nobody to name. */
export function withPeople(names: readonly string[]): string | null {
  if (names.length === 0) return null;
  const first = names.slice(0, 2).join(", ");
  return names.length > 2 ? t("with {names} +{count}", { names: first, count: names.length - 2 }) : t("with {names}", { names: first });
}

/** Right is later in time, except in a right-to-left language, where the lane is mirrored. */
export const arrowStep = (key: "ArrowLeft" | "ArrowRight", rightToLeft: boolean): 1 | -1 => ((key === "ArrowRight") !== rightToLeft ? 1 : -1);
