// The shell's keyboard shortcuts on Windows, redesign flag on only: Ctrl+1 to Ctrl+8 for the eight sections, in the order of the sidebar
// (owner decision, 2026-11-29; the Mac's `WhimbrelTab.goKey` uses the same numbers with Command), and Ctrl+K for the search field.

import type { TabId } from "../../tabs";

/** The Ctrl+number of each section, in sidebar order. Notes sits after Meetings and takes 9, so the eight people know stay as they are. */
export const SECTION_KEY: Readonly<Record<TabId, number>> = { today: 1, meetings: 2, library: 3, topics: 4, conversations: 5, automations: 6, integrations: 7, settings: 8, notes: 9 };

export type ShortcutAction = { kind: "section"; id: TabId } | { kind: "search" };

export interface KeyLike {
  key: string;
  ctrlKey: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
}

/** What a key press asks for. Only plain Ctrl (not Ctrl+Alt, Ctrl+Shift or Meta) with 1 to 9 or K. */
export function shortcutOf(e: KeyLike, order: readonly TabId[]): ShortcutAction | null {
  if (!e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return null;
  if (e.key === "k" || e.key === "K") return { kind: "search" };
  if (/^[1-9]$/.test(e.key)) {
    const id = order.find((each) => SECTION_KEY[each] === Number(e.key));
    return id ? { kind: "section", id } : null;
  }
  return null;
}

export type LiveShortcut = "pause" | "mark";

/** The live meeting's two keys, redesign flag on only: Ctrl+Shift+P pauses or resumes the recording, Ctrl+Shift+M marks a
 *  moment. (Ctrl+M alone would clash with Minimize on the Mac, so both OSes use Shift.) */
export function liveShortcutOf(e: KeyLike): LiveShortcut | null {
  if (!e.ctrlKey || !e.shiftKey || e.metaKey || e.altKey) return null;
  const key = e.key.toLowerCase();
  return key === "p" ? "pause" : key === "m" ? "mark" : null;
}

/** Ctrl+Shift+N: a new note, from any section. */
export const isNewNoteKey = (e: KeyLike): boolean => e.ctrlKey && !!e.shiftKey && !e.metaKey && !e.altKey && e.key.toLowerCase() === "n";

/** "Ctrl+1" for the sidebar's hint on a section. */
export const shortcutHint = (id: TabId): string => `Ctrl+${SECTION_KEY[id]}`;
