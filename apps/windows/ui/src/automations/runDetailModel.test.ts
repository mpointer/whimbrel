import { describe, expect, it } from "vitest";
import type { RunDetail } from "../generated/types";
import { detailAddsTo, detailText, eventLine } from "./runDetailModel";

const detail = (over: Partial<RunDetail> = {}): RunDetail => ({ text: "", openLoops: [], events: [], ...over });

describe("run detail", () => {
  it("shows the text only when it says more than the summary line", () => {
    expect(detailText(detail({ text: "Two meetings today." }), "Two meetings today.")).toBeNull();
    expect(detailText(detail({ text: "Two meetings today." }), "  Two meetings today.\n")).toBeNull();
    expect(detailText(detail({ text: "Two meetings today. Then a long day." }), "Two meetings today.")).toBe("Two meetings today. Then a long day.");
    expect(detailText(detail(), "Anything")).toBeNull();
    expect(detailText(null, "Anything")).toBeNull();
  });

  it("adds to the row with open loops, events or more text", () => {
    expect(detailAddsTo(undefined, "x")).toBe(false);
    expect(detailAddsTo(detail({ text: "x" }), "x")).toBe(false);
    expect(detailAddsTo(detail({ text: "x", openLoops: ["Call Sam"] }), "x")).toBe(true);
    expect(detailAddsTo(detail({ events: [{ title: "Standup", startUnixMs: 0 }] }), "x")).toBe(true);
    expect(detailAddsTo(detail({ text: "longer" }), "x")).toBe(true);
  });

  it("puts an event's start time before its title", () => {
    const start = new Date(2026, 9, 8, 9, 30).getTime();
    expect(eventLine({ title: "Standup", startUnixMs: start }, "en-US")).toBe("9:30 AM  Standup");
  });
});
