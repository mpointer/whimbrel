// Autosave: typing without a pause still saves, and saves reach the shell one at a time, in the order they were made.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAutosave } from "./Workspace";
import liveSource from "./redesign/LiveMeeting.tsx?raw";
import noteDataSource from "./redesign/useNoteData.ts?raw";

// The hooks useAutosave uses, with effect cleanups, for one component instance.
const hooks = vi.hoisted(() => {
  type Slot = { ref?: { current: unknown }; deps?: unknown[]; cleanup?: void | (() => void) };
  const state = { slots: [] as Slot[], next: 0 };
  const slot = () => (state.slots[state.next++] ??= {});
  return {
    state,
    useRef: (init: unknown) => (slot().ref ??= { current: init }),
    useCallback: (fn: unknown) => ((slot().ref ??= { current: fn }).current),
    useEffect: (fn: () => void | (() => void), deps: unknown[]) => {
      const s = slot();
      if (s.deps && deps.every((d, i) => Object.is(d, s.deps![i]))) return;
      s.cleanup?.();
      s.deps = deps;
      s.cleanup = fn();
    },
  };
});
vi.mock("react", async (actual) => ({ ...(await actual<typeof import("react")>()), useRef: hooks.useRef, useCallback: hooks.useCallback, useEffect: hooks.useEffect }));

type Save = (value: string) => Promise<unknown>;
const stored = { current: "" as string | null };
const onError = vi.fn();
const render = (value: string | null, save: Save) => {
  hooks.state.next = 0;
  return useAutosave(value, save, onError, stored);
};

/** A save that finishes only when the test says so. */
function slowSave() {
  const started: string[] = [];
  const done: { resolve: () => void; reject: (e: Error) => void }[] = [];
  const save: Save = (value) => {
    started.push(value);
    return new Promise<void>((resolve, reject) => done.push({ resolve, reject }));
  };
  return { save, started, done };
}

const tick = (ms: number) => vi.advanceTimersByTimeAsync(ms);

describe("autosave", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    hooks.state.slots = [];
    stored.current = "";
    onError.mockClear();
  });
  afterEach(() => vi.useRealTimers());

  it("saves once, after a second and a half of quiet", async () => {
    const save = vi.fn(async () => {});
    render("a", save);
    await tick(1_499);
    expect(save).not.toHaveBeenCalled();
    await tick(1);
    await tick(20_000);
    expect(save.mock.calls).toEqual([["a"]]);
  });

  it("saves every few seconds while the typing never pauses", async () => {
    const save = vi.fn(async (_: string) => {});
    let typed = "";
    for (let i = 0; i < 20; i++) {
      typed += "x";
      render(typed, save);
      await tick(500);
    }
    expect(save.mock.calls.map(([v]) => v.length)).toEqual([10, 20]);
  });

  it("starts no save while one is running, and keeps their order", async () => {
    const { save, started, done } = slowSave();
    render("one", save);
    await tick(1_500);
    render("two", save);
    await tick(1_500);
    expect(started).toEqual(["one"]);
    done[0].resolve();
    await tick(0);
    expect(started).toEqual(["one", "two"]);
  });

  it("reports a failed save and goes on to the next", async () => {
    const { save, started, done } = slowSave();
    render("one", save);
    await tick(1_500);
    render("two", save);
    await tick(1_500);
    done[0].reject(new Error("disk full"));
    await tick(0);
    expect(onError).toHaveBeenCalledWith("Error: disk full");
    expect(started).toEqual(["one", "two"]);
  });

  it("saves to the meeting the text was typed in, even when the save had to wait", async () => {
    const first = slowSave();
    const other = slowSave();
    render("one", first.save);
    await tick(1_500);
    render("two", first.save);
    await tick(1_500);
    // Another meeting is picked while "two" still waits.
    render(null, other.save);
    first.done[0].resolve();
    await tick(0);
    expect(first.started).toEqual(["one", "two"]);
    expect(other.started).toEqual([]);
  });

  it("drops a pending save when the value is cleared", async () => {
    const save = vi.fn(async () => {});
    render("a", save);
    await tick(1_000);
    render(null, save);
    await tick(20_000);
    expect(save).not.toHaveBeenCalled();
  });

  it("makes a last save on the way out wait its turn", async () => {
    const { save, started, done } = slowSave();
    const saveInTurn = render("one", save);
    await tick(1_500);
    void saveInTurn(() => save("last"));
    await tick(0);
    expect(started).toEqual(["one"]);
    done[0].resolve();
    await tick(0);
    expect(started).toEqual(["one", "last"]);
  });

  it.each([
    ["LiveMeeting", liveSource, ["saveNotesInTurn("]],
    ["useNoteData", noteDataSource, ["saveNotesInTurn(", "saveSummaryInTurn("]],
  ])("is what %s uses for its last save", (_name, source, calls) => {
    for (const call of calls) expect(source).toContain(call);
  });
});
