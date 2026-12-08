import { describe, expect, it } from "vitest";
import { afterBegin, afterConfirm, canCheck, fileState, recoveryCopy } from "./recoveryKeyModel";

// The contract's rows are tested word for word (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, section 2).
describe("the Recovery screen's words", () => {
  it("the contract rows", () => {
    expect(recoveryCopy.libraryKeyTitle()).toBe("This computer's library key");
    expect(recoveryCopy.libraryKeyHelp()).toBe("Opens this computer's library file.");
    expect(recoveryCopy.accountKeyTitle()).toBe("Your account recovery key");
    expect(recoveryCopy.accountKeyHelp()).toBe("Opens your backups on a new computer.");
    expect([recoveryCopy.copyWords(), recoveryCopy.saveAsFile(), recoveryCopy.printQr()]).toEqual(["Copy words", "Save as file", "Print QR code"]);
    expect(recoveryCopy.fileNote()).toBe("The passphrase protects the file only, not the words or the QR code.");
    expect(recoveryCopy.warning()).toBe(
      "If you lose your recovery key and every computer that was signed in, your Whimbrel data cannot be opened by anyone, including us. We cannot reset it. You can start with a new library.",
    );
    expect(recoveryCopy.checkPrompt([4, 11, 19])).toBe("To make sure you saved it, type words 4, 11 and 19.");
    expect([recoveryCopy.check(), recoveryCopy.showWordsAgain(), recoveryCopy.cancel()]).toEqual(["Check", "Show my words again", "Cancel"]);
    expect(recoveryCopy.wrongWords()).toBe("Those words do not match. Check your copy and try again.");
    expect(recoveryCopy.wordField(11)).toBe("Word 11");
  });

  it("no line has an em or en dash", () => {
    const lines = Object.values(recoveryCopy).map((f) => (f.length === 0 ? (f as () => string)() : (f as (a: never) => string)([4, 11, 19] as never)));
    for (const l of lines) expect(l).not.toMatch(/[–—]/);
  });
});

describe("opening the screen", () => {
  it("words show the words step", () => {
    expect(afterBegin({ kind: "words", words: ["a"], minPassphraseChars: 12 })).toEqual({ step: "words", text: null });
  });
  it("an account that already has a key says so and offers nothing to save", () => {
    expect(afterBegin({ kind: "alreadySaved" })).toEqual({
      step: "alreadySaved",
      text: "This account already has a recovery key. You'll be able to confirm it on this computer in a later update.",
    });
  });
  it("no sync key on this PC", () => {
    expect(afterBegin({ kind: "noSyncKey" }).text).toBe("Can't encrypt backups on this computer. Sign in to sync again.");
  });
  it("no word from the server yet", () => {
    expect(afterBegin({ kind: "unavailable" })).toEqual({ step: "unavailable", text: "Could not reach the server." });
  });
});

describe("after Check", () => {
  it("saved closes the screen", () => {
    expect(afterConfirm({ kind: "saved" }).done).toBe(true);
  });
  it("a wrong word stays on the check with the contract's red line and no hint which word", () => {
    const r = afterConfirm({ kind: "wrong" });
    expect(r).toEqual({ done: false, step: "check", line: { kind: "wrong", text: "Those words do not match. Check your copy and try again." } });
  });
  it("an unreachable server keeps the check open so the person can try again", () => {
    const r = afterConfirm({ kind: "unreachable" });
    expect([r.done, r.step, r.line?.text]).toEqual([false, "check", "Could not reach the server."]);
  });
  it("a key that was not saved says so in the Mac's words, never the server's", () => {
    expect(afterConfirm({ kind: "notSaved" }).line?.text).toBe("Your recovery key was not saved. Try again.");
  });
  it("an account that got a key meanwhile, and a missing sync key, leave the check", () => {
    expect(afterConfirm({ kind: "alreadySaved" }).step).toBe("alreadySaved");
    expect(afterConfirm({ kind: "noSyncKey" }).step).toBe("noSyncKey");
  });
  it("a screen that was closed elsewhere is never a success", () => {
    const r = afterConfirm({ kind: "notOpen" });
    expect(r.done).toBe(false);
  });
});

describe("the fields", () => {
  it("Check needs all three words, and only on the check step", () => {
    expect(canCheck(["a", "b", "c"], "check")).toBe(true);
    expect(canCheck(["a", " ", "c"], "check")).toBe(false);
    expect(canCheck(["a", "b"], "check")).toBe(false);
    expect(canCheck(["a", "b", "c"], "words")).toBe(false);
    expect(canCheck(["a", "b", "c"], "saving")).toBe(false);
  });
  it("Save file needs the minimum length typed twice the same", () => {
    expect(fileState("short", "short", 12)).toEqual({ canSave: false, mismatch: false });
    expect(fileState("a long enough one", "a long enough one", 12)).toEqual({ canSave: true, mismatch: false });
    expect(fileState("a long enough one", "a long enough ono", 12)).toEqual({ canSave: false, mismatch: true });
    expect(fileState("a long enough one", "", 12)).toEqual({ canSave: false, mismatch: false });
  });
});
