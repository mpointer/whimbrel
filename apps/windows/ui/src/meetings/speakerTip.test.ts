import { describe, expect, it } from "vitest";
import { confirmGuesses, guessedNameCount, guessesToConfirm, isOthersLine, readSpeakerTipDone, SPEAKER_TIP_KEY, speakerTipShown, writeSpeakerTipDone } from "./speakerTip";

const memory = () => {
  const data = new Map<string, string>();
  return { getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => void data.set(k, v) };
};

describe("the first-time speaker tip", () => {
  it("shows only while a nameable speaker exists and none was ever confirmed or fixed", () => {
    const named = [{ speakerId: 0 }, { speakerId: null }];
    expect(speakerTipShown(named, true, false)).toBe(true);
    expect(speakerTipShown(named, true, true)).toBe(false);
    expect(speakerTipShown(named, false, false)).toBe(false);
    expect(speakerTipShown([{ speakerId: null }], true, false)).toBe(false);
    expect(speakerTipShown([], true, false)).toBe(false);
  });

  it("is remembered per device once written, and survives storage that throws", () => {
    const store = memory();
    expect(readSpeakerTipDone(store)).toBe(false);
    writeSpeakerTipDone(store);
    expect(store.getItem(SPEAKER_TIP_KEY)).toBe("1");
    expect(readSpeakerTipDone(store)).toBe(true);
    const broken = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
    };
    expect(readSpeakerTipDone(broken)).toBe(false);
    expect(() => writeSpeakerTipDone(broken)).not.toThrow();
    expect(readSpeakerTipDone(null)).toBe(false);
  });

  it("marks only the blanket Others label, not a person who is named Others", () => {
    expect(isOthersLine({ speaker: "Others", label: "Others" })).toBe(true);
    expect(isOthersLine({ speaker: "Others", label: "Ana" })).toBe(false);
    expect(isOthersLine({ speaker: "Speaker 1", label: "Speaker 1" })).toBe(false);
  });
});

describe("confirming every guessed name", () => {
  const line = (speakerId: number | null, guess: boolean, personKey: string | null) => ({ speakerId, guess, personKey });

  it("takes each guessed speaker once, as the person it is shown as, and skips confirmed and unnamed speakers", () => {
    const lines = [line(1, true, "sam@a.com"), line(1, true, "sam@a.com"), line(2, false, "ana@a.com"), line(3, true, null), line(null, true, "x"), line(4, true, "lee@a.com")];
    expect(guessesToConfirm(lines, true)).toEqual([
      { speakerId: 1, personKey: "sam@a.com" },
      { speakerId: 4, personKey: "lee@a.com" },
    ]);
  });

  it("offers nothing where the meeting's speakers can't be named", () => {
    expect(guessesToConfirm([line(1, true, "sam@a.com")], false)).toEqual([]);
  });

  it("counts people, not speakers", () => {
    expect(guessedNameCount([{ personKey: "sam@a.com" }, { personKey: "sam@a.com" }, { personKey: "ana@a.com" }])).toBe(2);
    expect(guessedNameCount([])).toBe(0);
  });
});

describe("Confirm all names", () => {
  const guesses = [
    { speakerId: 0, personKey: "a" },
    { speakerId: 1, personKey: "b" },
    { speakerId: 2, personKey: "c" },
  ];

  it("confirms every guess in order", async () => {
    const sent: number[] = [];
    const got = await confirmGuesses(guesses, async (id) => void sent.push(id));
    expect(got).toEqual({ confirmed: 3 });
    expect(sent).toEqual([0, 1, 2]);
  });

  it("stops at the first failure, says how many were saved, and sends no later speaker", async () => {
    const sent: number[] = [];
    const got = await confirmGuesses(guesses, async (id) => {
      sent.push(id);
      if (id === 1) throw new Error("no");
    });
    expect(got.confirmed).toBe(1);
    expect((got.error as Error).message).toBe("no");
    expect(sent).toEqual([0, 1]);
  });
});
