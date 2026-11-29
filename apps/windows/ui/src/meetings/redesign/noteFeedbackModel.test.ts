import { describe, expect, it } from "vitest";
import { noteFeedbackShown } from "./noteFeedbackModel";

const base = { settled: false, justAnswered: false, mode: "note" as const, state: "ready", aiWrote: true, editing: false };

describe("How are these notes?", () => {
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
