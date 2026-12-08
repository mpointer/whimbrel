// What the Restore my library screens say (backups phase 3, task d3b): the Windows port of the Mac's
// `LibraryRestoreCopy` and `LibraryRestoreModel` words. Pure, so each rule is a test. The shell keeps the state (the
// words, the file, the keys); this file only turns the view it sends into text and decides which buttons apply.

import type { FailureKind, PickerNotice, Problem, Row, View } from "../../../../generated/types";
import { t } from "../../../../l10n";
import { dayLabel, type BackupFormat } from "./backupCardModel";

export const restoreCopy = {
  title: () => t("Restore my library"),
  approveElsewhere: () => t("Approve on another computer"),
  useRecoveryKey: () => t("Use my recovery key"),
  typeWords: () => t("Type your 24 words"),
  openFile: () => t("Open recovery file"),
  noKey: () => t("I don't have my key"),
  filePassphrase: () => t("Passphrase for this file"),
  signOutNotice: () => t("This signs out your other computers."),
  continue: () => t("Continue"),
  cancel: () => t("Cancel"),
  back: () => t("Back"),
  close: () => t("Close"),
  lostKeyWarning: () =>
    t(
      "If you lose your recovery key and every computer that was signed in, your Whimbrel data cannot be opened by anyone, including us. We cannot reset it. You can start with a new library.",
    ),
  noBackups: () => t("No backups are kept for this account. Your synced data will still come back."),
  checking: () => t("Checking this backup before changing anything."),
  cannotOpen: () => t("This backup cannot be opened. Pick another backup."),
  interrupted: () => t("Restore stopped. Your library is unchanged. Try again."),
  tryAgain: () => t("Try again"),
  newer: () => t("This backup was made by a newer Whimbrel. Update Whimbrel first."),
  ready: () => t("Restore is ready. Restart Whimbrel to switch."),
  later: () => t("Later"),
  restartNow: () => t("Restart now"),
  recordingBlocksRestart: () => t("Finish the recording to restart."),
  switchFailed: () => t("Whimbrel couldn't switch to the restored library. Your library is unchanged. Restart to try again."),
  restore: () => t("Restore"),
  confirmGoBack: () =>
    t("Restore this backup? Whimbrel saves what you have now, builds the restored library beside it, and switches after a restart. Syncing stays paused until you keep it."),
  snapshotFailed: () => t("Couldn't back up this library first. Restore stopped. Your library is unchanged."),
  indexing: (percent: number) => t("Keyword search works now. Search by meaning is still being built: {percent} percent.", { percent }),
  working: () => t("Working..."),
  stop: () => t("Stop"),
  unknownComputer: () => t("Unknown computer"),
  serverUnreachable: () => t("Could not reach the server."),
  wrongKey: () => t("That is not the right key."),
  badChecksum: () => t("These words are not a valid recovery key. Check for a typo or a swapped word."),
  wrongFilePassphrase: () => t("This file won't open. Check the passphrase and try again."),
  deviceUnavailable: () => t("This computer can't be added right now. Try again in a few minutes."),
  keyDidNotOpen: () => t("The key was accepted, but your backups won't open with it. Contact support."),
  generic: () => t("Something went wrong before the restore started. Nothing was changed. Try again."),
  wordField: (n: number) => t("Word {n}", { n }),
};

/** One decimal, no unit: the unit is fixed in the sentence, as in "1.2 of 2.1 GB". Decimal gigabytes, as the Mac. */
export function gigabytes(bytes: number, locale: string): string {
  return new Intl.NumberFormat(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(Math.max(0, bytes) / 1_000_000_000);
}

export function badWord(n: number): string {
  return t("Word {n} is not a valid word.", { n });
}

export function lockedLine(untilMs: number, locale: string): string {
  const time = new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(untilMs);
  return t("Too many tries. This account is locked until {time}. Try again then.", { time });
}

export function downloadingLine(done: number, total: number, locale: string): string {
  return t("Restoring: {done} of {total} GB.", { done: gigabytes(done, locale), total: gigabytes(total, locale) });
}

export function lowDiskLine(needed: number, locale: string): string {
  return t("Not enough space to restore: needs {n} GB.", { n: gigabytes(needed, locale) });
}

export function problemText(p: Problem | null | undefined): string | null {
  if (!p) return null;
  switch (p.kind) {
    case "badWord":
      return badWord(p.position);
    case "badChecksum":
      return restoreCopy.badChecksum();
    case "wrongKey":
      return restoreCopy.wrongKey();
    case "wrongFilePassphrase":
      return restoreCopy.wrongFilePassphrase();
    case "unreachable":
      return restoreCopy.serverUnreachable();
    case "deviceUnavailable":
      return restoreCopy.deviceUnavailable();
    case "recording":
      return restoreCopy.recordingBlocksRestart();
    case "generic":
      return restoreCopy.generic();
  }
}

export function failureText(f: FailureKind, locale: string): string {
  switch (f.kind) {
    case "interrupted":
      return restoreCopy.interrupted();
    case "lowDisk":
      return lowDiskLine(f.neededBytes, locale);
    case "newer":
      return restoreCopy.newer();
    case "server":
      return restoreCopy.serverUnreachable();
    case "keyDidNotOpen":
      return restoreCopy.keyDidNotOpen();
    case "switchFailed":
      return restoreCopy.switchFailed();
    case "snapshotFailed":
      return restoreCopy.snapshotFailed();
    case "generic":
      return restoreCopy.generic();
  }
}

export function noticeText(n: PickerNotice | null | undefined): string | null {
  if (!n) return null;
  return n === "newer" ? restoreCopy.newer() : restoreCopy.cannotOpen();
}

/** "29 Dec. Office PC. 1.2 GB." */
export function rowText(r: Row, f: BackupFormat): string {
  return t("{date}. {computer}. {size} GB.", {
    date: dayLabel(r.createdAtMs, f),
    computer: r.deviceName?.trim() ? r.deviceName : restoreCopy.unknownComputer(),
    size: gigabytes(r.bytes, f.locale),
  });
}

/** Typed or pasted words, split on whitespace and commas. A paste of all 24 fills every box. */
export function splitWords(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((w) => w.trim())
    .filter((w) => w.length > 0);
}

/** "Continue" on the words step needs all 24 filled. */
export function canSubmitWords(words: readonly string[]): boolean {
  return words.length === 24 && words.every((w) => w.trim().length > 0);
}

/** The screen's own phase, so it can tell "show the first step" from "a restore is running". */
export function isBusy(v: View): boolean {
  const k = v.step.kind;
  return k === "working" || k === "checking" || k === "downloading";
}

/** Whether the person can leave without finishing: not while the enrolment is being sent. */
export function canLeave(v: View): boolean {
  return v.step.kind !== "working";
}

/** The ways out of the picker step. "Continue without restoring" is also how a held sync is released. */
export function pickerCanRestore(v: View): boolean {
  const row = v.rows.find((r) => r.id === v.selected);
  return !!row && row.state === "openable";
}
