import { useCallback, useState } from "react";

// The first-time tip above a transcript ("Click a speaker's name to confirm or fix it…"): shown until the person
// has confirmed or fixed their first speaker on this device, then never again. Per device, so localStorage and
// never synced; storage can be missing or throw, so every use is guarded (the tip then shows each session).

export const SPEAKER_TIP_KEY = "speakerNamingTipDone";

type Store = Pick<Storage, "getItem" | "setItem">;

function storeOf(): Store | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/** Show the tip while at least one line has a speaker the person can name, and none was ever confirmed or fixed. */
export function speakerTipShown(turns: readonly { speakerId?: number | null }[], canName: boolean, done: boolean): boolean {
  return !done && canName && turns.some((turn) => turn.speakerId != null);
}

export function readSpeakerTipDone(store: Store | null = storeOf()): boolean {
  try {
    return store?.getItem(SPEAKER_TIP_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeSpeakerTipDone(store: Store | null = storeOf()): void {
  try {
    store?.setItem(SPEAKER_TIP_KEY, "1");
  } catch {
    // Nothing to remember it in: the tip shows again next time.
  }
}

/** Whether the tip is retired, and how to retire it (when a speaker is confirmed or fixed). */
export function useSpeakerTipDone(): [boolean, () => void] {
  const [done, setDone] = useState(() => readSpeakerTipDone());
  const markDone = useCallback(() => {
    writeSpeakerTipDone();
    setDone(true);
  }, []);
  return [done, markDone];
}

/** A transcript line labeled "Others": call audio core could not split into voices, so it cannot be named. */
export function isOthersLine(line: { speaker: string; label: string }): boolean {
  return line.speaker === "Others" && line.label === line.speaker;
}
