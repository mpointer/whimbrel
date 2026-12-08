import { describe, expect, it } from "vitest";
import type { BannerView, Shown } from "../generated/types";
import { bannerBody, dayText } from "./restoredBannerModel";

const view = (shown: Shown, extra: Partial<BannerView> = {}): BannerView => ({ shown, recording: false, failed: false, ...extra });
const o = { confirming: false, busy: false, locale: "en" };
const DAY = 86_400_000;
const JAN_5 = Date.UTC(2027, 0, 5, 12);

describe("the banner after a restore over an existing library", () => {
  it("says nothing when there is nothing to say", () => {
    expect(bannerBody(null, o)).toBeNull();
    expect(bannerBody(view({ kind: "none" }), o)).toBeNull();
  });

  it("offers the choice with the day Whimbrel keeps the library, Keep last", () => {
    const b = bannerBody(view({ kind: "choose", untilMs: JAN_5 }), o)!;
    expect(b.title).toBe("Paused");
    expect(b.text).toContain("Syncing is paused.");
    expect(b.text).toContain(`Choose by ${dayText(JAN_5, "en")} or Whimbrel keeps this library.`);
    expect(b.buttons.map((x) => [x.id, x.primary ?? false])).toEqual([
      ["goBack", false],
      ["keep", true],
    ]);
  });

  it("asks before Keep, since the way back closes", () => {
    const b = bannerBody(view({ kind: "choose", untilMs: JAN_5 }), { ...o, confirming: true })!;
    expect(b.text).toBe("Keep this library? You will not be able to go back to what you had.");
    expect(b.buttons.map((x) => x.id)).toEqual(["cancelKeep", "confirmKeep"]);
  });

  it("turns every button off while an action runs", () => {
    const b = bannerBody(view({ kind: "choose", untilMs: JAN_5 }), { ...o, busy: true })!;
    expect(b.buttons.every((x) => x.disabled)).toBe(true);
  });

  it("offers the restart after Go back, and waits for a recording to finish", () => {
    const ready = bannerBody(view({ kind: "restartToGoBack" }), o)!;
    expect(ready.text).toBe("Your earlier library is ready. Restart Whimbrel to switch back.");
    expect(ready.buttons).toEqual([{ id: "restart", label: "Restart now", primary: true, disabled: false }]);
    const recording = bannerBody(view({ kind: "restartToGoBack" }, { recording: true }), o)!;
    expect(recording.buttons[0].disabled).toBe(true);
    expect(recording.note).toBe("Finish the recording to restart.");
  });

  it("says once that the old library was removed, and lets the person go on", () => {
    const b = bannerBody(view({ kind: "removed", onMs: JAN_5 }), o)!;
    expect(b.text).toBe(`Your old library was removed on ${dayText(JAN_5, "en")}.`);
    expect(b.buttons.map((x) => x.id)).toEqual(["dismiss"]);
  });

  it("says a switch failed and that nothing changed", () => {
    const b = bannerBody(view({ kind: "failed" }), o)!;
    expect(b.tone).toBe("warning");
    expect(b.text).toBe("Whimbrel couldn't switch to the restored library. Your library is unchanged. Restart to try again.");
  });

  it("adds a line when the last action did not work, on any screen", () => {
    for (const shown of [{ kind: "choose", untilMs: JAN_5 }, { kind: "restartToGoBack" }, { kind: "removed", onMs: JAN_5 }, { kind: "failed" }] as Shown[]) {
      expect(bannerBody(view(shown, { failed: true }), o)!.note, shown.kind).toBe("That did not work. Try again.");
    }
  });

  it("formats the day for the language", () => {
    expect(dayText(JAN_5 + DAY, "de")).not.toBe(dayText(JAN_5 + DAY, "en"));
  });
});
