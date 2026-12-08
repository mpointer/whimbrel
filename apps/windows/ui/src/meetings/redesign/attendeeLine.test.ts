import { describe, expect, it } from "vitest";
import { fitOneLine, moreProbeCounts, moreWidth, presentationFor } from "./attendeeLine";

const more = () => 60;

describe("how many attendees share the first line", () => {
  it("shows a list that fits whole, with no toggle", () => {
    expect(fitOneLine([100, 100, 100], more, 6, 400)).toEqual({ visible: 3, hidden: 0 });
    expect(fitOneLine([], more, 6, 400)).toEqual({ visible: 0, hidden: 0 });
  });

  it("keeps room for the +N more chip after the chips that fit", () => {
    // 100+6, 100+6 -> 212 used; a third chip would end at 312, but the +N more chip (60) must also fit.
    expect(fitOneLine([100, 100, 100, 100], more, 6, 300)).toEqual({ visible: 2, hidden: 2 });
    expect(fitOneLine([100, 100, 100, 100], more, 6, 380)).toEqual({ visible: 3, hidden: 1 });
  });

  it("drops chips until the toggle fits, and shows only the toggle when no chip can sit beside it", () => {
    expect(fitOneLine([100, 100, 100], more, 6, 215)).toEqual({ visible: 1, hidden: 2 });
    expect(fitOneLine([200, 200], more, 6, 230)).toEqual({ visible: 0, hidden: 2 });
  });

  it("clamps a chip wider than the line to the line", () => {
    expect(fitOneLine([900, 50], more, 6, 300)).toEqual({ visible: 0, hidden: 2 });
    expect(fitOneLine([900], more, 6, 300)).toEqual({ visible: 1, hidden: 0 });
  });

  it("keeps an 80-person meeting to one line", () => {
    const fit = fitOneLine(Array.from({ length: 80 }, () => 90), (hidden) => (hidden > 9 ? 80 : 70), 6, 700);
    expect(fit.visible + fit.hidden).toBe(80);
    expect(fit.visible).toBeLessThan(8);
    expect(fit.hidden).toBeGreaterThan(70);
  });

  it("measures the +N more chip by digit count: the widest probe of the same class", () => {
    expect(moreProbeCounts(1)).toEqual([]);
    expect(moreProbeCounts(5)).toEqual([1, 2, 5]);
    expect(moreProbeCounts(80)).toEqual([1, 2, 9, 10, 20, 80]);
    const probes = new Map([[1, 50], [9, 54], [10, 66], [80, 70]]);
    expect(moreWidth(3, probes)).toBe(54);
    expect(moreWidth(42, probes)).toBe(70);
    expect(moreWidth(500, probes)).toBe(70);
  });
});

describe("what the list draws", () => {
  it("draws all, a collapsed line, or the whole list, and starts collapsed", () => {
    expect(presentationFor({ visible: 3, hidden: 0 }, false)).toEqual({ kind: "all" });
    expect(presentationFor({ visible: 3, hidden: 0 }, true)).toEqual({ kind: "all" });
    expect(presentationFor({ visible: 2, hidden: 78 }, false)).toEqual({ kind: "collapsed", visible: 2, hidden: 78 });
    expect(presentationFor({ visible: 2, hidden: 78 }, true)).toEqual({ kind: "expanded" });
  });
});
