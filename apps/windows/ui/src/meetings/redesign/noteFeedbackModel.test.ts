import { describe, expect, it } from "vitest";
import { noteFeedbackShown, noteFollowUp, SMALL_LOCAL_PROVIDER } from "./noteFeedbackModel";

const base = { settled: false, justAnswered: false, mode: "note" as const, state: "ready", aiWrote: true, editing: false };

describe("the line after an answer", () => {
  const v = { rating: "notGood" as const, provider: "anthropic", canRegenerate: true, mailUrl: "mailto:x" };

  it("offers Regenerate after Not good when the transcript is here", () => {
    expect(noteFollowUp(v)).toEqual({ regenerate: true, strongerModel: false, email: true });
    expect(noteFollowUp({ ...v, canRegenerate: false }).regenerate).toBe(false);
  });

  it("suggests a stronger model only when the small local model wrote the summary", () => {
    expect(noteFollowUp({ ...v, provider: SMALL_LOCAL_PROVIDER }).strongerModel).toBe(true);
    expect(noteFollowUp({ ...v, provider: "ollama" }).strongerModel).toBe(false);
    expect(noteFollowUp({ ...v, provider: null }).strongerModel).toBe(false);
  });

  it("offers only the email after Good, and the email only once its text is ready", () => {
    expect(noteFollowUp({ ...v, rating: "good", provider: SMALL_LOCAL_PROVIDER })).toEqual({ regenerate: false, strongerModel: false, email: true });
    expect(noteFollowUp({ ...v, mailUrl: null }).email).toBe(false);
  });
});

describe("How is this summary?", () => {
  it("is asked on a finished note Whimbrel wrote", () => {
    expect(noteFeedbackShown(base)).toBe("ask");
  });

  it("is not asked where there is nothing to judge", () => {
    expect(noteFeedbackShown({ ...base, aiWrote: false })).toBeNull();
    expect(noteFeedbackShown({ ...base, editing: true })).toBeNull();
    expect(noteFeedbackShown({ ...base, mode: "transcript" })).toBeNull();
    expect(noteFeedbackShown({ ...base, state: "processing" })).toBeNull();
    expect(noteFeedbackShown({ ...base, state: "failed" })).toBeNull();
  });

  it("is asked once per meeting, and not before the PC has said", () => {
    expect(noteFeedbackShown({ ...base, settled: true })).toBeNull();
    expect(noteFeedbackShown({ ...base, settled: null })).toBeNull();
  });

  it("thanks right after an answer", () => {
    expect(noteFeedbackShown({ ...base, settled: true, justAnswered: true })).toBe("thanks");
  });
});
