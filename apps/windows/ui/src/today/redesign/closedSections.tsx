// Which sections of Home the person closed (issue 1403), kept on this computer only, and the header that closes one.
// Only with the client threads switch on.

import { useState } from "react";
import { WIcon } from "../../system";

export const THREADS_SECTION = "clients.threads";
export const NOTES_SECTION = "notes.recent";
const KEY = "whimbrel.home.closedSections";

export function closedSections(): string[] {
  try {
    const kept: unknown = JSON.parse(window.localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(kept) ? kept.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

const flipped = (ids: string[], id: string) => (ids.includes(id) ? ids.filter((k) => k !== id) : [...ids, id]);

/** Closes the section, or opens it again, and gives what is closed now. Reads first, so two parts of Home never undo each other.
 *  When nothing can be kept, it goes by `shown`, what is closed on screen, so the section still closes and opens for this visit. */
export function toggleSection(id: string, shown: string[]): string[] {
  const next = flipped(closedSections(), id);
  try {
    window.localStorage.setItem(KEY, JSON.stringify(next));
    return next;
  } catch {
    return flipped(shown, id);
  }
}

export function useClosedSections(): { isClosed: (id: string) => boolean; toggle: (id: string) => void } {
  const [closed, setClosed] = useState(closedSections);
  return { isClosed: (id) => closed.includes(id), toggle: (id) => setClosed(toggleSection(id, closed)) };
}

/** Goes inside a section's heading. `count` is a plain number, shown while the section is closed. */
export function FoldButton({ words, closed, count, onToggle }: { words: string; closed: boolean; count?: number; onToggle: () => void }) {
  return (
    <button type="button" className="th-fold" aria-expanded={!closed} onClick={onToggle}>
      <WIcon name="chevron" size={14} />
      <span>{words}</span>
      {closed && count != null ? <small>{count}</small> : null}
    </button>
  );
}
