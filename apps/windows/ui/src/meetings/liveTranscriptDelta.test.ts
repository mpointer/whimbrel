import { describe, expect, it } from "vitest";
import type { LiveTranscriptView } from "../generated/types";
import { liveCursor, mergeLive, pollLiveTranscript } from "./liveTranscriptModel";

const line = (rowId: number, startCs: number, text = "x") => ({ id: -rowId, speaker: "Me", startCs, text });
const whole = (lines: ReturnType<typeof line>[]): LiveTranscriptView => ({ enabled: true, lines, delta: false, total: lines.length });
const delta = (lines: ReturnType<typeof line>[], total: number): LiveTranscriptView => ({ enabled: true, lines, delta: true, total });

describe("live transcript deltas", () => {
  it("takes the largest row id as the cursor, 0 for an empty pane, nothing before a first load", () => {
    expect(liveCursor(null)).toBeUndefined();
    expect(liveCursor({ enabled: false, lines: [], delta: false, total: 0 })).toBeUndefined();
    expect(liveCursor(whole([]))).toBe(0);
    expect(liveCursor(whole([line(3, 0), line(7, 100), line(5, 50)]))).toBe(7);
  });

  it("adds a delta in transcript order and keeps the whole count", () => {
    const held = whole([line(1, 0), line(2, 300)]);
    const { view, gap } = mergeLive(held, delta([line(3, 150), line(4, 400)], 4));
    expect(gap).toBe(false);
    expect(view.lines.map((l) => -l.id)).toEqual([1, 3, 2, 4]);
    expect(view.delta).toBe(false);
    expect(view.total).toBe(4);
  });

  it("returns the held view itself when nothing is new", () => {
    const held = whole([line(1, 0)]);
    expect(mergeLive(held, delta([], 1)).view).toBe(held);
  });

  it("does not add a line twice", () => {
    const held = whole([line(1, 0), line(2, 100)]);
    const { view, gap } = mergeLive(held, delta([line(2, 100), line(3, 200)], 3));
    expect(gap).toBe(false);
    expect(view.lines).toHaveLength(3);
  });

  it("reports a gap when the count does not add up", () => {
    const held = whole([line(1, 0), line(2, 100)]);
    expect(mergeLive(held, delta([line(5, 500)], 4)).gap).toBe(true);
    expect(mergeLive(held, delta([], 1)).gap).toBe(true);
    expect(mergeLive(null, delta([line(1, 0)], 1)).gap).toBe(true);
  });

  it("takes a whole transcript as it is", () => {
    const next = whole([line(1, 0)]);
    expect(mergeLive(whole([line(9, 0)]), next)).toEqual({ view: next, gap: false });
  });

  it("fetches everything first, then only what is newer, then everything again on a gap", async () => {
    const calls: Array<number | undefined> = [];
    const answers = [whole([line(1, 0), line(2, 100)]), delta([line(3, 200)], 3), delta([], 1), whole([line(9, 0)])];
    const call = async (_id: number, after?: number) => {
      calls.push(after);
      return answers.shift()!;
    };
    const first = await pollLiveTranscript(1, null, call);
    expect(first.lines).toHaveLength(2);
    const second = await pollLiveTranscript(1, first, call);
    expect(second.lines).toHaveLength(3);
    // The shell now says one line in all (a trim): ask again without a cursor.
    const third = await pollLiveTranscript(1, second, call);
    expect(third.lines.map((l) => -l.id)).toEqual([9]);
    expect(calls).toEqual([undefined, 2, 3, undefined]);
  });
});
