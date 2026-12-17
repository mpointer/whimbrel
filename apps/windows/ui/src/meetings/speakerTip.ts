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

/** The guessed speakers a "Confirm all names" confirms: one per speaker, each as the person it is shown as. None when the
 *  meeting's speakers cannot be named here. */
export function guessesToConfirm(
  lines: readonly { guess: boolean; personKey?: string | null; speakerId?: number | null }[],
  canName: boolean,
): { speakerId: number; personKey: string }[] {
  if (!canName) return [];
  const out: { speakerId: number; personKey: string }[] = [];
  for (const l of lines) {
    if (l.guess && l.personKey && l.speakerId != null && !out.some((g) => g.speakerId === l.speakerId)) {
      out.push({ speakerId: l.speakerId, personKey: l.personKey });
    }
  }
  return out;
}

/** How many people those guesses name: two speakers guessed as one person count once. */
export function guessedNameCount(guesses: readonly { personKey: string }[]): number {
  return new Set(guesses.map((g) => g.personKey)).size;
}

/** Confirms the guesses one after another and stops at the first failure, so a later speaker is never sent after an
 *  error. Says how many were saved and the error, if any: a failure part way still leaves the earlier ones confirmed, and
 *  the caller reads the names again either way (issue 1284, PC check). */
export async function confirmGuesses(
  guesses: readonly { speakerId: number; personKey: string }[],
  confirm: (speakerId: number, personKey: string) => Promise<unknown>,
): Promise<{ confirmed: number; error?: unknown }> {
  let confirmed = 0;
  for (const g of guesses) {
    try {
      await confirm(g.speakerId, g.personKey);
    } catch (error) {
      return { confirmed, error };
    }
    confirmed += 1;
  }
  return { confirmed };
}
