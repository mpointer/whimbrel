// What the Recovery screen says and does after each answer from the shell (backups phase 3, task d2): the Windows port
// of the Mac's `RecoveryKeyModel` words. Pure, so each outcome is a test. Rows the contract fixes are word for word
// (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, section 2); the rest are the Mac's, with "this PC" wording
// where the Mac says "this Mac". The words themselves never pass through here: the component hands them to the grid.

import type { RecoveryBegun, RecoveryConfirmed, RecoveryProved } from "../../../../generated/types";
import { t } from "../../../../l10n";
import { badWord, lockedLine, restoreCopy } from "./restoreModel";

export type RecoveryStep = "words" | "check" | "saving" | "alreadySaved" | "noSyncKey" | "unavailable";

/** The line under the fields, or null. Never the server's own words. */
export type RecoveryLine = { kind: "wrong"; text: string } | { kind: "failure"; text: string } | null;

export const recoveryCopy = {
  title: () => t("Save your recovery key"),
  libraryKeyTitle: () => t("This computer's library key"),
  libraryKeyHelp: () => t("Opens this computer's library file."),
  openLibraryKey: () => t("Open Capture & Privacy"),
  accountKeyTitle: () => t("Your account recovery key"),
  accountKeyHelp: () => t("Opens your backups on a new computer."),
  copyWords: () => t("Copy words"),
  copied: () => t("Copied"),
  saveAsFile: () => t("Save as file"),
  printQr: () => t("Print QR code"),
  fileNote: () => t("The passphrase protects the file only, not the words or the QR code."),
  filePassphrase: () => t("Passphrase for this file"),
  fileConfirm: () => t("Confirm passphrase"),
  saveFile: () => t("Save file"),
  fileSaved: () => t("File saved."),
  fileFailed: () => t("The file could not be saved. Try again."),
  warning: () =>
    t(
      "If you lose your recovery key and every computer that was signed in, your Whimbrel data cannot be opened by anyone, including us. We cannot reset it. You can start with a new library.",
    ),
  next: () => t("I saved it"),
  cancel: () => t("Cancel"),
  checkPrompt: (p: readonly number[]) => t("To make sure you saved it, type words {a}, {b} and {c}.", { a: p[0], b: p[1], c: p[2] }),
  wordField: (n: number) => t("Word {n}", { n }),
  check: () => t("Check"),
  showWordsAgain: () => t("Show my words again"),
  wrongWords: () => t("Those words do not match. Check your copy and try again."),
  working: () => t("Working..."),
  notSaved: () => t("Your recovery key was not saved. Try again."),
  alreadySaved: () => t("This account already has a recovery key."),
  noSyncKey: () => t("Can't encrypt backups on this computer. Sign in to sync again."),
  unreachable: () => t("Could not reach the server."),
  close: () => t("Close"),
  confirmKey: () => t("Confirm key"),
  replaceKey: () => t("Replace key"),
  confirmIntro: () => t("Type the recovery words you saved, or open your recovery file."),
  replaceIntro: () => t("First, enter the recovery key you have now."),
  replaceWarning: () => t("Your old words and recovery file stop working once the new key is saved."),
  replaceUnreachable: () => t("Could not reach the server. Keep your old words and these new ones until this finishes."),
  notConfirmed: () => t("Your recovery key was not confirmed. Try again."),
  fileUnreadable: () => t("This file could not be read."),
};

/** How long the server pauses recovery after five wrong keys, when it does not say. */
const PAUSE_S = 600;

/** The line under the key fields after "Confirm key" or "Replace key", or null when there is nothing to fix. */
export function provedProblem(p: RecoveryProved, nowMs: number, locale: string): string | null {
  switch (p.kind) {
    case "confirmed":
    case "newWords":
    case "closed":
      return null;
    case "badWord":
      return badWord(p.position);
    case "badChecksum":
      return restoreCopy.badChecksum();
    case "wrongPassphrase":
      return restoreCopy.wrongFilePassphrase();
    case "wrongKey":
      return restoreCopy.wrongKey();
    case "paused":
      return lockedLine(nowMs + (p.retryAfterS ?? PAUSE_S) * 1_000, locale);
    case "noSyncKey":
      return recoveryCopy.noSyncKey();
    case "unreachable":
      return recoveryCopy.unreachable();
    case "notConfirmed":
      return recoveryCopy.notConfirmed();
  }
}

/** The step and message for what opening the screen found. */
export function afterBegin(b: RecoveryBegun): { step: RecoveryStep; text: string | null } {
  switch (b.kind) {
    case "words":
      return { step: "words", text: null };
    case "alreadySaved":
      return { step: "alreadySaved", text: recoveryCopy.alreadySaved() };
    case "noSyncKey":
      return { step: "noSyncKey", text: recoveryCopy.noSyncKey() };
    case "unavailable":
      return { step: "unavailable", text: recoveryCopy.unreachable() };
  }
}

export interface AfterConfirm {
  /** The key is stored: close the screen and look at the card again. */
  done: boolean;
  step: RecoveryStep;
  line: RecoveryLine;
}

/** What "Check" does with the shell's answer. A wrong word is said once and makes no call; a failed save leaves the
 *  words in the shell so the person can try again. */
export function afterConfirm(c: RecoveryConfirmed, replacing = false): AfterConfirm {
  switch (c.kind) {
    case "saved":
      return { done: true, step: "check", line: null };
    case "wrong":
      return { done: false, step: "check", line: { kind: "wrong", text: recoveryCopy.wrongWords() } };
    case "alreadySaved":
      return { done: false, step: "alreadySaved", line: null };
    case "unreachable":
      return { done: false, step: "check", line: { kind: "failure", text: replacing ? recoveryCopy.replaceUnreachable() : recoveryCopy.unreachable() } };
    case "noSyncKey":
      return { done: false, step: "noSyncKey", line: null };
    case "notSaved":
      return { done: false, step: "check", line: { kind: "failure", text: recoveryCopy.notSaved() } };
    case "notOpen":
      // The words are gone (the screen was closed elsewhere): start again from the card.
      return { done: false, step: "unavailable", line: { kind: "failure", text: recoveryCopy.notSaved() } };
  }
}

/** "Check" is enabled once all three fields have text. */
export function canCheck(typed: readonly string[], step: RecoveryStep): boolean {
  return step === "check" && typed.length === 3 && typed.every((w) => w.trim() !== "");
}

/** "Save file" needs a long enough passphrase, typed twice the same. */
export function fileState(passphrase: string, confirmation: string, minChars: number): { canSave: boolean; mismatch: boolean } {
  const long = [...passphrase.normalize("NFC")].length >= minChars;
  const same = passphrase === confirmation;
  return { canSave: long && same, mismatch: confirmation !== "" && !same };
}
