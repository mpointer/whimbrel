// What the test restore line of the Backups card says (backups phase 3, task c5; spec section 12): "a backup that was
// never restored is a hope". Pure: the facts come from Rust (`BackupCardView.testRestore`), and every state of the
// approved contract is a test that reads the exact words.

import type { BackupCardView } from "../../../../generated/types";
import { t } from "../../../../l10n";
import type { WStatusTone } from "../../../../system";
import { dayLabel, type BackupFormat } from "./backupCardModel";

export interface TestRestoreBlock {
  /** The word beside the colour, or null while a test runs (the spinner and the line say it). */
  statusText: string | null;
  tone: WStatusTone;
  line: string;
  spinner: boolean;
  button: { label: string; enabled: boolean };
}

/** The line, or null when the card has nothing to test: backups off, no key yet, or an account with no backups. */
export function testRestoreBlock(v: BackupCardView, f: BackupFormat): TestRestoreBlock | null {
  const s = v.status;
  if (!v.enabled || !v.keyConfirmed || !s || !s.available || s.access === "none") return null;
  const label = t("Test restore now");
  // A backup running at the same time: the button waits, and the line is the one it already had.
  const backupRuns = v.run.kind === "running";
  const t0 = v.testRestore;
  switch (t0.kind) {
    case "running":
      return { statusText: null, tone: "neutral", line: t("Testing your newest backup."), spinner: true, button: { label, enabled: false } };
    case "needsBackup":
      return { statusText: null, tone: "neutral", line: t("Run a backup first."), spinner: false, button: { label, enabled: false } };
    case "notRun":
      return { statusText: t("Not tested"), tone: "neutral", line: t("Not tested yet."), spinner: false, button: { label, enabled: !backupRuns } };
    case "passed":
      return {
        statusText: t("Passed"),
        tone: "good",
        line: t("Last tested restore: {date}, passed.", { date: dayLabel(t0.atMs, f) }),
        spinner: false,
        button: { label, enabled: !backupRuns },
      };
    case "failed":
      return {
        statusText: t("Failed"),
        tone: "problem",
        line: t("Last tested restore: {date}, failed. Back up again, then test.", { date: dayLabel(t0.atMs, f) }),
        spinner: false,
        button: { label, enabled: !backupRuns },
      };
  }
}
