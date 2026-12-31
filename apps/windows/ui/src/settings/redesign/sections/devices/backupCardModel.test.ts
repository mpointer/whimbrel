import { describe, expect, it } from "vitest";
import type { BackupCardView } from "../../../../generated/types";
import {
  IMPLEMENTED_BUTTONS,
  bytesLabel,
  copyDetails,
  dayLabel,
  failureReason,
  makeBackupCard,
  ofTotal,
  timeLeft,
  whenLabel,
  type BackupButtonId,
  type BackupFormat,
} from "./backupCardModel";

// One test per state of the approved contract's section 2 (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md).
// The clock and the zone are fixed so the words do not depend on the machine.
const f: BackupFormat = { locale: "en", timeZone: "UTC" };
const NOW = Date.UTC(2026, 11, 6, 12, 0, 0);
const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const GB = 2 ** 30;
const MB = 2 ** 20;
/** Today at 03:12. */
const TODAY_0312 = Date.UTC(2026, 11, 6, 3, 12, 0);

function view(over: Omit<Partial<BackupCardView>, "status"> & { status?: Partial<NonNullable<BackupCardView["status"]>> | null } = {}): BackupCardView {
  const { status, ...rest } = over;
  return {
    nowMs: NOW,
    status:
      status === null
        ? null
        : {
            available: true,
            eligible: true,
            access: "full",
            reason: null,
            message: null,
            bytesStored: 0.4 * GB,
            softCapBytes: 5 * GB,
            hardCapBytes: 10 * GB,
            softCapReached: false,
            hardCapReached: false,
            restorableUntil: null,
            recoveryKeyExists: true,
            reconfirmNeeded: false,
            ...status,
          },
    statusFailureCode: null,
    enabled: true,
    keyConfirmed: true,
    groupKeyPresent: true,
    lastVerifiedMs: TODAY_0312,
    failuresInRow: 0,
    lastFailureCode: null,
    lastFailureMessage: null,
    health: "healthy",
    run: { kind: "idle" },
    wait: null,
    busyElsewhere: false,
    testRestore: { kind: "notRun" },
    ...rest,
  };
}

const ids = (c: ReturnType<typeof makeBackupCard>) => (c?.buttons ?? []).map((b) => b.id);

describe("when there is nothing to say", () => {
  it("shows nothing before the status has come back", () => {
    expect(makeBackupCard(view({ status: null }), f)).toBeNull();
  });
  it("shows nothing when signed out: the Sync card already says so", () => {
    expect(makeBackupCard(view({ status: null, statusFailureCode: "signed_out" }), f)).toBeNull();
    expect(makeBackupCard(view({ statusFailureCode: "session_expired" }), f)).toBeNull();
  });
});

describe("the server", () => {
  it("unreachable: the last known line, Try again, and never a green state", () => {
    const c = makeBackupCard(view({ statusFailureCode: "offline", lastVerifiedMs: NOW - 3 * DAY }), f)!;
    expect(c.statusText).toBe("Offline");
    expect(c.tone).toBe("neutral");
    expect(c.line).toBe("Could not reach the server. Last backup 3 days ago.");
    expect(ids(c)).toEqual(["tryAgain"]);
  });
  it("unreachable before any backup has no last known line", () => {
    expect(makeBackupCard(view({ statusFailureCode: "offline", lastVerifiedMs: null }), f)!.line).toBe("Could not reach the server.");
  });
  it("a server with no bucket says it is not set up", () => {
    const c = makeBackupCard(view({ statusFailureCode: "not_set_up" }), f)!;
    expect([c.statusText, c.line, c.buttons.length]).toEqual(["Not available", "Backups are not set up on this server.", 0]);
  });
  it("not rolled out to this account", () => {
    const c = makeBackupCard(view({ status: { available: true, reason: "not_rolled_out" } }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Not available", "neutral", "Backups are not open to your account yet."]);
  });
  it("not available on this server", () => {
    expect(makeBackupCard(view({ status: { available: false } }), f)!.line).toBe("Backups are not set up on this server.");
  });
});

describe("the plan", () => {
  it("Free: the server's message, then Included in Plus, and only the buttons this build has", () => {
    const c = makeBackupCard(view({ status: { eligible: false, access: "none", message: "Hosted backups are a Plus feature." } }), f)!;
    expect([c.statusText, c.tone]).toEqual(["Not included", "neutral"]);
    expect(c.line).toBe("Hosted backups are a Plus feature. Included in Plus.");
    expect(ids(c)).toEqual(["saveRecoveryKey", "seePlus"]);
  });
  it("Free: a message that already says Included in Plus is not doubled", () => {
    const c = makeBackupCard(view({ status: { eligible: false, access: "none", message: "Included in Plus." } }), f)!;
    expect(c.line).toBe("Included in Plus.");
  });
  it("plan ended: until when the backups are kept", () => {
    const c = makeBackupCard(view({ status: { access: "restore_only", restorableUntil: Date.UTC(2026, 11, 29) } }), f)!;
    expect([c.statusText, c.tone]).toEqual(["Plan ended", "warning"]);
    expect(c.line).toBe("Your backups are kept until 29 Dec. You can restore them.");
    expect(ids(c)).toEqual(["seePlus", "restore"]);
  });
});

describe("setting up", () => {
  it("the sync key is not on this computer", () => {
    const c = makeBackupCard(view({ groupKeyPresent: false }), f)!;
    expect([c.statusText, c.tone, c.lineIsError, c.line]).toEqual(["Needs attention", "problem", true, "Can't encrypt backups on this computer. Sign in to sync again."]);
  });
  it("the computer that saved the key was signed out: confirm or replace it, and backups still run", () => {
    const c = makeBackupCard(view({ status: { reconfirmNeeded: true } }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Confirm key", "warning", "The computer that saved your recovery key was signed out. Confirm or replace your key."]);
    expect(ids(c)).toEqual(["confirmKey", "replaceKey", "backUpNow"]);
  });
  it("a backup that is running or failing is never hidden by the key", () => {
    const running = { run: { kind: "running", manual: false, doneBytes: 1, totalBytes: 2, fraction: 0.5, elapsedSeconds: 10 } as BackupCardView["run"] };
    const failing = { health: "failing" as const, failuresInRow: 3, lastFailureCode: "offline" };
    for (const state of [running, failing]) {
      expect(makeBackupCard(view({ ...state, status: { reconfirmNeeded: true } }), f)).toEqual(makeBackupCard(view(state), f));
    }
  });
  it("no recovery key yet: save one", () => {
    const c = makeBackupCard(view({ status: { recoveryKeyExists: false } }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Setup needed", "neutral", "Save your recovery key to turn on backups."]);
    expect(ids(c)).toEqual(["saveRecoveryKey"]);
  });
  it("another computer saved the key: confirm it here, never offer to save a second one", () => {
    const c = makeBackupCard(view({ keyConfirmed: false }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Setup needed", "neutral", "Confirm your recovery key to turn on backups."]);
    expect(ids(c)).toEqual(["confirmKey", "replaceKey"]);
  });
});

describe("a backup is running", () => {
  const running = (over: Partial<Extract<BackupCardView["run"], { kind: "running" }>> = {}): BackupCardView["run"] => ({
    kind: "running",
    manual: false,
    doneBytes: 120 * MB,
    totalBytes: 400 * MB,
    fraction: 0.3,
    elapsedSeconds: 103,
    ...over,
  });
  it("the first backup: how far, how long, and Pause", () => {
    const c = makeBackupCard(view({ lastVerifiedMs: null, run: running() }), f)!;
    expect(c.statusText).toBeNull();
    expect(c.line).toBe("Backing up: 120 of 400 MB. About 4 minutes left.");
    expect(c.progress).toBe(0.3);
    expect(ids(c)).toEqual(["pause"]);
  });
  it("a later backup: Back up now stays in place, disabled, with the reason", () => {
    const c = makeBackupCard(view({ run: running() }), f)!;
    expect(c.buttons).toHaveLength(1);
    expect(c.buttons[0]).toMatchObject({ id: "backUpNow", label: "Backing up...", enabled: false, reason: "A backup is already running." });
  });
  it("before the pace is known it says Working, never a negative or missing estimate", () => {
    expect(makeBackupCard(view({ lastVerifiedMs: null, run: running({ fraction: 0.01 }) }), f)!.line).toBe("Working...");
    expect(makeBackupCard(view({ lastVerifiedMs: null, run: running({ totalBytes: 0 }) }), f)!.line).toBe("Working...");
  });
  it("paused: how far it got, and Resume", () => {
    const c = makeBackupCard(view({ lastVerifiedMs: null, run: { kind: "paused", doneBytes: 120 * MB, totalBytes: 400 * MB } }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Paused", "neutral", "Paused at 120 of 400 MB."]);
    expect(ids(c)).toEqual(["resume"]);
  });
  it("in gigabytes the numbers share the total's unit", () => {
    const c = makeBackupCard(view({ lastVerifiedMs: null, run: { kind: "paused", doneBytes: 1.2 * GB, totalBytes: 2.1 * GB } }), f)!;
    expect(c.line).toBe("Paused at 1.2 of 2.1 GB.");
  });
});

describe("when nothing is running", () => {
  it("healthy: when, and how much is stored", () => {
    const c = makeBackupCard(view(), f)!;
    expect([c.statusText, c.tone]).toEqual(["Up to date", "good"]);
    expect(c.line).toBe("Last backup today at 03:12. 0.4 GB stored.");
    expect(ids(c)).toEqual(["backUpNow", "restore", "replaceKey"]);
  });
  it("healthy yesterday", () => {
    expect(makeBackupCard(view({ lastVerifiedMs: TODAY_0312 - DAY }), f)!.line).toBe("Last backup yesterday at 03:12. 0.4 GB stored.");
  });
  it("behind: asleep or offline", () => {
    const c = makeBackupCard(view({ health: "behind", lastVerifiedMs: NOW - 3 * DAY }), f)!;
    expect([c.statusText, c.tone]).toEqual(["Behind", "warning"]);
    expect(c.line).toBe("Last backup 3 days ago. This computer was asleep or offline.");
    expect(ids(c)).toEqual(["backUpNow"]);
  });
  it("seven days with no failure on record: the computer could not try", () => {
    const c = makeBackupCard(view({ health: "overdue", lastVerifiedMs: Date.UTC(2026, 10, 28, 3, 12) }), f)!;
    expect([c.statusText, c.tone, c.lineIsError]).toEqual(["Needs attention", "problem", true]);
    expect(c.line).toBe("Last backup 28 Nov. This computer was asleep or offline.");
  });
  it("failing: the reason, Copy details and the one fix", () => {
    const c = makeBackupCard(view({ health: "failing", failuresInRow: 3, lastFailureCode: "offline" }), f)!;
    expect([c.statusText, c.tone, c.lineIsError]).toEqual(["Needs attention", "problem", true]);
    expect(c.line).toBe("Backups are failing: no internet.");
    expect(ids(c)).toEqual(["copyDetails", "tryAgain"]);
  });
  it("each failure code names its reason and its fix", () => {
    const fix = (code: string) => [failureReason(code).reason, failureReason(code).fix];
    expect(fix("signed_out")).toEqual(["you are signed out of Google", "signIn"]);
    expect(fix("session_expired")).toEqual(["you are signed out of Google", "signIn"]);
    expect(fix("incompatible")).toEqual(["this version is too old, update Whimbrel", "updateWhimbrel"]);
    expect(fix("storage_full")).toEqual(["backup storage is full", "tryAgain"]);
    expect(fix("server_error")).toEqual(["the server had a problem", "tryAgain"]);
    expect(fix("something_new")).toEqual(["something went wrong", "tryAgain"]);
    const c = makeBackupCard(view({ health: "failing", failuresInRow: 3, lastFailureCode: "signed_out" }), f)!;
    expect(ids(c)).toEqual(["copyDetails", "signIn"]);
  });
  it("the disk is too full: how much it needs, and Free up space", () => {
    const c = makeBackupCard(view({ wait: { kind: "disk", neededBytes: 1.8 * GB } }), f)!;
    expect(c.line).toBe("Backups are failing: the disk is full (needs 1.8 GB).");
    expect(ids(c)).toEqual(["copyDetails", "freeUpSpace"]);
  });
  it("waiting for power", () => {
    const c = makeBackupCard(view({ wait: { kind: "power" } }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Waiting", "neutral", "Waiting for power."]);
  });
  it("waiting for Wi-Fi", () => {
    expect(makeBackupCard(view({ wait: { kind: "wifi" } }), f)!.line).toBe("Waiting for Wi-Fi.");
  });
  it("another computer holds the upload slot", () => {
    const c = makeBackupCard(view({ busyElsewhere: true }), f)!;
    expect([c.statusText, c.line]).toEqual(["Waiting", "Another computer is backing up. This one will try again soon."]);
  });
  it("getting full at 5 GB", () => {
    const c = makeBackupCard(view({ status: { softCapReached: true, bytesStored: 5.4 * GB } }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Getting full", "warning", "Getting full: backups use 5.4 GB of 10 GB."]);
  });
  it("full at 10 GB: nothing was deleted", () => {
    const c = makeBackupCard(view({ status: { hardCapReached: true } }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Needs attention", "problem", "Backups are full (10 GB). Nothing was deleted."]);
  });
  it("old backups over the limit wait while they clear", () => {
    const c = makeBackupCard(view({ lastFailureCode: "retired_bytes" }), f)!;
    expect([c.statusText, c.tone]).toEqual(["Waiting", "warning"]);
    expect(c.line).toContain("over the storage limit");
  });
  it("a library error: the last good backup", () => {
    const c = makeBackupCard(view({ lastFailureCode: "source_corrupt", lastVerifiedMs: Date.UTC(2026, 10, 12, 3, 12) }), f)!;
    expect(c.line).toBe("Your library has an error. Your last good backup is from 12 Nov.");
    expect(makeBackupCard(view({ lastFailureCode: "source_corrupt", lastVerifiedMs: null }), f)!.line).toBe("Your library has an error.");
  });
  it("no backups yet comes only after the key is saved", () => {
    const c = makeBackupCard(view({ lastVerifiedMs: null, health: "noBackupYet" }), f)!;
    expect([c.statusText, c.tone, c.line]).toEqual(["Waiting", "neutral", "No backups yet."]);
    expect(makeBackupCard(view({ lastVerifiedMs: null, keyConfirmed: false }), f)!.line).toBe("Confirm your recovery key to turn on backups.");
  });
});

describe("the pieces", () => {
  it("only the buttons this build has are offered", () => {
    const every = [
      view(),
      view({ statusFailureCode: "offline" }),
      view({ health: "failing", failuresInRow: 3, lastFailureCode: "offline" }),
      view({ status: { eligible: false, access: "none" } }),
      view({ status: { access: "restore_only", restorableUntil: NOW } }),
      view({ status: { recoveryKeyExists: false } }),
    ];
    for (const v of every) for (const id of ids(makeBackupCard(v, f))) expect(IMPLEMENTED_BUTTONS.has(id as BackupButtonId)).toBe(true);
  });
  it("no word in any state has an em or en dash", () => {
    const states: BackupCardView[] = [
      view(),
      view({ health: "behind", lastVerifiedMs: NOW - 3 * DAY }),
      view({ health: "failing", failuresInRow: 3, lastFailureCode: "storage_full" }),
      view({ wait: { kind: "power" } }),
      view({ statusFailureCode: "offline" }),
      view({ status: { eligible: false, access: "none", message: "Plus only." } }),
      view({ lastVerifiedMs: null, run: { kind: "running", manual: true, doneBytes: MB, totalBytes: 400 * MB, fraction: 0.5, elapsedSeconds: 60 } }),
    ];
    for (const v of states) {
      const c = makeBackupCard(v, f)!;
      const text = [c.statusText, c.line, ...c.buttons.flatMap((b) => [b.label, b.reason])].join(" ");
      expect(text).not.toMatch(/[–—]/);
    }
  });
  it("sizes read in one unit, tenths of a gigabyte", () => {
    expect(bytesLabel(0.4 * GB, f)).toBe("0.4 GB");
    expect(bytesLabel(10 * GB, f)).toBe("10 GB");
    // 400 MB is 0.39 GB: from a tenth of a gigabyte up it reads in gigabytes, as on the Mac.
    expect(bytesLabel(400 * MB, f)).toBe("0.4 GB");
    expect(bytesLabel(50 * MB, f)).toBe("50 MB");
    expect(ofTotal(120 * MB, 400 * MB, f)).toBe("120 of 400 MB");
    expect(ofTotal(1.2 * GB, 2.1 * GB, f)).toBe("1.2 of 2.1 GB");
  });
  it("when: today, yesterday, days, then the date, by calendar day and not by 24 hour blocks", () => {
    expect(whenLabel(TODAY_0312, NOW, f)).toBe("today at 03:12");
    // Eleven at night yesterday is "yesterday" at noon today, though it is only 13 hours ago.
    expect(whenLabel(Date.UTC(2026, 11, 5, 23, 0), NOW, f)).toBe("yesterday at 23:00");
    expect(whenLabel(NOW - 6 * DAY, NOW, f)).toBe("6 days ago");
    expect(whenLabel(NOW - 7 * DAY, NOW, f)).toBe("29 Nov");
    expect(dayLabel(Date.UTC(2026, 10, 12), f)).toBe("12 Nov");
  });
  it("time left: minutes, hours, and nothing when it is not known", () => {
    expect(timeLeft(0.5, 60)).toBe("About 1 minute left.");
    expect(timeLeft(0.3, 103)).toBe("About 4 minutes left.");
    expect(timeLeft(0.05, 3600)).toBe("About 19 hours left.");
    expect(timeLeft(0.1, 3600)).toBe("About 9 hours left.");
    expect(timeLeft(0.01, 60)).toBeNull();
    expect(timeLeft(1, 60)).toBeNull();
    expect(timeLeft(0.5, 0)).toBeNull();
    expect(timeLeft(Number.NaN, 60)).toBeNull();
  });
  it("Copy details holds the code, the library's words and the version, and nothing else", () => {
    expect(copyDetails({ lastFailureCode: "io", lastFailureMessage: "file error: disk full" }, "0.9.94")).toBe(
      "Whimbrel 0.9.94\nBackup problem: io\nfile error: disk full",
    );
    expect(copyDetails({ lastFailureCode: null, lastFailureMessage: null }, "0.9.94")).toBe("Whimbrel 0.9.94\nNo backup problem is on record.");
  });
});
