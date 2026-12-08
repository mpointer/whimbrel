import { describe, expect, it } from "vitest";
import type { View } from "../../../../generated/types";
import { canSubmitWords, failureText, gigabytes, isBusy, lockedLine, noticeText, pickerCanRestore, problemText, restoreCopy, rowText, splitWords } from "./restoreModel";

const view = (over: Partial<View> = {}): View => ({ step: { kind: "choose" }, canOffer: true, held: false, otherComputers: false, existingLibrary: false, rows: [], ...over });

describe("the Restore my library words", () => {
  it("the words for a restore over a library the PC already has, from the Mac", () => {
    expect(restoreCopy.confirmGoBack()).toBe(
      "Restore this backup? Whimbrel saves what you have now, builds the restored library beside it, and switches after a restart. Syncing stays paused until you keep it.",
    );
    expect(failureText({ kind: "snapshotFailed" }, "en")).toBe("Couldn't back up this library first. Restore stopped. Your library is unchanged.");
  });

  it("the Mac's contract rows, word for word", () => {
    expect(restoreCopy.title()).toBe("Restore my library");
    expect(restoreCopy.signOutNotice()).toBe("This signs out your other computers.");
    expect(restoreCopy.wrongKey()).toBe("That is not the right key.");
    expect(restoreCopy.noBackups()).toBe("No backups are kept for this account. Your synced data will still come back.");
    expect(restoreCopy.checking()).toBe("Checking this backup before changing anything.");
    expect(restoreCopy.interrupted()).toBe("Restore stopped. Your library is unchanged. Try again.");
    expect(restoreCopy.ready()).toBe("Restore is ready. Restart Whimbrel to switch.");
    expect(restoreCopy.restartNow()).toBe("Restart now");
    expect(problemText({ kind: "recording" })).toBe("Finish the recording to restart.");
    expect(failureText({ kind: "switchFailed" }, "en")).toContain("Your library is unchanged");
  });
  it("no line has an em or en dash", () => {
    for (const f of Object.values(restoreCopy)) {
      const text = f.length === 0 ? (f as () => string)() : (f as (n: number) => string)(3);
      expect(text).not.toMatch(/[–—]/);
    }
  });
  it("a bad word names its position and never the word", () => {
    expect(problemText({ kind: "badWord", position: 7 })).toBe("Word 7 is not a valid word.");
    expect(problemText({ kind: "badChecksum" })).toContain("typo or a swapped word");
    expect(problemText(null)).toBeNull();
  });
  it("every failure says something and a low disk names the size in decimal gigabytes", () => {
    expect(failureText({ kind: "lowDisk", neededBytes: 2_100_000_000 }, "en")).toBe("Not enough space to restore: needs 2.1 GB.");
    expect(failureText({ kind: "newer" }, "en")).toContain("newer Whimbrel");
    expect(failureText({ kind: "keyDidNotOpen" }, "en")).toContain("Contact support");
    expect(failureText({ kind: "server" }, "en")).toBe("Could not reach the server.");
  });
  it("the lock line carries a time", () => {
    expect(lockedLine(Date.UTC(2026, 11, 6, 15, 30), "en")).toMatch(/^Too many tries\. This account is locked until .+\. Try again then\.$/);
  });
  it("sizes are decimal gigabytes with one decimal", () => {
    expect(gigabytes(1_200_000_000, "en")).toBe("1.2");
    expect(gigabytes(-5, "en")).toBe("0.0");
  });
  it("a picker row names the date, the computer and the size", () => {
    const row = { id: "a", createdAtMs: Date.UTC(2026, 11, 29, 12), bytes: 1_200_000_000, deviceName: "Office PC", state: "openable" as const };
    expect(rowText(row, { locale: "en", timeZone: "UTC" })).toBe("29 Dec. Office PC. 1.2 GB.");
    expect(rowText({ ...row, deviceName: " " }, { locale: "en", timeZone: "UTC" })).toBe("29 Dec. Unknown computer. 1.2 GB.");
  });
  it("notices", () => {
    expect(noticeText("newer")).toContain("newer Whimbrel");
    expect(noticeText("cannotOpen")).toContain("cannot be opened");
    expect(noticeText(undefined)).toBeNull();
  });
});

describe("the fields and buttons", () => {
  it("pasted words split on spaces, lines and commas", () => {
    expect(splitWords(" one two,three\nfour\r\n five ")).toEqual(["one", "two", "three", "four", "five"]);
  });
  it("Continue needs all 24 words", () => {
    expect(canSubmitWords(Array(24).fill("abandon"))).toBe(true);
    expect(canSubmitWords(Array(23).fill("abandon"))).toBe(false);
  });
  it("busy steps", () => {
    expect(isBusy(view({ step: { kind: "downloading", doneBytes: 1, totalBytes: 2 } }))).toBe(true);
    expect(isBusy(view({ step: { kind: "picker" } }))).toBe(false);
  });
  it("Restore needs an openable row chosen", () => {
    const rows = [
      { id: "n", createdAtMs: 1, bytes: 1, state: "newer" as const },
      { id: "o", createdAtMs: 1, bytes: 1, state: "openable" as const },
    ];
    expect(pickerCanRestore(view({ rows, selected: "o" }))).toBe(true);
    expect(pickerCanRestore(view({ rows, selected: "n" }))).toBe(false);
    expect(pickerCanRestore(view({ rows }))).toBe(false);
  });
});
