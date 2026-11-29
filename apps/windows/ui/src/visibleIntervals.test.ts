import { describe, expect, it, vi } from "vitest";
import { installVisibleIntervals, type TimerHost } from "./visibleIntervals";

/** A window with a hand-turned clock and timers, and a document that can hide. */
function fakeHost() {
  let clock = 0;
  let nextRaw = 1;
  const timers = new Map<number, { fn: () => void; ms: number }>();
  const listeners = new Set<() => void>();
  const doc = {
    hidden: false,
    addEventListener: (_: string, l: () => void) => void listeners.add(l),
    removeEventListener: (_: string, l: () => void) => void listeners.delete(l),
  };
  const host: TimerHost = {
    setInterval: ((fn: () => void, ms: number) => {
      const id = nextRaw++;
      timers.set(id, { fn, ms });
      return id;
    }) as TimerHost["setInterval"],
    clearInterval: (id) => void timers.delete(id as number),
    document: doc as unknown as TimerHost["document"],
    now: () => clock,
  };
  return {
    host,
    timers,
    advance: (ms: number) => void (clock += ms),
    setHidden: (hidden: boolean) => {
      doc.hidden = hidden;
      listeners.forEach((l) => l());
    },
    fire: () => timers.forEach((t) => t.fn()),
  };
}

describe("installVisibleIntervals", () => {
  it("runs an interval while the window shows", () => {
    const w = fakeHost();
    installVisibleIntervals(w.host);
    const poll = vi.fn();
    w.host.setInterval(poll, 5000);
    w.fire();
    expect(poll).toHaveBeenCalledTimes(1);
  });

  it("stops every timer while hidden, so none fires at all", () => {
    const w = fakeHost();
    installVisibleIntervals(w.host);
    w.host.setInterval(vi.fn(), 5000);
    w.host.setInterval(vi.fn(), 1000);
    expect(w.timers.size).toBe(2);
    w.setHidden(true);
    expect(w.timers.size).toBe(0);
  });

  it("refreshes once on showing again after a long hide, then carries on", () => {
    const w = fakeHost();
    installVisibleIntervals(w.host);
    const poll = vi.fn();
    w.host.setInterval(poll, 5000);
    w.setHidden(true);
    w.advance(60_000);
    w.setHidden(false);
    expect(poll).toHaveBeenCalledTimes(1);
    expect(w.timers.size).toBe(1);
    w.fire();
    expect(poll).toHaveBeenCalledTimes(2);
  });

  it("does not refresh for a hide shorter than the interval", () => {
    const w = fakeHost();
    installVisibleIntervals(w.host);
    const poll = vi.fn();
    w.host.setInterval(poll, 5000);
    w.setHidden(true);
    w.advance(1000);
    w.setHidden(false);
    expect(poll).not.toHaveBeenCalled();
  });

  it("starts an interval created while hidden only when the window shows", () => {
    const w = fakeHost();
    installVisibleIntervals(w.host);
    w.setHidden(true);
    const poll = vi.fn();
    w.host.setInterval(poll, 2000);
    expect(w.timers.size).toBe(0);
    w.advance(3000);
    w.setHidden(false);
    expect(poll).toHaveBeenCalledTimes(1);
    expect(w.timers.size).toBe(1);
  });

  it("clears an interval for good, shown or hidden", () => {
    const w = fakeHost();
    installVisibleIntervals(w.host);
    const poll = vi.fn();
    const shown = w.host.setInterval(poll, 1000);
    w.host.clearInterval(shown);
    expect(w.timers.size).toBe(0);
    const stopped = w.host.setInterval(poll, 1000);
    w.setHidden(true);
    w.host.clearInterval(stopped);
    w.advance(10_000);
    w.setHidden(false);
    expect(poll).not.toHaveBeenCalled();
    expect(w.timers.size).toBe(0);
  });

  it("passes an id it does not own on to the browser", () => {
    const w = fakeHost();
    const raw = w.host.setInterval(vi.fn(), 1000);
    installVisibleIntervals(w.host);
    w.host.clearInterval(raw);
    expect(w.timers.size).toBe(0);
  });

  it("puts the window's own timers back", () => {
    const w = fakeHost();
    const before = w.host.setInterval;
    const restore = installVisibleIntervals(w.host);
    expect(w.host.setInterval).not.toBe(before);
    restore();
    expect(w.host.setInterval).toBe(before);
  });
});
