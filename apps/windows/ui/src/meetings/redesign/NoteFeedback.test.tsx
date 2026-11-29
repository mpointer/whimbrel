import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { NoteFeedback } from "./NoteFeedback";
import finishedNote from "./FinishedNote.tsx?raw";

describe("the feedback row", () => {
  it("asks with two answers and a way to close it", () => {
    const html = renderToStaticMarkup(<NoteFeedback shown="ask" onRate={() => {}} onHide={() => {}} />);
    expect(html).toContain("How are these notes?");
    expect(html).toContain(">Good<");
    expect(html).toContain(">Not good<");
    expect(html).toContain(">Hide<");
    expect(html).toContain('role="group"');
  });

  it("says the answer stays on this PC, and draws nothing when not asked", () => {
    expect(renderToStaticMarkup(<NoteFeedback shown="thanks" onRate={() => {}} onHide={() => {}} />)).toContain("Thanks. Your answer stays on this PC.");
    expect(renderToStaticMarkup(<NoteFeedback shown={null} onRate={() => {}} onHide={() => {}} />)).toBe("");
  });

  it("logs the model that wrote the summary on screen", () => {
    expect(finishedNote).toContain("noteFeedbackRecord(meetingId, rating, view.summaryModel ?? null, view.summaryProvider ?? null)");
  });
});
