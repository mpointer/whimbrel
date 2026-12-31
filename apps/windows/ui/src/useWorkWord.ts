// The stored word for the work the person tracks, and the client threads switch, read once for every screen that shows the
// word (issue 1403). The sentences are in workWord.ts.

import { useEffect, useSyncExternalStore } from "react";
import { clientThreadsEnabled, workWordGet, workWordSet } from "./api";
import type { WorkWord as StoredWord } from "./generated/types";
import { workWord, type WorkWord } from "./workWord";

interface State {
  stored: StoredWord | null;
  on: boolean;
}

let state: State = { stored: null, on: false };
const listeners = new Set<() => void>();
const get = () => state;
const put = (next: Partial<State>) => {
  state = { ...state, ...next };
  listeners.forEach((l) => l());
};
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

/** Counts the writes, so a read that began before one cannot bring the old word back. */
let writes = 0;

/** Reads the word again. Nothing says that a settings sync changed it, so Home asks each time it reads its list again. */
export function refreshWorkWord(): void {
  const before = writes;
  Promise.resolve()
    .then(() => Promise.all([workWordGet(), clientThreadsEnabled()]))
    .then(
      ([stored, on]) => put(before === writes ? { stored, on: on === true } : { on: on === true }),
      () => {},
    );
}

/** What is stored and the switch. Read again when the window is focused, because another device can change the word. */
export function useStoredWorkWord(): State {
  const now = useSyncExternalStore(subscribe, get, get);
  useEffect(() => {
    refreshWorkWord();
    window.addEventListener("focus", refreshWorkWord);
    return () => window.removeEventListener("focus", refreshWorkWord);
  }, []);
  return now;
}

/** The word with its sentences. `on` is for a screen that is drawn only with the switch on, so it needs no answer first. */
export function useWorkWord(on?: boolean): WorkWord {
  const now = useStoredWorkWord();
  return workWord(now.stored, on ?? now.on);
}

/** The word as last read, for plain functions. A screen that shows it also calls `useWorkWord`, to be drawn again. */
export const currentWorkWord = (): WorkWord => workWord(state.stored, state.on);

/** Shown at once; a save that fails puts the old word back and rejects. */
export async function saveWorkWord(next: StoredWord): Promise<void> {
  const before = state.stored;
  const mine = ++writes;
  put({ stored: next });
  try {
    const saved = await workWordSet(next);
    if (mine === writes) put({ stored: saved });
  } catch (e) {
    if (mine === writes) put({ stored: before });
    throw e;
  }
}

/** For tests. */
export function resetWorkWord(next: Partial<State> = {}): void {
  put({ stored: null, on: false, ...next });
}
