// "How is this summary? Good / Not good" at the foot of a finished note (the Mac's WNoteFeedbackLog.shown).
// Asked once per meeting on a note Whimbrel wrote: answered or hidden on this PC settles it. The answers stay
// on this PC (src-tauri's note_feedback, a settings key settings sync does not list). The core also stores each answer
// with the summary's facts and no text; the person may open an email about it from the line after the answer, and sends it.

export type NoteRating = "good" | "notGood";

/** What the foot of the note shows: the question, a short thanks right after an answer, or nothing. */
export type NoteFeedbackShown = "ask" | "thanks" | null;

/** The provider the core names for the small downloadable model (llm::Provider::Local). Ollama models are the person's own choice and size. */
export const SMALL_LOCAL_PROVIDER = "local";

/** What the line after an answer offers: Regenerate and a stronger model after Not good, and the email after either answer. */
export interface NoteFollowUp {
  regenerate: boolean;
  strongerModel: boolean;
  email: boolean;
}

export function noteFollowUp(v: { rating: NoteRating; provider: string | null; canRegenerate: boolean; mailUrl: string | null }): NoteFollowUp {
  const notGood = v.rating === "notGood";
  return { regenerate: notGood && v.canRegenerate, strongerModel: notGood && v.provider === SMALL_LOCAL_PROVIDER, email: v.mailUrl !== null };
}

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
