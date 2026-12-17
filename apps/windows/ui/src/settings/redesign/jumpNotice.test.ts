import { describe, expect, it } from "vitest";
import { jumpNotice, jumpStep } from "./jumpNotice";

describe("jumpNotice", () => {
  it("says the row is shown, to a screen reader, when it was found", () => {
    expect(jumpNotice(true, "Manage subscription")).toEqual({ kind: "shown", announce: "Showing Manage subscription." });
  });

  it("says the setting is not shown when the row never appeared", () => {
    expect(jumpNotice(false, "Manage subscription")).toEqual({ kind: "hidden", hint: "That setting isn't shown right now." });
  });

  it("uses no em dash or en dash", () => {
    const all = [jumpNotice(true, "x"), jumpNotice(false, "x")].map((n) => JSON.stringify(n)).join("");
    expect(all).not.toMatch(/[–—]/);
  });
});

describe("jumpStep", () => {
  const step = (found: boolean, elapsed: number, moved = false) => jumpStep(found, elapsed, moved, 3000, 6000);

  it("opens a row found in time, even after the person acted", () => {
    expect(step(true, 100)).toBe("open");
    expect(step(true, 100, true)).toBe("open");
  });

  it("says the row is not shown after the wait, and keeps looking", () => {
    expect(step(false, 2999)).toBe("wait");
    expect(step(false, 3000)).toBe("hint");
  });

  it("opens a card that drew late", () => {
    expect(step(true, 4000)).toBe("open");
  });

  it("leaves focus alone for a late card once the person has acted", () => {
    expect(step(true, 4000, true)).toBe("stop");
    expect(step(false, 3000, true)).toBe("stop");
  });

  it("gives up in the end", () => {
    expect(step(false, 9000)).toBe("stop");
  });
});
