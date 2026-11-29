// "How are these notes? Good / Not good" at the foot of a finished note (the Mac's WNoteFeedbackLog.shown).
// Asked once per meeting on a note Whimbrel wrote: answered or hidden on this PC settles it. The answers stay
// on this PC (src-tauri's note_feedback, a settings key settings sync does not list).

export type NoteRating = "good" | "notGood";

/** What the foot of the note shows: the question, a short thanks right after an answer, or nothing. */
export type NoteFeedbackShown = "ask" | "thanks" | null;

export function noteFeedbackShown(v: {
  /** Null until the PC has said whether this meeting is settled: nothing is drawn meanwhile. */
  settled: boolean | null;
  justAnswered: boolean;
  mode: "note" | "transcript";
  state: string;
  aiWrote: boolean;
  editing: boolean;
}): NoteFeedbackShown {
  if (v.mode !== "note" || v.editing || v.state !== "ready") return null;
  if (v.justAnswered) return "thanks";
  if (!v.aiWrote || v.settled !== false) return null;
  return "ask";
}
