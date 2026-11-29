import type { LiveTranscriptView } from "../generated/types";

/** How often the live transcript pane reloads while a meeting records. */
export const LIVE_POLL_MS = 5_000;

/** A live line's time from the start of the recording: "4:05", or "1:02:09" past an hour. */
export function liveClock(startCs: number): string {
  const total = Math.max(0, Math.floor(startCs / 100));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/**
 * Whether the pane should follow new lines down: only when the reader is already at (or
 * within a line of) the bottom, so scrolling back to reread isn't yanked away.
 */
export function followsNewLines(box: { scrollTop: number; clientHeight: number; scrollHeight: number }): boolean {
  return box.scrollHeight - box.scrollTop - box.clientHeight < 40;
}

/**
 * The largest stored row id among the lines held, which the shell takes as `afterId`. A line's `id` is the negated
 * row id (so a citation to it never collides with a real segment). 0 when the pane is on but empty: everything is
 * newer than that. `undefined` when there is nothing to build on, so the whole transcript is fetched.
 */
export function liveCursor(view: LiveTranscriptView | null): number | undefined {
  if (!view || !view.enabled) return undefined;
  return view.lines.reduce((top, line) => Math.max(top, -line.id), 0);
}

/**
 * Folds a poll's answer into what is held. A whole transcript replaces it. A delta is added in transcript order
 * (start time, then row id); when the count then does not match the shell's `total`, a line was removed or missed
 * (a trim, a clear), and `gap` says to fetch the whole transcript. With nothing new the held view is returned
 * itself, so the pane does not render again.
 */
export function mergeLive(held: LiveTranscriptView | null, next: LiveTranscriptView): { view: LiveTranscriptView; gap: boolean } {
  if (!next.delta || !next.enabled) return { view: next, gap: false };
  if (!held || !held.enabled) return { view: next, gap: true };
  const known = new Set(held.lines.map((line) => line.id));
  const added = next.lines.filter((line) => !known.has(line.id));
  const count = held.lines.length + added.length;
  if (count !== next.total) return { view: next, gap: true };
  if (added.length === 0) return { view: held, gap: false };
  const lines = [...held.lines, ...added].sort((a, b) => a.startCs - b.startCs || b.id - a.id);
  return { view: { enabled: true, lines, delta: false, total: count }, gap: false };
}

/**
 * One poll: only what is new when something is held, the whole transcript on the first load and whenever the
 * delta shows a gap. Resolves to the view to show (`held` itself when nothing changed).
 */
export async function pollLiveTranscript(
  meetingId: number,
  held: LiveTranscriptView | null,
  call: (id: number, afterId?: number) => Promise<LiveTranscriptView>,
): Promise<LiveTranscriptView> {
  const cursor = liveCursor(held);
  if (cursor === undefined) return call(meetingId);
  const merged = mergeLive(held, await call(meetingId, cursor));
  return merged.gap ? call(meetingId) : merged.view;
}
