import { describe, expect, it } from "vitest";
import type { BackupCardView, BackupTestView } from "../../../../generated/types";
import type { BackupFormat } from "./backupCardModel";
import { testRestoreBlock } from "./testRestoreModel";

const f: BackupFormat = { locale: "en", timeZone: "UTC" };
const NOV_14 = Date.UTC(2026, 10, 14, 12);

function card(test: BackupTestView, over: Partial<BackupCardView> = {}): BackupCardView {
  return {
    nowMs: NOV_14 + 86_400_000,
    status: { access: "full", available: true, bytesStored: 1, eligible: true, hardCapBytes: 10, hardCapReached: false, reconfirmNeeded: false, softCapReached: false },
    enabled: true,
    keyConfirmed: true,
    groupKeyPresent: true,
    failuresInRow: 0,
    health: "healthy",
    run: { kind: "idle" },
    busyElsewhere: false,
    testRestore: test,
    ...over,
  } as BackupCardView;
}

describe("the test restore line", () => {
  it("says a backup that was never tested is not tested yet, and offers the test", () => {
    const b = testRestoreBlock(card({ kind: "notRun" }), f)!;
    expect([b.statusText, b.line, b.tone]).toEqual(["Not tested", "Not tested yet.", "neutral"]);
    expect(b.button).toEqual({ label: "Test restore now", enabled: true });
  });

  it("turns the button off with 'Run a backup first.' while no verified backup exists", () => {
    const b = testRestoreBlock(card({ kind: "needsBackup" }), f)!;
    expect(b.line).toBe("Run a backup first.");
    expect(b.button.enabled).toBe(false);
  });

  it("shows a spinner and 'Testing your newest backup.' while it runs, with the button off", () => {
    const b = testRestoreBlock(card({ kind: "running" }), f)!;
    expect([b.line, b.spinner, b.statusText, b.button.enabled]).toEqual(["Testing your newest backup.", true, null, false]);
  });

  it("reads a pass in green with its day", () => {
    const b = testRestoreBlock(card({ kind: "passed", atMs: NOV_14 }), f)!;
    expect([b.statusText, b.tone, b.line]).toEqual(["Passed", "good", "Last tested restore: 14 Nov, passed."]);
  });

  it("reads a failure in red and says what to do", () => {
    const b = testRestoreBlock(card({ kind: "failed", atMs: NOV_14 }), f)!;
    expect([b.statusText, b.tone, b.line]).toEqual(["Failed", "problem", "Last tested restore: 14 Nov, failed. Back up again, then test."]);
  });

  it("waits for a backup that is running", () => {
    const b = testRestoreBlock(card({ kind: "passed", atMs: NOV_14 }, { run: { kind: "running", manual: false, doneBytes: 1, totalBytes: 2, fraction: 0.5, elapsedSeconds: 1 } }), f)!;
    expect(b.button.enabled).toBe(false);
  });

  it("shows nothing when there is nothing to test", () => {
    expect(testRestoreBlock(card({ kind: "notRun" }, { enabled: false }), f)).toBeNull();
    expect(testRestoreBlock(card({ kind: "notRun" }, { keyConfirmed: false }), f)).toBeNull();
    expect(testRestoreBlock(card({ kind: "notRun" }, { status: null }), f)).toBeNull();
    expect(testRestoreBlock(card({ kind: "notRun" }, { status: { ...card({ kind: "notRun" }).status!, access: "none" } }), f)).toBeNull();
  });
});
