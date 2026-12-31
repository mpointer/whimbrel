// What the Backups card (Settings > Sync & Devices) says, apart from the component: the Windows port of the Mac's
// `BackupCardModel.swift`, from the approved contract (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md,
// section 2). Pure: the facts come from Rust (`BackupCardView`), and every state of the contract is a test that
// reads the exact words. The card never says "backed up" unless the server and the library both say a verified
// backup exists, and a server that cannot be reached is never a green state.

import type { BackupCardView } from "../../../../generated/types";
import { currentLocale, t } from "../../../../l10n";
import type { WStatusTone } from "../../../../system";

/** The ids of the card's buttons. */
export type BackupButtonId =
  | "backUpNow"
  | "pause"
  | "resume"
  | "tryAgain"
  | "copyDetails"
  | "signIn"
  | "freeUpSpace"
  | "updateWhimbrel"
  | "seePlus"
  | "saveRecoveryKey"
  | "confirmKey"
  | "replaceKey"
  // Not built yet: the file backup and downloading.
  | "backUpToFile"
  | "restore"
  | "download";

/** What this build can do. A button outside this set is left off the card until the screen behind it exists. */
export const IMPLEMENTED_BUTTONS: ReadonlySet<BackupButtonId> = new Set<BackupButtonId>([
  "backUpNow",
  "pause",
  "resume",
  "tryAgain",
  "copyDetails",
  "signIn",
  "freeUpSpace",
  "updateWhimbrel",
  "seePlus",
  "saveRecoveryKey",
  "confirmKey",
  "replaceKey",
  "restore",
]);

export interface BackupButton {
  id: BackupButtonId;
  label: string;
  primary: boolean;
  enabled: boolean;
  /** Why it is disabled, shown under it. */
  reason: string | null;
}

export interface BackupCard {
  /** The word beside the colour: never a colour on its own. Null while a backup runs (the bar says it). */
  statusText: string | null;
  tone: WStatusTone;
  line: string;
  lineIsError: boolean;
  /** 0 to 1 while a backup runs. */
  progress: number | null;
  buttons: BackupButton[];
}

/** How dates and sizes read in the card: injected so tests do not depend on the machine's zone or language. */
export interface BackupFormat {
  locale: string;
  timeZone?: string;
}

export function defaultFormat(): BackupFormat {
  return { locale: currentLocale() };
}

const GB = 2 ** 30;
const MB = 2 ** 20;

function time(ms: number, f: BackupFormat): string {
  return new Intl.DateTimeFormat(f.locale, { hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: f.timeZone }).format(ms);
}

/** "12 Nov": the day and the short month. English reads day first, as the contract's examples do ("29 Dec");
 *  another language uses its own order. */
export function dayLabel(ms: number, f: BackupFormat): string {
  const fmt = new Intl.DateTimeFormat(f.locale, { day: "numeric", month: "short", timeZone: f.timeZone });
  if (!f.locale.toLowerCase().startsWith("en")) return fmt.format(ms);
  const parts = fmt.formatToParts(ms);
  const part = (type: string) => parts.find((p) => p.type === type)?.value ?? "";
  return `${part("day")} ${part("month")}`;
}

/** The calendar day of `ms` in the zone, as a number of days, so two of them subtract to whole days. */
function dayNumber(ms: number, f: BackupFormat): number {
  const parts = new Intl.DateTimeFormat("en-US", { year: "numeric", month: "numeric", day: "numeric", timeZone: f.timeZone }).formatToParts(ms);
  const get = (type: string) => Number(parts.find((p) => p.type === type)?.value);
  return Math.round(Date.UTC(get("year"), get("month") - 1, get("day")) / 86_400_000);
}

/** "0.4 GB", "10 GB", "400 MB". Gigabytes from a tenth of a gigabyte up; whole when it is whole. */
export function bytesLabel(n: number, f: BackupFormat): string {
  if (n >= 0.1 * GB) {
    const v = Math.round((n / GB) * 10) / 10;
    return Number.isInteger(v) ? t("{n} GB", { n: v }) : t("{n} GB", { n: new Intl.NumberFormat(f.locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(v) });
  }
  return t("{n} MB", { n: Math.round(n / MB) });
}

/** "120 of 400 MB" or "1.2 of 2.1 GB": one unit for both numbers, the unit of the total. */
export function ofTotal(done: number, total: number, f: BackupFormat): string {
  if (total >= GB) {
    const g = (n: number) => new Intl.NumberFormat(f.locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(n / GB);
    return t("{done} of {total} GB", { done: g(done), total: g(total) });
  }
  return t("{done} of {total} MB", { done: Math.round(done / MB), total: Math.round(total / MB) });
}

/** "today at 03:12", "yesterday at 03:12", "3 days ago", or the day ("12 Nov") past a week. */
export function whenLabel(ms: number, nowMs: number, f: BackupFormat): string {
  const days = dayNumber(nowMs, f) - dayNumber(ms, f);
  if (days < 1) return t("today at {time}", { time: time(ms, f) });
  if (days === 1) return t("yesterday at {time}", { time: time(ms, f) });
  if (days <= 6) return t("{count} days ago", { count: days });
  return dayLabel(ms, f);
}

/** "About 4 minutes left." or null when the pace is not known yet (a negative or missing estimate never shows). */
export function timeLeft(fraction: number, elapsedSeconds: number): string | null {
  if (!(fraction >= 0.02 && fraction < 1 && elapsedSeconds > 0)) return null;
  const remaining = (elapsedSeconds * (1 - fraction)) / fraction;
  if (!Number.isFinite(remaining) || remaining < 0) return null;
  const minutes = Math.max(1, Math.round(remaining / 60));
  if (minutes === 1) return t("About 1 minute left.");
  if (minutes < 60) return t("About {count} minutes left.", { count: minutes });
  const hours = Math.round(minutes / 60);
  return hours === 1 ? t("About 1 hour left.") : t("About {count} hours left.", { count: hours });
}

function button(id: BackupButtonId, label: string, opts: { primary?: boolean; enabled?: boolean; reason?: string } = {}): BackupButton {
  return { id, label, primary: opts.primary ?? false, enabled: opts.enabled ?? true, reason: opts.reason ?? null };
}

const backUpNow = () => button("backUpNow", t("Back up now"));
const seePlus = () => button("seePlus", t("See Plus"));
const tryAgain = () => button("tryAgain", t("Try again"));

function card(
  statusText: string | null,
  tone: WStatusTone,
  line: string,
  extra: { error?: boolean; progress?: number; buttons?: BackupButton[] } = {},
): BackupCard {
  return {
    statusText,
    tone,
    line,
    lineIsError: extra.error ?? false,
    progress: extra.progress ?? null,
    buttons: (extra.buttons ?? []).filter((b) => IMPLEMENTED_BUTTONS.has(b.id)),
  };
}

/** The reason after "Backups are failing:" for a code, and the one fix button that goes with it. */
export function failureReason(code: string): { reason: string; fix: BackupButtonId } {
  switch (code) {
    case "offline":
      return { reason: t("no internet"), fix: "tryAgain" };
    case "storage_full":
      return { reason: t("backup storage is full"), fix: "tryAgain" };
    case "signed_out":
    case "session_expired":
    case "device_unavailable":
      return { reason: t("you are signed out of Google"), fix: "signIn" };
    case "incompatible":
      return { reason: t("this version is too old, update Whimbrel"), fix: "updateWhimbrel" };
    case "server_error":
    case "not_set_up":
    case "incomplete_upload":
    case "too_large":
      return { reason: t("the server had a problem"), fix: "tryAgain" };
    default:
      return { reason: t("something went wrong"), fix: "tryAgain" };
  }
}

function fixButton(id: BackupButtonId): BackupButton {
  switch (id) {
    case "signIn":
      return button("signIn", t("Sign in"));
    case "freeUpSpace":
      return button("freeUpSpace", t("Free up space"));
    case "updateWhimbrel":
      return button("updateWhimbrel", t("Update Whimbrel"));
    default:
      return tryAgain();
  }
}

function failing(reason: string, fix: BackupButtonId): BackupCard {
  return card(t("Needs attention"), "problem", t("Backups are failing: {reason}.", { reason }), {
    error: true,
    buttons: [button("copyDetails", t("Copy details")), fixButton(fix)],
  });
}

/** The card for these facts, or null while there is nothing to say yet (the status has not come back) or the person
 *  is not signed in (the Sync card above already says so). */
export function makeBackupCard(i: BackupCardView, f: BackupFormat = defaultFormat()): BackupCard | null {
  const lastVerified = i.lastVerifiedMs ?? null;

  // The server could not be asked. Never a green state: the last known line, then "Try again".
  if (i.statusFailureCode) {
    if (i.statusFailureCode === "signed_out" || i.statusFailureCode === "session_expired") return null;
    if (i.statusFailureCode === "not_set_up") return card(t("Not available"), "neutral", t("Backups are not set up on this server."));
    let line = t("Could not reach the server.");
    if (lastVerified !== null) line += " " + t("Last backup {when}.", { when: whenLabel(lastVerified, i.nowMs, f) });
    return card(t("Offline"), "neutral", line, { buttons: [tryAgain()] });
  }
  const s = i.status;
  if (!s) return null;

  if (!s.available) return card(t("Not available"), "neutral", t("Backups are not set up on this server."));
  if (s.reason === "not_rolled_out") return card(t("Not available"), "neutral", t("Backups are not open to your account yet."));
  if (s.access === "restore_only") {
    const until = s.restorableUntil != null ? dayLabel(s.restorableUntil, f) : "";
    return card(t("Plan ended"), "warning", t("Your backups are kept until {date}. You can restore them.", { date: until }), {
      buttons: [seePlus(), button("restore", t("Restore")), button("download", t("Download"))],
    });
  }
  if (s.access !== "full" || !s.eligible) {
    // The server's words, then the plain pointer to Plus (the server's own free-plan message already says it).
    const said = s.message ?? "";
    const line = said.toLowerCase().includes("included in plus") ? said : [said, t("Included in Plus.")].filter((p) => p !== "").join(" ");
    return card(t("Not included"), "neutral", line, {
      buttons: [button("saveRecoveryKey", t("Save recovery key")), button("backUpToFile", t("Back up to a file")), seePlus()],
    });
  }

  // An account that can back up.
  if (!i.groupKeyPresent) {
    return card(t("Needs attention"), "problem", t("Can't encrypt backups on this computer. Sign in to sync again."), { error: true });
  }
  const keyButtons = [button("confirmKey", t("Confirm key"), { primary: true }), button("replaceKey", t("Replace key"))];
  // Another computer saved the key: this one shows it holds it too before its backups start.
  if (s.recoveryKeyExists && !i.keyConfirmed) {
    return card(t("Setup needed"), "neutral", t("Confirm your recovery key to turn on backups."), { buttons: keyButtons });
  }
  if (!s.recoveryKeyExists) {
    return card(t("Setup needed"), "neutral", t("Save your recovery key to turn on backups."), { buttons: [button("saveRecoveryKey", t("Save recovery key"))] });
  }

  const run = i.run;
  if (run.kind === "running") {
    const first = lastVerified === null;
    const left = timeLeft(run.fraction, run.elapsedSeconds);
    const line = left !== null && run.totalBytes > 0 ? t("Backing up: {size}. {left}", { size: ofTotal(run.doneBytes, run.totalBytes, f), left }) : t("Working...");
    if (first) return card(null, "neutral", line, { progress: run.fraction, buttons: [button("pause", t("Pause"))] });
    return card(null, "neutral", line, {
      progress: run.fraction,
      buttons: [button("backUpNow", t("Backing up..."), { enabled: false, reason: t("A backup is already running.") })],
    });
  }
  if (run.kind === "paused") {
    return card(t("Paused"), "neutral", t("Paused at {size}.", { size: ofTotal(run.doneBytes, run.totalBytes, f) }), { buttons: [button("resume", t("Resume"))] });
  }

  const code = i.lastFailureCode ?? null;
  if (code === "source_corrupt") {
    const line = lastVerified !== null ? t("Your library has an error. Your last good backup is from {date}.", { date: dayLabel(lastVerified, f) }) : t("Your library has an error.");
    return card(t("Needs attention"), "problem", line, { error: true });
  }
  if (s.hardCapReached || code === "storage_full") {
    return card(t("Needs attention"), "problem", t("Backups are full ({size}). Nothing was deleted.", { size: bytesLabel(s.hardCapBytes, f) }), { error: true });
  }
  if (code === "retired_bytes") {
    return card(
      t("Waiting"),
      "warning",
      t("Your old backups from before the fresh start are over the storage limit, so new backups wait while they clear. They clear after 30 days at the latest."),
    );
  }
  if (i.wait?.kind === "disk") return failing(t("the disk is full (needs {size})", { size: bytesLabel(i.wait.neededBytes, f) }), "freeUpSpace");
  if (i.health === "failing" || i.health === "overdue") {
    if (code && i.failuresInRow > 0) {
      const r = failureReason(code);
      return failing(r.reason, r.fix);
    }
    // Seven days without a backup and no failure on record: the computer was not able to try.
    const ago = lastVerified !== null ? whenLabel(lastVerified, i.nowMs, f) : "";
    return card(t("Needs attention"), "problem", t("Last backup {when}. This computer was asleep or offline.", { when: ago }), { error: true, buttons: [backUpNow()] });
  }
  // Backups work, but the computer that saved the key was signed out and may have saved one of its own. After every
  // state where a backup is running or failing: this must not hide those.
  if (s.reconfirmNeeded) {
    return card(t("Confirm key"), "warning", t("The computer that saved your recovery key was signed out. Confirm or replace your key."), {
      buttons: [...keyButtons, backUpNow()],
    });
  }
  if (i.busyElsewhere) {
    return card(t("Waiting"), "neutral", t("Another computer is backing up. This one will try again soon."), { buttons: [backUpNow()] });
  }
  if (i.wait?.kind === "power") return card(t("Waiting"), "neutral", t("Waiting for power."), { buttons: [backUpNow()] });
  if (i.wait?.kind === "wifi") return card(t("Waiting"), "neutral", t("Waiting for Wi-Fi."), { buttons: [backUpNow()] });

  if (lastVerified === null) return card(t("Waiting"), "neutral", t("No backups yet."), { buttons: [backUpNow()] });
  const whenText = whenLabel(lastVerified, i.nowMs, f);
  if (s.softCapReached) {
    return card(t("Getting full"), "warning", t("Getting full: backups use {used} of {limit}.", { used: bytesLabel(s.bytesStored, f), limit: bytesLabel(s.hardCapBytes, f) }), {
      buttons: [backUpNow()],
    });
  }
  if (i.health === "behind") {
    return card(t("Behind"), "warning", t("Last backup {when}. This computer was asleep or offline.", { when: whenText }), { buttons: [backUpNow()] });
  }
  return card(t("Up to date"), "good", t("Last backup {when}. {size} stored.", { when: whenText, size: bytesLabel(s.bytesStored, f) }), {
    // Replace key: for someone whose words another person has seen.
    buttons: [backUpNow(), button("restore", t("Restore")), button("replaceKey", t("Replace key"))],
  });
}

/** What "Copy details" puts on the clipboard: the code and the library's own words, and the version. Never a token
 *  or a key (the library never puts one in a message). */
export function copyDetails(i: Pick<BackupCardView, "lastFailureCode" | "lastFailureMessage">, appVersion: string): string {
  const lines = [`Whimbrel ${appVersion}`];
  if (i.lastFailureCode) {
    lines.push(`Backup problem: ${i.lastFailureCode}`);
    if (i.lastFailureMessage) lines.push(i.lastFailureMessage);
  } else {
    lines.push("No backup problem is on record.");
  }
  return lines.join("\n");
}
