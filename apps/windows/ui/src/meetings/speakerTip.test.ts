import { describe, expect, it } from "vitest";
import { isOthersLine, readSpeakerTipDone, SPEAKER_TIP_KEY, speakerTipShown, writeSpeakerTipDone } from "./speakerTip";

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
