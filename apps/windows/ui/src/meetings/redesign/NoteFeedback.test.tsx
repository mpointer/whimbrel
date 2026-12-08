import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { NoteFeedback } from "./NoteFeedback";
import finishedNote from "./FinishedNote.tsx?raw";

describe("the feedback row", () => {
  it("asks with two answers and a way to close it", () => {
    const html = renderToStaticMarkup(<NoteFeedback shown="ask" onRate={() => {}} onHide={() => {}} />);
    expect(html).toContain("How is this summary?");
    expect(html).toContain(">Good<");
    expect(html).toContain(">Not good<");
    expect(html).toContain(">Hide<");
    expect(html).toContain('role="group"');
  });

  it("says the answer stays on this PC, and draws nothing when not asked", () => {
    expect(renderToStaticMarkup(<NoteFeedback shown="thanks" onRate={() => {}} onHide={() => {}} />)).toContain("Thanks. Your answer stays on this PC.");
    expect(renderToStaticMarkup(<NoteFeedback shown={null} onRate={() => {}} onHide={() => {}} />)).toBe("");
  });

  it("after Not good on a small local model's note it offers Regenerate, a stronger model and the email, and a way to close", () => {
    const followUp = { regenerate: true, strongerModel: true, email: true };
    const html = renderToStaticMarkup(<NoteFeedback shown="thanks" followUp={followUp} onRate={() => {}} onHide={() => {}} />);
    expect(html).toContain("Thanks. Your answer stays on this PC.");
    expect(html).toContain(">Regenerate summary<");
    expect(html).toContain("A stronger model usually writes better summaries.");
    expect(html).toContain(">Choose a model<");
    expect(html).toContain(">Email us about this<");
    expect(html).toContain(">Hide<");
  });

  it("offers only what applies", () => {
    const html = renderToStaticMarkup(<NoteFeedback shown="thanks" followUp={{ regenerate: false, strongerModel: false, email: true }} onRate={() => {}} onHide={() => {}} />);
    expect(html).not.toContain("Regenerate");
    expect(html).not.toContain("stronger model");
    expect(html).toContain(">Email us about this<");
  });

  it("opens the email only from its button", () => {
    expect(finishedNote).toContain("recapOpenMail(feedbackMail)");
  });

  it("logs the model that wrote the summary on screen", () => {
    expect(finishedNote).toContain("noteFeedbackRecord(meetingId, rating, view.summaryModel ?? null, view.summaryProvider ?? null)");
  });
});
