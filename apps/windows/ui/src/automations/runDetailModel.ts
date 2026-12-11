import type { RunDetail, RunEvent } from "../generated/types";

// A history row's full result (#1184), apart from the component. The backend reads it from the
// run's output (`run_detail` in src-tauri's commands/routines.rs); this decides what the open row shows.

/** The full text, when it says more than the summary line the row already shows. */
export function detailText(detail: RunDetail | null | undefined, summary: string): string | null {
  const text = detail?.text ?? "";
  return text !== "" && text !== summary.trim() ? text : null;
}

/** Whether opening the row shows anything past its summary line. */
export function detailAddsTo(detail: RunDetail | null | undefined, summary: string): boolean {
  if (!detail) return false;
  return detail.openLoops.length > 0 || detail.events.length > 0 || detailText(detail, summary) !== null;
}

const CLOCK: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };

/** One of today's events: its start time, then its title. */
export const eventLine = (event: RunEvent, locale: string): string => `${new Date(event.startUnixMs).toLocaleTimeString(locale, CLOCK)}  ${event.title}`;
