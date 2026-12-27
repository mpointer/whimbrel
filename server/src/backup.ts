/** Hosted backups and account recovery (docs/superpowers/specs/2026-11-29-backups-restore-design.md,
 * phase 2, and its section 19 for what was decided while building it).
 *
 * The server stores ciphertext it cannot read: sealed chunks and sealed manifests in R2, and one small
 * locked blob (the group key wrapped under the account recovery key) plus an Ed25519 public key in the
 * registry. Nothing here ever sees a key, a table name or a row.
 *
 * R2 layout: `a/<account id>/c/<chunk id>` and `a/<account id>/m/<snapshot id>`. Every key is built by
 * `chunkKey`, `manifestKey` and `accountPrefix` from an account id the SESSION carries, never from the
 * request, and those functions refuse any id that is not a plain token, so a key cannot leave its prefix. */

import type { KVNamespace, R2Bucket } from "@cloudflare/workers-types";
import { emailList, isEmailAllowed, isOpenSignIn, isUnlimited } from "./allowlist";
import { EMAIL_FROM, EMAIL_REPLY_TO, sendEmail } from "./email";
import { tolerateMissingBackupTables, type AccountRecord, type SqlExecutor, type SqlRow } from "./accounts";

const MINUTE = 60 * 1000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export const BACKUP_LIMITS = {
  /** One sealed chunk or manifest, in bytes (spec section 10). */
  maxObjectBytes: 16 * 1024 * 1024,
  /** A sealed object is at least version (1) + nonce (12) + tag (16) bytes. */
  minObjectBytes: 29,
  /** The sealed-object format byte (`core/backup` `SEALED_VERSION`). */
  sealedVersion: 1,
  /** Warn at 5 GB, stop at 10 GB, per account across all its computers (Mike, section 16). */
  softCapBytes: 5 * 1024 ** 3,
  hardCapBytes: 10 * 1024 ** 3,
  /** An upload or download session lives this long (spec section 4). */
  sessionTtlMs: 6 * HOUR,
  /** GC holds the upload slot this long at a time, extended as it proceeds, so a crashed pass frees it fast. */
  gcClaimMs: 10 * 60 * 1000,
  /** Most chunk ids one commit or one `missing` call may list. */
  maxChunksPerCall: 20_000,
  /** Computers (series) per account; one idle for 60 days is retired to make room. */
  maxSeries: 3,
  seriesIdleMs: 60 * DAY,
  /** begin returns 409 already_done when a verified snapshot of the series is this recent. */
  alreadyDoneMs: 20 * HOUR,
  beginsPerHour: 30,
  /** Restore-only window after a plan lapses (same number as RETIRED_DB_MS). */
  lapseGraceMs: 30 * DAY,
  /** A before-restore snapshot is kept this long, outside the retention count. */
  beforeRestoreKeepMs: 30 * DAY,
  /** Old backups of a reset account are kept this long (same as a retired database). */
  retiredKeepMs: 30 * DAY,
  /** An unreferenced object is never collected before it is this old (spec section 6.1). */
  gcMinAgeMs: 48 * HOUR,
  /** Recovery proofs: this many wrong ones, then a pause (spec section 13). */
  recoveryFailLimit: 5,
  recoveryFailWindowMs: 10 * MINUTE,
  challengeTtlMs: 5 * MINUTE,
  challengesPerWindow: 10,
  /** Cron budgets per run. Workers Paid allows 10,000 subrequests an invocation (spec section 17.5). */
  gcAccountsPerRun: 25,
  gcListPages: 100,
  gcDeleteCallsPerAccount: 20,
  purgeBatchesPerRun: 10,
  purgeRowsPerRun: 10,
  lapseAccountsPerRun: 50,
  warnAccountsPerRun: 100,
  /** An account-delete purge sweeps twice, this far apart, to catch an upload session that was still open. */
  sweepGapMs: 7 * HOUR,
} as const;
export type BackupLimits = { -readonly [K in keyof typeof BACKUP_LIMITS]: number };

/** The slice of an R2 bucket this module uses (a test fills it in memory; `R2Bucket` fits). */
export interface BackupObject {
  key: string;
  size: number;
  uploaded: Date;
}
export interface BackupBucket {
  head(key: string): Promise<BackupObject | null>;
  get(key: string): Promise<{ body: ReadableStream; size: number } | null>;
  put(key: string, value: ArrayBuffer): Promise<unknown>;
  delete(keys: string | string[]): Promise<void>;
  list(options: { prefix: string; limit?: number; cursor?: string }): Promise<{ objects: BackupObject[]; truncated: boolean; cursor?: string }>;
}

// ---------------------------------------------------------------------------------------------
// Entitlement

export type BackupAccess = "full" | "restore_only" | "none";

/** An end date still ahead: a paid period, or a free row with one, which is a trial or a gift. */
function hasPlanTime(account: Pick<AccountRecord, "planUntilUnixMs">, now: number): boolean {
  return account.planUntilUnixMs != null && account.planUntilUnixMs > now;
}

/** The one place that decides what a plan unlocks for backups (spec section 10). `full`: upload and
 * restore (any account whose plan end is still ahead: Plus, legacy Cloud, a trial or a gift). `restore_only`:
 * a plan that ended less than 30 days ago keeps restore and download. `none`: no end date, or a lapse past 30 days.
 * A lapse is either a paid row whose period ended or the free row the webhook writes with the end time in
 * `plan_until`, so both read the same column. Never looks at the device: callers refuse revoked devices
 * and the headless runner before they get here. */
export function backupAccess(account: Pick<AccountRecord, "plan" | "planUntilUnixMs">, now: number, limits: BackupLimits = BACKUP_LIMITS): BackupAccess {
  if (hasPlanTime(account, now)) return "full";
  const until = account.planUntilUnixMs;
  if (until != null && now < until + limits.lapseGraceMs) return "restore_only";
  return "none";
}

/** What this deployment grants. The hosted relay (OPEN_SIGN_IN on) sells backups with the plan, so it is
 * `backupAccess`. A self-hosted relay has no billing, and its owner points the Worker at their own bucket
 * (spec section 10: unlimited, their cost), so every account is `full`, as the device limit also does not
 * apply there (`hasDeviceLimit`). An account in UNLIMITED_EMAILS is `full` whatever its end date. */
export function backupAccessFor(env: { OPEN_SIGN_IN?: string; UNLIMITED_EMAILS?: string }, account: Pick<AccountRecord, "email" | "plan" | "planUntilUnixMs">, now: number, limits: BackupLimits = BACKUP_LIMITS, removedAt: number | null = null): BackupAccess {
  if (!isOpenSignIn(env) || isUnlimited(account.email, env.UNLIMITED_EMAILS)) return "full";
  return backupAccess({ plan: account.plan, planUntilUnixMs: lapsedAt(account.planUntilUnixMs, removedAt) }, now, limits);
}

/** When an account's lapse counts from: its plan end, or its removal from UNLIMITED_EMAILS if that is later.
 * With no end date there is no lapse (nothing is ever deleted), so a removal changes nothing. */
export function lapsedAt(planUntil: number | null, removedAt: number | null): number | null {
  return planUntil == null ? null : Math.max(planUntil, removedAt ?? planUntil);
}

/** `lapsedAt` in SQL, for account `a` and its mark `l`. The plan end must be checked as not NULL beside it. */
const LAPSED_AT = "MAX(a.plan_until_unix_ms, COALESCE(l.removed_at_unix_ms, 0))";
/** The mark does not stand for a listed account: none, or a removal the nightly job has recorded. */
const NOT_MARKED_LISTED = "(l.account_id IS NULL OR l.removed_at_unix_ms IS NOT NULL)";

/** For an account that is not listed now: when it was removed, or null if it never was. Still marked listed
 * means no nightly run has seen the removal yet, so it counts from `now`. Null before migration 0012. */
export async function removedFromListAt(db: SqlExecutor, accountId: string, now: number): Promise<number | null> {
  let removedAt: number | null = null;
  await tolerateMissingBackupTables("removedFromListAt", async () => {
    const [row] = await db.execute("SELECT removed_at_unix_ms AS at FROM backup_listed WHERE account_id = ?", [accountId]);
    if (row) removedAt = nOrNull(row.at) ?? now;
  });
  return removedAt;
}

/** Nightly, before lapse deletion: marks every listed account, and stamps `now` on a marked one that has
 * left the list. Matching is in code, as access is decided, so SQL only narrows the accounts to look at:
 * the ones it can match, and any with a character outside printable ASCII, which it may not. */
export async function recordListed(db: SqlExecutor, unlimitedCsv: string | undefined, now: number): Promise<void> {
  const rows = await db.execute(
    "SELECT a.id AS id, a.email AS email FROM account a WHERE NOT (" + NOT_UNLIMITED + ") OR a.email GLOB '*[^ -~]*'",
    [unlimitedParam(unlimitedCsv)],
  );
  const listed = rows.filter((r) => isUnlimited(r.email as string, unlimitedCsv)).map((r) => r.id as string);
  for (const id of listed) {
    await db.execute("INSERT INTO backup_listed (account_id, removed_at_unix_ms) VALUES (?, NULL) ON CONFLICT(account_id) DO UPDATE SET removed_at_unix_ms = NULL", [id]);
    // An inactivity warning from before the listing must not count after it.
    await db.execute("UPDATE account SET warned_at_unix_ms = NULL WHERE id = ? AND warned_at_unix_ms IS NOT NULL", [id]);
  }
  await db.execute("UPDATE backup_listed SET removed_at_unix_ms = ? WHERE removed_at_unix_ms IS NULL AND account_id NOT IN (SELECT value FROM json_each(?))", [now, JSON.stringify(listed)]);
}

/** SQL for "account `a` is not in UNLIMITED_EMAILS", taking `unlimitedParam` as its one parameter. It sits
 * inside the queries, not after them, so listed accounts never use up a per-run LIMIT. An empty list matches
 * nobody. */
const NOT_UNLIMITED = "LOWER(TRIM(a.email)) NOT IN (SELECT value FROM json_each(?))";
const unlimitedParam = (csv: string | undefined): string => JSON.stringify(emailList(csv));

/** When a lapsed plan's backups stop being restorable, or null when there is no lapse. */
export function restorableUntil(account: Pick<AccountRecord, "planUntilUnixMs">, limits: BackupLimits = BACKUP_LIMITS, removedAt: number | null = null): number | null {
  const from = lapsedAt(account.planUntilUnixMs, removedAt);
  return from == null ? null : from + limits.lapseGraceMs;
}

/** Rollout flag. On the hosted relay (OPEN_SIGN_IN on) it FAILS CLOSED: an unset or empty `BACKUP_EMAILS`
 * refuses everyone, so a missing var can never open backups to every account; list emails to allow them,
 * or set `*` to open it to all hosted accounts on purpose. A self-hosted relay (OPEN_SIGN_IN off) has no
 * plans and keeps "unset or empty means everyone". */
export function backupRolledOut(env: { BACKUP_EMAILS?: string; OPEN_SIGN_IN?: string }, email: string): boolean {
  const csv = (env.BACKUP_EMAILS ?? "").trim();
  if (csv === "") return !isOpenSignIn(env);
  if (csv === "*") return true;
  return isEmailAllowed(email, csv);
}

// ---------------------------------------------------------------------------------------------
// Keys

const SAFE_ID = /^[A-Za-z0-9-]{1,64}$/;
const CHUNK_ID = /^[0-9a-f]{64}$/;

/** Same rule as `core/backup` `is_chunk_id`: 64 lower-case hex characters. */
export const isChunkId = (s: unknown): s is string => typeof s === "string" && CHUNK_ID.test(s);
/** Account, snapshot and series ids: letters, digits and dashes only (UUIDs), so no id can carry a slash or a dot. */
export const isSafeId = (s: unknown): s is string => typeof s === "string" && SAFE_ID.test(s);

function safeId(s: string, what: string): string {
  if (!isSafeId(s)) throw new Error(`backup: bad ${what}`);
  return s;
}

export const accountPrefix = (accountId: string) => `a/${safeId(accountId, "account id")}/`;
export const chunkKey = (accountId: string, chunkId: string) => {
  if (!isChunkId(chunkId)) throw new Error("backup: bad chunk id");
  return `${accountPrefix(accountId)}c/${chunkId}`;
};
export const manifestKey = (accountId: string, snapshotId: string) => `${accountPrefix(accountId)}m/${safeId(snapshotId, "snapshot id")}`;

/** `c/<id>` or `m/<id>` under an account prefix, or null for any other key. */
function parseKey(prefix: string, key: string): { kind: "chunk" | "manifest"; id: string } | null {
  if (!key.startsWith(prefix)) return null;
  const rest = key.slice(prefix.length);
  if (rest.startsWith("c/") && isChunkId(rest.slice(2))) return { kind: "chunk", id: rest.slice(2) };
  if (rest.startsWith("m/") && isSafeId(rest.slice(2))) return { kind: "manifest", id: rest.slice(2) };
  return null;
}

// ---------------------------------------------------------------------------------------------
// Small helpers

export async function sha256Hex(s: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export function toB64(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s);
}

/** Standard or URL-safe base64, padded or not. null when it is not base64. */
export function fromB64(s: unknown): Uint8Array<ArrayBuffer> | null {
  if (typeof s !== "string" || s.length === 0 || s.length > 4096) return null;
  const std = s.replace(/-/g, "+").replace(/_/g, "/");
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(std)) return null;
  try {
    const bin = atob(std.padEnd(Math.ceil(std.length / 4) * 4, "="));
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}

const n = (v: unknown): number => (v == null ? 0 : Number(v));
const nOrNull = (v: unknown): number | null => (v == null ? null : Number(v));

/** Chunk ids are stored as one string of concatenated 64-character ids. */
export const packIds = (ids: string[]) => ids.join("");
export function unpackIds(s: string): string[] {
  const out: string[] = [];
  for (let i = 0; i + 64 <= s.length; i += 64) out.push(s.slice(i, i + 64));
  return out;
}

// ---------------------------------------------------------------------------------------------
// Retention (a port of core/backup/src/retention.rs: 14 daily, 8 weekly, 12 monthly, UTC)

export interface Retention {
  daily: number;
  weekly: number;
  monthly: number;
}
export const DEFAULT_RETENTION: Retention = { daily: 14, weekly: 8, monthly: 12 };
export interface SnapRef {
  id: string;
  createdAtUnixMs: number;
}

function isoWeekKey(day: string): string {
  const d = new Date(`${day}T00:00:00Z`);
  d.setUTCDate(d.getUTCDate() + 3 - ((d.getUTCDay() + 6) % 7)); // the Thursday of this ISO week
  const year = d.getUTCFullYear();
  const jan4 = new Date(Date.UTC(year, 0, 4));
  const week = 1 + Math.round(((d.getTime() - jan4.getTime()) / DAY - 3 + ((jan4.getUTCDay() + 6) % 7)) / 7);
  return `${year}-${String(week).padStart(2, "0")}`;
}

/** The ids to keep. A weekly is the last daily of an ISO week and a monthly the last daily of a calendar
 * month; days, weeks and months are UTC, from the server's created time, never a device clock. */
export function selectKeep(snaps: SnapRef[], policy: Retention = DEFAULT_RETENTION): Set<string> {
  const byDay = new Map<string, SnapRef>();
  for (const s of snaps) {
    const day = new Date(s.createdAtUnixMs).toISOString().slice(0, 10);
    const cur = byDay.get(day);
    if (!cur || s.createdAtUnixMs > cur.createdAtUnixMs || (s.createdAtUnixMs === cur.createdAtUnixMs && s.id > cur.id)) byDay.set(day, s);
  }
  const days = [...byDay.keys()].sort().reverse(); // newest first
  const keep = new Set<string>(days.slice(0, policy.daily).map((d) => byDay.get(d)!.id));
  const weeks = new Map<string, SnapRef>();
  const months = new Map<string, SnapRef>();
  for (const day of [...days].reverse()) {
    weeks.set(isoWeekKey(day), byDay.get(day)!);
    months.set(day.slice(0, 7), byDay.get(day)!);
  }
  for (const k of [...weeks.keys()].sort().reverse().slice(0, policy.weekly)) keep.add(weeks.get(k)!.id);
  for (const k of [...months.keys()].sort().reverse().slice(0, policy.monthly)) keep.add(months.get(k)!.id);
  return keep;
}

// ---------------------------------------------------------------------------------------------
// Sessions: a bearer token in KV (spec section 4), minted by `begin`, looked up on every chunk request

export interface BackupSession {
  account: string;
  device: string;
  snapshot: string;
  mode: "upload" | "restore";
  kind: "daily" | "before_restore";
  series: string;
  expires: number;
  /** Bytes the account could add at begin (hard cap minus stored). Informational: the binding check is the
   * atomic reservation in `backup_account` (`reserveBytes`). */
  budget: number;
}

const sessionKey = (hash: string) => `bk:${hash}`;

export async function createSession(kv: KVNamespace, s: Omit<BackupSession, "expires">, now: number, ttlMs: number): Promise<{ token: string; session: BackupSession }> {
  const raw = crypto.getRandomValues(new Uint8Array(32));
  const token = toB64(raw).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  const session: BackupSession = { ...s, expires: now + ttlMs };
  await kv.put(sessionKey(await sha256Hex(token)), JSON.stringify(session), { expirationTtl: Math.max(60, Math.ceil(ttlMs / 1000)) });
  return { token, session };
}

/** The live session for a bearer token, or null (missing, unknown, malformed or expired). */
export async function readSession(kv: KVNamespace, token: string | null, now: number): Promise<BackupSession | null> {
  if (!token || token.length < 20 || token.length > 200) return null;
  let raw: string | null;
  try {
    raw = await kv.get(sessionKey(await sha256Hex(token)));
  } catch (err) {
    console.error("backup session read failed", err);
    return null;
  }
  if (!raw) return null;
  try {
    const s = JSON.parse(raw) as BackupSession;
    if (!isSafeId(s.account) || !isSafeId(s.snapshot) || !isSafeId(s.device) || !isSafeId(s.series) || typeof s.expires !== "number") return null;
    return s.expires > now ? s : null;
  } catch {
    return null;
  }
}

/** Takes the account's single upload slot for a new session, in ONE statement. A slot held by a live
 * session of another computer is refused (null); the same computer, a slot whose session has expired, or a
 * slot whose holder is no longer an approved device (revoked, or signed out by a recovery enrol),
 * takes over, and what the old session had reserved is counted as stored until the next commit or GC
 * recomputes it (conservative). Returns what the account has stored, which the budget is computed from. */
export async function claimUploadSlot(db: SqlExecutor, accountId: string, deviceId: string, sessionId: string, expires: number, now: number): Promise<number | null> {
  await ensureBackupAccount(db, accountId);
  const rows = await db.execute(
    "UPDATE backup_account SET bytes_stored = bytes_stored + bytes_pending, bytes_pending = 0, upload_session_id = ?, upload_device_id = ?, upload_session_expires_unix_ms = ? WHERE account_id = ? AND (upload_session_id IS NULL OR upload_session_expires_unix_ms <= ? OR (upload_session_id NOT LIKE 'gc:%' AND (upload_device_id = ? OR NOT EXISTS (SELECT 1 FROM device d WHERE d.id = backup_account.upload_device_id AND d.account_id = backup_account.account_id AND d.status = 'approved')))) RETURNING bytes_stored",
    [sessionId, deviceId, expires, accountId, now, deviceId],
  );
  return rows.length ? n(rows[0].bytes_stored) : null;
}

/** Reserves `bytes` against the hard cap for the session that holds the slot, in ONE statement, so no
 * number of parallel sessions or parallel puts can together pass the cap. false: over the cap, or the
 * session no longer holds the slot (`slotHeld` tells which). */
export async function reserveBytes(db: SqlExecutor, accountId: string, sessionId: string, bytes: number, hardCap: number): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE backup_account SET bytes_pending = bytes_pending + ? WHERE account_id = ? AND upload_session_id = ? AND bytes_stored + bytes_pending + ? <= ? RETURNING bytes_pending",
    [bytes, accountId, sessionId, bytes, hardCap],
  );
  return rows.length === 1;
}

export async function releaseBytes(db: SqlExecutor, accountId: string, sessionId: string, bytes: number): Promise<void> {
  await db.execute("UPDATE backup_account SET bytes_pending = MAX(0, bytes_pending - ?) WHERE account_id = ? AND upload_session_id = ?", [bytes, accountId, sessionId]);
}

export async function slotHeld(db: SqlExecutor, accountId: string, sessionId: string): Promise<boolean> {
  return (await db.execute("SELECT 1 AS ok FROM backup_account WHERE account_id = ? AND upload_session_id = ?", [accountId, sessionId])).length > 0;
}

/** Commit step 1: frees the slot in ONE statement and counts everything the session reserved as stored, so
 * a later put of that session cannot reserve and nothing reserved is lost. false: not the slot holder. */
export async function closeUploadSlot(db: SqlExecutor, accountId: string, sessionId: string): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE backup_account SET bytes_stored = bytes_stored + bytes_pending, bytes_pending = 0, upload_session_id = NULL, upload_device_id = NULL, upload_session_expires_unix_ms = NULL WHERE account_id = ? AND upload_session_id = ? RETURNING 1 AS ok",
    [accountId, sessionId],
  );
  return rows.length === 1;
}

/** Gives the slot back without a commit (begin refused after it had claimed the slot). Nothing is pending
 * at that point (the claim just moved it into stored), so only the holder fields are cleared. */
export async function releaseUploadSlot(db: SqlExecutor, accountId: string, sessionId: string): Promise<void> {
  await db.execute(
    "UPDATE backup_account SET upload_session_id = NULL, upload_device_id = NULL, upload_session_expires_unix_ms = NULL WHERE account_id = ? AND upload_session_id = ?",
    [accountId, sessionId],
  );
}

/** Undoes the close when the snapshot insert failed, if no other session took the slot meanwhile. */
export async function reopenUploadSlot(db: SqlExecutor, accountId: string, sessionId: string, deviceId: string, expires: number): Promise<void> {
  await db.execute(
    "UPDATE backup_account SET upload_session_id = ?, upload_device_id = ?, upload_session_expires_unix_ms = ? WHERE account_id = ? AND upload_session_id IS NULL",
    [sessionId, deviceId, expires, accountId],
  );
}

/** Commit step 2, after the listing and the close: the real total, never lower than what is already counted
 * (a put that reserved while the commit was listing is counted by the close even though its object landed
 * after the listing), and no reservation is touched (another computer may have taken the freed slot).
 * Retries no longer inflate the count (a put reserves only its growth), and GC recomputes exactly. */
export async function settleCommit(db: SqlExecutor, accountId: string, total: number): Promise<void> {
  await db.execute("UPDATE backup_account SET bytes_stored = MAX(bytes_stored, ?) WHERE account_id = ?", [total, accountId]);
}

/** The caller's device must still be approved and the account not mid-deletion: a revoked device, a
 * recovery enrol that signed it out and a deleted account all end their sessions at the next request. */
export async function sessionHolderLive(db: SqlExecutor, s: BackupSession): Promise<boolean> {
  const rows = await db.execute(
    "SELECT 1 AS ok FROM device d JOIN account a ON a.id = d.account_id WHERE d.id = ? AND d.account_id = ? AND d.status = 'approved' AND a.deleting_since_unix_ms IS NULL",
    [s.device, s.account],
  );
  return rows.length > 0;
}

// ---------------------------------------------------------------------------------------------
// R2 listing

/** Every object under `prefix`. `complete` is false when `maxPages` ran out first. */
export async function listAll(bucket: BackupBucket, prefix: string, maxPages: number): Promise<{ objects: BackupObject[]; complete: boolean }> {
  const objects: BackupObject[] = [];
  let cursor: string | undefined;
  for (let page = 0; page < maxPages; page++) {
    const r = await bucket.list({ prefix, limit: 1000, cursor });
    objects.push(...r.objects);
    if (!r.truncated) return { objects, complete: true };
    cursor = r.cursor;
  }
  return { objects, complete: false };
}

// ---------------------------------------------------------------------------------------------
// Registry access

export interface BackupAccountRow {
  accountId: string;
  recoveryBlob: string | null;
  verifierPublicKey: string | null;
  recoveryVersion: number | null;
  recoveryUpdatedAtUnixMs: number | null;
  lastBackupAtUnixMs: number | null;
  bytesStored: number;
}

const ba = (r: SqlRow): BackupAccountRow => ({
  accountId: r.account_id as string,
  recoveryBlob: (r.recovery_blob as string | null) ?? null,
  verifierPublicKey: (r.verifier_public_key as string | null) ?? null,
  recoveryVersion: nOrNull(r.recovery_version),
  recoveryUpdatedAtUnixMs: nOrNull(r.recovery_updated_at_unix_ms),
  lastBackupAtUnixMs: nOrNull(r.last_backup_at_unix_ms),
  bytesStored: n(r.bytes_stored),
});

const BA_COLUMNS = "account_id, recovery_blob, verifier_public_key, recovery_version, recovery_updated_at_unix_ms, last_backup_at_unix_ms, bytes_stored";

export async function getBackupAccount(db: SqlExecutor, accountId: string): Promise<BackupAccountRow | null> {
  const rows = await db.execute(`SELECT ${BA_COLUMNS} FROM backup_account WHERE account_id = ?`, [accountId]);
  return rows.length ? ba(rows[0]) : null;
}

export async function ensureBackupAccount(db: SqlExecutor, accountId: string): Promise<void> {
  await db.execute("INSERT OR IGNORE INTO backup_account (account_id) VALUES (?)", [accountId]);
}

export async function putRecovery(db: SqlExecutor, accountId: string, deviceId: string, blobB64: string, verifierB64: string, version: number, now: number): Promise<void> {
  await ensureBackupAccount(db, accountId);
  await db.execute(
    "UPDATE backup_account SET recovery_blob = ?, verifier_public_key = ?, recovery_version = ?, recovery_updated_at_unix_ms = ?, recovery_set_by_device = ? WHERE account_id = ?",
    [blobB64, verifierB64, version, now, deviceId, accountId],
  );
}

/** True when the device that last set the recovery key has since been revoked: a revoked device may have
 * installed a key of its own, so the apps ask the owner to confirm (or replace) it. */
export async function recoveryNeedsReconfirm(db: SqlExecutor, accountId: string): Promise<boolean> {
  const rows = await db.execute(
    "SELECT 1 AS ok FROM backup_account b JOIN device d ON d.id = b.recovery_set_by_device WHERE b.account_id = ? AND b.recovery_blob IS NOT NULL AND d.status = 'revoked'",
    [accountId],
  );
  return rows.length > 0;
}

export interface SnapshotRow {
  id: string;
  seriesId: string;
  kind: "daily" | "before_restore";
  createdAtUnixMs: number;
  verifiedAtUnixMs: number | null;
  retiredAtUnixMs: number | null;
  keepUntilUnixMs: number | null;
  bytes: number;
  chunkCount: number;
}

const snap = (r: SqlRow): SnapshotRow => ({
  id: r.id as string,
  seriesId: r.series_id as string,
  kind: r.kind === "before_restore" ? "before_restore" : "daily",
  createdAtUnixMs: n(r.created_at_unix_ms),
  verifiedAtUnixMs: nOrNull(r.verified_at_unix_ms),
  retiredAtUnixMs: nOrNull(r.retired_at_unix_ms),
  keepUntilUnixMs: nOrNull(r.keep_until_unix_ms),
  bytes: n(r.bytes),
  chunkCount: n(r.chunk_count),
});

const SNAP_COLUMNS = "id, series_id, kind, created_at_unix_ms, verified_at_unix_ms, retired_at_unix_ms, keep_until_unix_ms, bytes, chunk_count";

export async function listSnapshots(db: SqlExecutor, accountId: string): Promise<SnapshotRow[]> {
  const rows = await db.execute(`SELECT ${SNAP_COLUMNS} FROM backup_snapshot WHERE account_id = ? ORDER BY created_at_unix_ms DESC`, [accountId]);
  return rows.map(snap);
}

export async function findSnapshot(db: SqlExecutor, accountId: string, snapshotId: string): Promise<SnapshotRow | null> {
  const rows = await db.execute(`SELECT ${SNAP_COLUMNS} FROM backup_snapshot WHERE account_id = ? AND id = ?`, [accountId, snapshotId]);
  return rows.length ? snap(rows[0]) : null;
}

/** Every chunk id any snapshot of the account references (retired and unverified ones too: they are
 * still stored). One string per snapshot, so this is a few hundred kilobytes at most. */
export async function referencedChunkIds(db: SqlExecutor, accountId: string): Promise<Set<string>> {
  const rows = await db.execute("SELECT chunk_ids FROM backup_snapshot WHERE account_id = ?", [accountId]);
  const out = new Set<string>();
  for (const r of rows) for (const id of unpackIds(String(r.chunk_ids ?? ""))) out.add(id);
  return out;
}

/** What counts against the cap: the listing's bytes minus objects only retired snapshots hold (their
 * manifests, and chunks no live snapshot references). A reset changes the group key, so none of those are
 * shared with the new library; they are kept 30 days and purged as before, but must not block the first
 * backup of the new library. Chunks no snapshot references (a session in flight) still count. */
export async function liveBytes(db: SqlExecutor, accountId: string, objects: BackupObject[]): Promise<number> {
  const rows = await db.execute("SELECT id, retired_at_unix_ms AS retired, chunk_ids FROM backup_snapshot WHERE account_id = ?", [accountId]);
  const retiredManifests = new Set<string>();
  const liveRefs = new Set<string>();
  const retiredRefs = new Set<string>();
  for (const r of rows) {
    const isRetired = r.retired != null;
    if (isRetired) retiredManifests.add(r.id as string);
    for (const id of unpackIds(String(r.chunk_ids ?? ""))) (isRetired ? retiredRefs : liveRefs).add(id);
  }
  const prefix = accountPrefix(accountId);
  let total = 0;
  for (const o of objects) {
    const parsed = parseKey(prefix, o.key);
    if (parsed && (parsed.kind === "manifest" ? retiredManifests.has(parsed.id) : retiredRefs.has(parsed.id) && !liveRefs.has(parsed.id))) continue;
    total += o.size;
  }
  return total;
}

/** Bytes the account's retired snapshots hold (their own sizes; for display only). */
export async function retiredBytes(db: SqlExecutor, accountId: string): Promise<number> {
  return n((await db.execute("SELECT COALESCE(SUM(bytes), 0) AS b FROM backup_snapshot WHERE account_id = ? AND retired_at_unix_ms IS NOT NULL", [accountId]))[0]?.b);
}

/** The series for this computer, creating it when new. Only series of computers that are still approved
 * count toward the limit: a computer that was revoked (a recovery enrol, a reinstall, a swap) must not
 * lock its replacement out for 60 days. Its series and snapshots stay, so a recovered user can still
 * restore from the old computer's backups. A fourth LIVE series is refused unless one has been idle for
 * 60 days, which is retired (its snapshots go; its chunks are collected by GC). The series of revoked
 * computers are bounded at twice the limit, the oldest going first. Returns false when full. */
export async function ensureSeries(db: SqlExecutor, accountId: string, seriesId: string, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<boolean> {
  const rows = await db.execute(
    "SELECT s.id AS id, s.last_upload_at_unix_ms AS last, EXISTS (SELECT 1 FROM device d WHERE d.id = s.id AND d.account_id = s.account_id AND d.status = 'approved') AS live FROM backup_series s WHERE s.account_id = ? ORDER BY s.last_upload_at_unix_ms ASC",
    [accountId],
  );
  if (rows.some((r) => r.id === seriesId)) return true;
  const drop = async (id: unknown): Promise<void> => {
    await db.execute("DELETE FROM backup_snapshot WHERE account_id = ? AND series_id = ?", [accountId, id]);
    await db.execute("DELETE FROM backup_series WHERE account_id = ? AND id = ?", [accountId, id]);
    await db.execute("UPDATE backup_account SET last_gc_at_unix_ms = 0 WHERE account_id = ?", [accountId]);
  };
  const live = rows.filter((r) => n(r.live) === 1);
  const gone = rows.filter((r) => n(r.live) !== 1);
  if (live.length >= limits.maxSeries) {
    if (n(live[0].last) > now - limits.seriesIdleMs) return false;
    await drop(live[0].id);
  }
  // Leave room for this one: the retired computers' series are bounded, the oldest freed first.
  for (let i = 0; gone.length - i >= limits.maxSeries * 2 - 1 && i < gone.length; i++) await drop(gone[i].id);
  await db.execute("INSERT OR IGNORE INTO backup_series (id, account_id, created_at_unix_ms, last_upload_at_unix_ms) VALUES (?, ?, ?, ?)", [seriesId, accountId, now, now]);
  return true;
}

export async function seriesCount(db: SqlExecutor, accountId: string): Promise<number> {
  return n((await db.execute("SELECT COUNT(*) AS c FROM backup_series WHERE account_id = ?", [accountId]))[0]?.c);
}

/** True when this series has a verified daily snapshot newer than `since`. */
export async function recentVerified(db: SqlExecutor, accountId: string, seriesId: string, since: number): Promise<number | null> {
  const rows = await db.execute(
    "SELECT MAX(verified_at_unix_ms) AS at FROM backup_snapshot WHERE account_id = ? AND series_id = ? AND kind = 'daily' AND retired_at_unix_ms IS NULL AND verified_at_unix_ms > ?",
    [accountId, seriesId, since],
  );
  return nOrNull(rows[0]?.at);
}

export async function insertSnapshot(
  db: SqlExecutor,
  s: { id: string; accountId: string; seriesId: string; kind: "daily" | "before_restore"; createdAt: number; keepUntil: number | null; bytes: number; chunkIds: string[] },
): Promise<boolean> {
  const rows = await db.execute(
    "INSERT INTO backup_snapshot (id, account_id, series_id, kind, created_at_unix_ms, keep_until_unix_ms, bytes, chunk_count, chunk_ids) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO NOTHING RETURNING id",
    [s.id, s.accountId, s.seriesId, s.kind, s.createdAt, s.keepUntil, s.bytes, s.chunkIds.length, packIds(s.chunkIds)],
  );
  return rows.length === 1;
}

export async function markVerified(db: SqlExecutor, accountId: string, snapshotId: string, now: number): Promise<SnapshotRow | null> {
  await db.execute("UPDATE backup_snapshot SET verified_at_unix_ms = COALESCE(verified_at_unix_ms, ?) WHERE account_id = ? AND id = ? AND retired_at_unix_ms IS NULL", [now, accountId, snapshotId]);
  const row = await findSnapshot(db, accountId, snapshotId);
  if (!row || row.retiredAtUnixMs != null || row.verifiedAtUnixMs == null) return null;
  await db.execute("UPDATE backup_series SET last_upload_at_unix_ms = MAX(last_upload_at_unix_ms, ?) WHERE id = ? AND account_id = ?", [now, row.seriesId, accountId]);
  if (row.kind === "daily") {
    await db.execute("UPDATE backup_account SET last_backup_at_unix_ms = MAX(COALESCE(last_backup_at_unix_ms, 0), ?) WHERE account_id = ?", [row.verifiedAtUnixMs, accountId]);
  }
  return row;
}

// ---------------------------------------------------------------------------------------------
// Account delete and reset

/** Deleting an account queues a purge of its whole prefix, run by the cron over as many runs as it takes.
 * Called by `deleteAccount` before the registry rows go. Only accounts that ever used backups queue one.
 * It sweeps twice, a session lifetime apart, so an upload session that was open at deletion cannot leave
 * objects behind. */
export async function queueAccountPurge(db: SqlExecutor, accountId: string, now: number): Promise<void> {
  await tolerateMissingBackupTables("queueAccountPurge", async () => {
  await db.execute(
    "INSERT INTO backup_purge (account_id, kind, due_at_unix_ms, sweeps_left, created_at_unix_ms) SELECT ?, 'account', ?, 2, ? WHERE EXISTS (SELECT 1 FROM backup_account WHERE account_id = ?) AND NOT EXISTS (SELECT 1 FROM backup_purge WHERE account_id = ? AND kind = 'account')",
    [accountId, now, now, accountId, accountId],
  );
  });
}

/** A reset gives the account a new group key, so every existing snapshot (sealed under the old one) is
 * retired: hidden from restore, kept 30 days, then purged (the same rule as a retired database). The
 * locked recovery blob wrapped the OLD group key, so it is cleared too: a stale recovery key must never
 * be able to enrol over the new library. Idempotent: a retried reset runs it again. */
export async function retireAccountBackups(db: SqlExecutor, accountId: string, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<void> {
  await tolerateMissingBackupTables("retireAccountBackups", () => retireAccountBackupsNow(db, accountId, now, limits));
}

async function retireAccountBackupsNow(db: SqlExecutor, accountId: string, now: number, limits: BackupLimits): Promise<void> {
  await db.execute("UPDATE backup_snapshot SET retired_at_unix_ms = ? WHERE account_id = ? AND retired_at_unix_ms IS NULL", [now, accountId]);
  // The old locked blob and verifier ride on the purge row, so they live exactly as long as the retired
  // snapshots they open (a found old recovery key can still unlock them for 30 days) and die with the row.
  // Keyed on the snapshots themselves, not on this call's clock: a retry after a failure part-way (the UPDATE
  // above done, this INSERT not) finds retired snapshots with no purge covering them and queues it. The due
  // date is the newest retirement plus the keep period, so a retry never shortens or loses the 30 days.
  await db.execute(
    "INSERT INTO backup_purge (account_id, kind, due_at_unix_ms, sweeps_left, created_at_unix_ms, old_recovery_blob, old_verifier_public_key, old_recovery_version) SELECT ?, 'retired', m.mx + ?, 1, ?, b.recovery_blob, b.verifier_public_key, b.recovery_version FROM (SELECT MAX(retired_at_unix_ms) AS mx FROM backup_snapshot WHERE account_id = ? AND retired_at_unix_ms IS NOT NULL) m LEFT JOIN backup_account b ON b.account_id = ? WHERE m.mx IS NOT NULL AND NOT EXISTS (SELECT 1 FROM backup_purge WHERE account_id = ? AND kind = 'retired' AND due_at_unix_ms >= m.mx + ?)",
    [accountId, limits.retiredKeepMs, now, accountId, accountId, accountId, limits.retiredKeepMs],
  );
  await db.execute("DELETE FROM backup_series WHERE account_id = ?", [accountId]);
  await db.execute(
    "UPDATE backup_account SET recovery_blob = NULL, verifier_public_key = NULL, recovery_version = NULL, recovery_updated_at_unix_ms = NULL, recovery_set_by_device = NULL, recovery_fail_count = 0, last_backup_at_unix_ms = NULL, bytes_stored = 0, bytes_pending = 0, upload_session_id = NULL, upload_device_id = NULL, upload_session_expires_unix_ms = NULL WHERE account_id = ?",
    [accountId],
  );
  await db.execute("DELETE FROM backup_challenge WHERE account_id = ?", [accountId]);
}

// ---------------------------------------------------------------------------------------------
// Recovery proof (spec sections 8.2 and 9.2; the format is fixed in section 19)

/** The exact bytes the recovery key's Ed25519 signing key signs: a domain line, the account id, the
 * server's nonce and the NEW device's public key, so a captured proof cannot enrol another key. */
export const recoveryMessage = (accountId: string, nonce: string, devicePublicKey: string) => `whimbrel recovery v1\n${accountId}\n${nonce}\n${devicePublicKey}`;

/** What the CURRENT recovery key signs to authorise replacing the recovery key: bound to the account, the
 * nonce, the device asking and the new verifier public key. A different domain line from enrolment, so a
 * proof for one can never serve the other. */
export const recoveryReplaceMessage = (accountId: string, nonce: string, devicePublicKey: string, newVerifierB64: string) =>
  `whimbrel recovery replace v1\n${accountId}\n${nonce}\n${devicePublicKey}\n${newVerifierB64}`;

export async function verifyRecoveryProof(verifierPublicKeyB64: string, message: string, signatureB64: string): Promise<boolean> {
  const pub = fromB64(verifierPublicKeyB64);
  const sig = fromB64(signatureB64);
  if (!pub || pub.length !== 32 || !sig || sig.length !== 64) return false;
  try {
    const key = await crypto.subtle.importKey("raw", pub, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, key, sig, new TextEncoder().encode(message));
  } catch {
    return false;
  }
}

/** A fresh one-shot challenge, stored hashed. */
export async function issueChallenge(db: SqlExecutor, accountId: string, devicePublicKey: string, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<{ nonce: string; expiresAtUnixMs: number }> {
  const nonce = [...crypto.getRandomValues(new Uint8Array(24))].map((b) => b.toString(16).padStart(2, "0")).join("");
  const expiresAtUnixMs = now + limits.challengeTtlMs;
  await db.execute("INSERT INTO backup_challenge (nonce_hash, account_id, device_public_key, expires_at_unix_ms) VALUES (?, ?, ?, ?)", [await sha256Hex(nonce), accountId, devicePublicKey, expiresAtUnixMs]);
  return { nonce, expiresAtUnixMs };
}

/** Consumes a challenge in ONE statement, so two requests can never both get it. */
export async function consumeChallenge(db: SqlExecutor, nonce: string, now: number): Promise<{ accountId: string; devicePublicKey: string } | null> {
  if (typeof nonce !== "string" || !/^[0-9a-f]{48}$/.test(nonce)) return null;
  const rows = await db.execute("DELETE FROM backup_challenge WHERE nonce_hash = ? AND expires_at_unix_ms > ? RETURNING account_id, device_public_key", [await sha256Hex(nonce), now]);
  return rows.length ? { accountId: rows[0].account_id as string, devicePublicKey: rows[0].device_public_key as string } : null;
}

/** Whether recovery attempts are paused for this account (too many wrong proofs in the window). */
export async function recoveryLockedOut(db: SqlExecutor, accountId: string, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<boolean> {
  const rows = await db.execute("SELECT recovery_fail_count AS c, recovery_fail_window_unix_ms AS w FROM backup_account WHERE account_id = ?", [accountId]);
  if (!rows.length) return false;
  return n(rows[0].c) >= limits.recoveryFailLimit && n(rows[0].w) > now - limits.recoveryFailWindowMs;
}

/** Counts one wrong proof, in one statement; a window that has passed starts again at one. */
export async function recordRecoveryFailure(db: SqlExecutor, accountId: string, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<void> {
  await db.execute(
    "UPDATE backup_account SET recovery_fail_count = CASE WHEN recovery_fail_window_unix_ms > ? THEN recovery_fail_count + 1 ELSE 1 END, recovery_fail_window_unix_ms = CASE WHEN recovery_fail_window_unix_ms > ? THEN recovery_fail_window_unix_ms ELSE ? END WHERE account_id = ?",
    [now - limits.recoveryFailWindowMs, now - limits.recoveryFailWindowMs, now, accountId],
  );
}

export async function clearRecoveryFailures(db: SqlExecutor, accountId: string): Promise<void> {
  await db.execute("UPDATE backup_account SET recovery_fail_count = 0, recovery_fail_window_unix_ms = 0 WHERE account_id = ?", [accountId]);
}

// ---------------------------------------------------------------------------------------------
// The daily cron step

export interface BackupCronResult {
  purged: number;
  lapsed: number;
  gcAccounts: number;
  gcDeleted: number;
  warned: number;
}

const longDate = (ms: number) => new Date(ms).toLocaleDateString("en-US", { month: "long", day: "numeric", year: "numeric", timeZone: "UTC" });

/** One step failing is logged and never stops the others. */
async function step<T>(label: string, fallback: T, f: () => Promise<T>): Promise<T> {
  try {
    return await f();
  } catch (err) {
    console.error(`backup cron: ${label} failed`, err);
    return fallback;
  }
}

/** The 09:00 cron: purge queue, lapse deletion, garbage collection with retention, warnings. Without an
 * R2 binding only the registry-only steps run. Every step is bounded, so a run never outgrows its budget
 * and the next run picks up where the last stopped. */
export async function runBackupCron(db: SqlExecutor, env: { BACKUPS?: R2Bucket; RESEND_API_KEY?: string; OPEN_SIGN_IN?: string; UNLIMITED_EMAILS?: string }, now: number, fetcher: typeof fetch, limits: BackupLimits = BACKUP_LIMITS): Promise<BackupCronResult> {
  const bucket = env.BACKUPS as unknown as BackupBucket | undefined;
  const purged = bucket ? await step("purge", 0, () => runPurges(db, bucket, now, limits)) : 0;
  // Only the hosted relay sells backups with a plan: a self-hosted account has no plan to lapse.
  // Who is on the list is recorded first; if that fails, nothing is deleted this run.
  const recorded = isOpenSignIn(env) && (await step("listed", false, async () => {
    await recordListed(db, env.UNLIMITED_EMAILS, now);
    return true;
  }));
  const lapsed = recorded ? await step("lapse", 0, () => runLapseDeletion(db, now, limits, env.UNLIMITED_EMAILS)) : 0;
  const gc = bucket ? await step("gc", { accounts: 0, deleted: 0 }, () => runGc(db, bucket, now, limits)) : { accounts: 0, deleted: 0 };
  const warned = env.RESEND_API_KEY ? await step("warnings", 0, () => runWarnings(db, env.RESEND_API_KEY!, now, fetcher, limits, env.UNLIMITED_EMAILS)) : 0;
  await step("challenges", 0, async () => {
    await db.execute("DELETE FROM backup_challenge WHERE expires_at_unix_ms <= ?", [now]);
    return 0;
  });
  return { purged, lapsed, gcAccounts: gc.accounts, gcDeleted: gc.deleted, warned };
}

/** Works the purge queue. An `account` purge deletes up to 1,000 keys per call under the account prefix
 * and finishes when the prefix is empty; it spends at most `purgeBatchesPerRun` calls a run in total, so a
 * large account takes several runs. A `retired` purge deletes the snapshots a reset retired. */
export async function runPurges(db: SqlExecutor, bucket: BackupBucket, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<number> {
  const due = await db.execute("SELECT id, account_id, kind, due_at_unix_ms, sweeps_left FROM backup_purge WHERE due_at_unix_ms <= ? ORDER BY due_at_unix_ms ASC LIMIT ?", [now, limits.purgeRowsPerRun]);
  let budget = limits.purgeBatchesPerRun;
  let finished = 0;
  for (const row of due) {
    const accountId = row.account_id as string;
    try {
      if (row.kind === "retired") {
        const cutoff = n(row.due_at_unix_ms) - limits.retiredKeepMs;
        const gone = await db.execute("DELETE FROM backup_snapshot WHERE account_id = ? AND retired_at_unix_ms IS NOT NULL AND retired_at_unix_ms <= ? RETURNING id", [accountId, cutoff]);
        if (gone.length) await bucket.delete(gone.map((g) => manifestKey(accountId, g.id as string)));
        // The chunks are now unreferenced and old: the next GC pass collects them.
        await db.execute("UPDATE backup_account SET last_gc_at_unix_ms = 0 WHERE account_id = ?", [accountId]);
        await db.execute("DELETE FROM backup_purge WHERE id = ?", [row.id]);
        finished++;
        continue;
      }
      const prefix = accountPrefix(accountId);
      let empty = false;
      while (budget > 0) {
        budget--;
        const page = await bucket.list({ prefix, limit: 1000 });
        if (page.objects.length === 0) {
          empty = true;
          break;
        }
        await bucket.delete(page.objects.map((o) => o.key));
        // Whether anything is left is answered by the next listing (a fresh one, since the keys are gone).
      }
      if (!empty) continue; // out of budget: the same row is due again next run
      if (n(row.sweeps_left) <= 1) {
        await db.execute("DELETE FROM backup_purge WHERE id = ?", [row.id]);
        finished++;
      } else {
        await db.execute("UPDATE backup_purge SET sweeps_left = sweeps_left - 1, due_at_unix_ms = ? WHERE id = ?", [now + limits.sweepGapMs, row.id]);
      }
    } catch (err) {
      console.error("backup cron: purge failed", row.id, err);
    }
  }
  return finished;
}

/** Whether nothing of this account's backups is hosted any more (what `runLapseDeletion` leaves behind). */
export async function backupsRemoved(db: SqlExecutor, accountId: string): Promise<boolean> {
  const rows = await db.execute(
    "SELECT 1 AS ok FROM backup_snapshot WHERE account_id = ? UNION ALL SELECT 1 FROM backup_series WHERE account_id = ? LIMIT 1",
    [accountId, accountId],
  );
  return rows.length === 0;
}

/** Plans that ended more than 30 days ago lose their hosted snapshots. The recovery blob stays (Free gets
 * one). Chunks go with the next GC pass, since nothing references them any more. Accounts in
 * UNLIMITED_EMAILS have full access, so theirs are never deleted. */
export async function runLapseDeletion(db: SqlExecutor, now: number, limits: BackupLimits = BACKUP_LIMITS, unlimitedCsv?: string): Promise<number> {
  const unlimited = unlimitedParam(unlimitedCsv);
  const rows = await db.execute(
    "SELECT ba.account_id AS id, a.email AS email FROM backup_account ba JOIN account a ON a.id = ba.account_id LEFT JOIN backup_listed l ON l.account_id = a.id WHERE (EXISTS (SELECT 1 FROM backup_snapshot s WHERE s.account_id = ba.account_id) OR EXISTS (SELECT 1 FROM backup_series r WHERE r.account_id = ba.account_id)) AND NOT (a.plan = 'cloud' AND a.plan_until_unix_ms > ?) AND a.plan_until_unix_ms IS NOT NULL AND " + LAPSED_AT + " + ? <= ? AND " + NOT_MARKED_LISTED + " AND " + NOT_UNLIMITED + " LIMIT ?",
    [now, limits.lapseGraceMs, now, unlimited, limits.lapseAccountsPerRun],
  );
  // The list above goes stale while the loop runs, so each account is checked again in the same transaction as its
  // deletes: a renewal that lands in between keeps everything.
  const stillLapsed = "account_id = ? AND EXISTS (SELECT 1 FROM account a LEFT JOIN backup_listed l ON l.account_id = a.id WHERE a.id = ? AND NOT (a.plan = 'cloud' AND a.plan_until_unix_ms > ?) AND a.plan_until_unix_ms IS NOT NULL AND " + LAPSED_AT + " + ? <= ? AND " + NOT_MARKED_LISTED + " AND " + NOT_UNLIMITED + ")";
  let deleted = 0;
  for (const r of rows) {
    // SQLite's LOWER and TRIM do less than the code's matching (only A to Z, only spaces), so the list is
    // checked here too: nothing of a listed account is ever deleted.
    if (isUnlimited(r.email as string, unlimitedCsv)) continue;
    const params = [r.id, r.id, now, limits.lapseGraceMs, now, unlimited];
    const [, , updated] = await db.batch([
      { sql: `DELETE FROM backup_snapshot WHERE ${stillLapsed}`, params },
      { sql: `DELETE FROM backup_series WHERE ${stillLapsed}`, params },
      { sql: `UPDATE backup_account SET last_gc_at_unix_ms = 0, last_backup_at_unix_ms = NULL WHERE ${stillLapsed} RETURNING account_id`, params },
    ]);
    deleted += updated.length;
  }
  return deleted;
}

/** Retention and garbage collection for the accounts longest without a pass, a bounded number a run. */
export async function runGc(db: SqlExecutor, bucket: BackupBucket, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<{ accounts: number; deleted: number }> {
  const due = await db.execute(
    "SELECT account_id FROM backup_account WHERE last_gc_at_unix_ms <= ? AND (bytes_stored > 0 OR EXISTS (SELECT 1 FROM backup_series r WHERE r.account_id = backup_account.account_id) OR EXISTS (SELECT 1 FROM backup_snapshot s WHERE s.account_id = backup_account.account_id)) ORDER BY last_gc_at_unix_ms ASC LIMIT ?",
    [now - 20 * HOUR, limits.gcAccountsPerRun],
  );
  let deleted = 0;
  let accounts = 0;
  for (const r of due) {
    try {
      deleted += await gcAccount(db, bucket, r.account_id as string, now, limits);
      accounts++;
    } catch (err) {
      console.error("backup cron: gc failed", r.account_id, err);
    }
  }
  return { accounts, deleted };
}

/** One account: drop the snapshots retention no longer keeps, then delete every object nothing references
 * that is older than 48 hours. The referenced set is read again right before the delete, so a snapshot
 * committed while the listing ran keeps its chunks. */
export async function gcAccount(db: SqlExecutor, bucket: BackupBucket, accountId: string, now: number, limits: BackupLimits = BACKUP_LIMITS): Promise<number> {
  // GC holds the account's one upload slot (under a "gc:" session id no token can carry) for the whole pass.
  // A live upload session means the account is skipped until the next run. While GC holds the slot no
  // session can begin (409 upload_in_progress) and none holds it, so no commit can land: the references
  // read below are final, and nothing GC lists can become referenced before it deletes. If GC dies, the
  // claim expires on its own after the TTL.
  const gcSession = `gc:${crypto.randomUUID()}`;
  // The claim is short (`gcClaimMs`) and pushed out as the pass proceeds, so a crashed pass frees the slot in
  // minutes, not the 6 hour session TTL. The slot is only ever released or taken over once expired.
  const started = Date.now();
  if ((await claimUploadSlot(db, accountId, "gc", gcSession, now + limits.gcClaimMs, now)) === null) return 0;
  const extend = (): Promise<unknown> =>
    db.execute("UPDATE backup_account SET upload_session_expires_unix_ms = ? WHERE account_id = ? AND upload_session_id = ?", [now + (Date.now() - started) + limits.gcClaimMs, accountId, gcSession]);
  try {
    return await gcAccountHeld(db, bucket, accountId, now, limits, extend);
  } finally {
    await releaseUploadSlot(db, accountId, gcSession).catch((err) => console.error("backup gc: slot release failed", accountId, err));
  }
}

async function gcAccountHeld(db: SqlExecutor, bucket: BackupBucket, accountId: string, now: number, limits: BackupLimits, extend: () => Promise<unknown>): Promise<number> {
  const prefix = accountPrefix(accountId);
  const all = await listSnapshots(db, accountId);
  const dropped = new Set<string>();
  const live = all.filter((s) => s.retiredAtUnixMs == null);
  // Never-verified snapshots are abandoned after the 48 hour margin.
  for (const s of live) if (s.verifiedAtUnixMs == null && s.createdAtUnixMs < now - limits.gcMinAgeMs) dropped.add(s.id);
  // A before-restore snapshot lives on its own 30 day rule.
  for (const s of live) if (s.kind === "before_restore" && s.verifiedAtUnixMs != null && s.keepUntilUnixMs != null && s.keepUntilUnixMs <= now) dropped.add(s.id);
  const bySeries = new Map<string, SnapRef[]>();
  for (const s of live) {
    if (s.kind !== "daily" || s.verifiedAtUnixMs == null) continue;
    bySeries.set(s.seriesId, [...(bySeries.get(s.seriesId) ?? []), { id: s.id, createdAtUnixMs: s.createdAtUnixMs }]);
  }
  for (const snaps of bySeries.values()) {
    const keep = selectKeep(snaps);
    for (const s of snaps) if (!keep.has(s.id)) dropped.add(s.id);
  }
  for (const id of dropped) await db.execute("DELETE FROM backup_snapshot WHERE account_id = ? AND id = ?", [accountId, id]);

  await extend();
  const listing = await listAll(bucket, prefix, limits.gcListPages);
  await extend();
  const rows = new Set((await listSnapshots(db, accountId)).map((s) => s.id));
  const referenced = await referencedChunkIds(db, accountId);
  const cutoff = now - limits.gcMinAgeMs;
  const victims: BackupObject[] = [];
  for (const o of listing.objects) {
    const parsed = parseKey(prefix, o.key);
    if (!parsed) continue; // never touch a key this module did not write
    const old = o.uploaded.getTime() < cutoff;
    if (parsed.kind === "chunk" ? !referenced.has(parsed.id) && old : !rows.has(parsed.id) && (old || dropped.has(parsed.id))) victims.push(o);
  }
  // Re-read the references right before deleting: a commit may have landed since the first read.
  const again = victims.length ? await referencedChunkIds(db, accountId) : referenced;
  const doomed = victims.filter((o) => {
    const parsed = parseKey(prefix, o.key)!;
    return parsed.kind === "manifest" || !again.has(parsed.id);
  });
  let deleted = 0;
  let deletedBytes = 0;
  for (let i = 0, calls = 0; i < doomed.length && calls < limits.gcDeleteCallsPerAccount; i += 1000, calls++) {
    const batch = doomed.slice(i, i + 1000);
    await extend();
    await bucket.delete(batch.map((o) => o.key));
    deleted += batch.length;
    deletedBytes += batch.reduce((sum, o) => sum + o.size, 0);
  }
  if (listing.complete) {
    const total = (await liveBytes(db, accountId, listing.objects)) - deletedBytes;
    await db.execute("UPDATE backup_account SET bytes_stored = ?, last_gc_at_unix_ms = ? WHERE account_id = ?", [Math.max(0, total), now, accountId]);
  } else {
    await db.execute("UPDATE backup_account SET last_gc_at_unix_ms = ? WHERE account_id = ?", [now, accountId]);
  }
  return deleted;
}

/** "Remove from backups too": every live snapshot of the account and the objects only they hold, at once
 * (no 48 hour margin). It takes the account's one upload slot under a `gc:rm:` id, so a running upload (or
 * GC) makes it return null and no session can begin or commit meanwhile. Retired snapshots (a reset's old
 * backups) are left to their own 30 day rule. Bounded like GC: `done` is false when more is left and the
 * caller asks again. */
export async function removeAllBackups(
  db: SqlExecutor,
  bucket: BackupBucket,
  accountId: string,
  now: number,
  limits: BackupLimits = BACKUP_LIMITS,
): Promise<{ removedSnapshots: number; removedObjects: number; done: boolean } | null> {
  const session = `gc:rm:${crypto.randomUUID()}`;
  const started = Date.now();
  if ((await claimUploadSlot(db, accountId, "rm", session, now + limits.gcClaimMs, now)) === null) return null;
  const extend = (): Promise<unknown> =>
    db.execute("UPDATE backup_account SET upload_session_expires_unix_ms = ? WHERE account_id = ? AND upload_session_id = ?", [now + (Date.now() - started) + limits.gcClaimMs, accountId, session]);
  try {
    const live = (await listSnapshots(db, accountId)).filter((s) => s.retiredAtUnixMs == null);
    for (const s of live) await db.execute("DELETE FROM backup_snapshot WHERE account_id = ? AND id = ? AND retired_at_unix_ms IS NULL", [accountId, s.id]);
    // With no live snapshot there is no last backup, even if a delete below fails and the pass is retried.
    await db.execute("UPDATE backup_account SET last_backup_at_unix_ms = NULL WHERE account_id = ?", [accountId]);
    await extend();
    const prefix = accountPrefix(accountId);
    const listing = await listAll(bucket, prefix, limits.gcListPages);
    await extend();
    const rows = new Set((await listSnapshots(db, accountId)).map((r) => r.id));
    const referenced = await referencedChunkIds(db, accountId); // only retired snapshots remain
    const victims = listing.objects.filter((o) => {
      const parsed = parseKey(prefix, o.key);
      if (!parsed) return false; // never touch a key this module did not write
      return parsed.kind === "chunk" ? !referenced.has(parsed.id) : !rows.has(parsed.id);
    });
    let removedObjects = 0;
    let removedBytes = 0;
    for (let i = 0, calls = 0; i < victims.length && calls < limits.gcDeleteCallsPerAccount; i += 1000, calls++) {
      const batch = victims.slice(i, i + 1000);
      await extend();
      await bucket.delete(batch.map((o) => o.key));
      removedObjects += batch.length;
      removedBytes += batch.reduce((sum, o) => sum + o.size, 0);
    }
    const done = listing.complete && removedObjects >= victims.length;
    if (listing.complete) {
      const total = (await liveBytes(db, accountId, listing.objects)) - removedBytes;
      await db.execute("UPDATE backup_account SET bytes_stored = ?, last_gc_at_unix_ms = ? WHERE account_id = ?", [Math.max(0, total), now, accountId]);
    }
    return { removedSnapshots: live.length, removedObjects, done };
  } finally {
    await releaseUploadSlot(db, accountId, session).catch((err) => console.error("backup remove: slot release failed", accountId, err));
  }
}

/** The computers with a live verified backup, newest first, for the phone's "Backed up by ...". The series
 * id is the computer's device id. Exactly the snapshots that move `last_backup_at` count (`markVerified`:
 * kind `daily`, which includes "Back up now"; a before-restore snapshot moves neither), so the time and the
 * name always agree. A series with nothing live to name (after a removal or a reset) is left out. */
export async function seriesDevices(db: SqlExecutor, accountId: string): Promise<{ device_id: string; last_backup_at: number | null }[]> {
  const rows = await db.execute(
    "SELECT s.id AS id, (SELECT MAX(b.verified_at_unix_ms) FROM backup_snapshot b WHERE b.account_id = s.account_id AND b.series_id = s.id AND b.kind = 'daily' AND b.retired_at_unix_ms IS NULL AND b.verified_at_unix_ms IS NOT NULL) AS at FROM backup_series s WHERE s.account_id = ? AND at IS NOT NULL ORDER BY at DESC, s.id ASC",
    [accountId],
  );
  return rows.map((r) => ({ device_id: r.id as string, last_backup_at: nOrNull(r.at) }));
}

/** The warning emails, one per lapse or gap: a stamp is "already sent" when it is newer than the thing
 * it warns about (the last verified backup, or the plan end). Without RESEND_API_KEY nothing is sent and
 * nothing is stamped. The log carries ids only. Accounts in UNLIMITED_EMAILS get the week and month
 * mails whatever their end date, and never a plan-ended one. */
export async function runWarnings(db: SqlExecutor, apiKey: string, now: number, fetcher: typeof fetch, limits: BackupLimits = BACKUP_LIMITS, unlimitedCsv?: string): Promise<number> {
  const unlimited = unlimitedParam(unlimitedCsv);
  const rows = await db.execute(
    "SELECT ba.account_id AS id, a.email AS email, a.plan_until_unix_ms AS until, " + LAPSED_AT + " AS lapsed_at, ba.last_backup_at_unix_ms AS last_backup, ba.stale7_notified_at_unix_ms AS s7, ba.stale30_notified_at_unix_ms AS s30, ba.lapse_notified_at_unix_ms AS lapse, ba.lapse_final_notified_at_unix_ms AS final FROM backup_account ba JOIN account a ON a.id = ba.account_id LEFT JOIN backup_listed l ON l.account_id = a.id WHERE a.deleting_since_unix_ms IS NULL AND EXISTS (SELECT 1 FROM backup_snapshot s WHERE s.account_id = ba.account_id AND s.retired_at_unix_ms IS NULL AND s.verified_at_unix_ms IS NOT NULL) AND (((a.plan_until_unix_ms > ? OR NOT " + NOT_UNLIMITED + ") AND ba.last_backup_at_unix_ms IS NOT NULL AND ((ba.last_backup_at_unix_ms <= ? AND ba.last_backup_at_unix_ms > ? AND COALESCE(ba.stale7_notified_at_unix_ms, 0) <= ba.last_backup_at_unix_ms) OR (ba.last_backup_at_unix_ms <= ? AND COALESCE(ba.stale30_notified_at_unix_ms, 0) <= ba.last_backup_at_unix_ms))) OR (" + NOT_UNLIMITED + " AND " + NOT_MARKED_LISTED + " AND NOT (a.plan_until_unix_ms > ?) AND a.plan_until_unix_ms IS NOT NULL AND " + LAPSED_AT + " + ? > ? AND (COALESCE(ba.lapse_notified_at_unix_ms, -1) < " + LAPSED_AT + " OR (" + LAPSED_AT + " + ? - ? <= ? AND COALESCE(ba.lapse_final_notified_at_unix_ms, -1) < " + LAPSED_AT + ")))) ORDER BY ba.account_id LIMIT ?",
    [now, unlimited, now - 7 * DAY, now - 30 * DAY, now - 30 * DAY, unlimited, now, limits.lapseGraceMs, now, limits.lapseGraceMs, 7 * DAY, now, limits.warnAccountsPerRun],
  );
  let sent = 0;
  for (const r of rows) {
    const id = r.id as string;
    const email = r.email as string;
    const until = nOrNull(r.until);
    const send = async (subject: string, text: string, stamp: string): Promise<void> => {
      const ok = await sendEmail(apiKey, { from: EMAIL_FROM, to: email, replyTo: EMAIL_REPLY_TO, subject, text }, fetcher);
      if (ok) {
        await db.execute(`UPDATE backup_account SET ${stamp} = ? WHERE account_id = ?`, [now, id]);
        sent++;
      } else console.error("backup cron: warning not sent for account", id);
    };
    try {
      const full = isUnlimited(email, unlimitedCsv) || hasPlanTime({ planUntilUnixMs: until }, now);
      if (full) {
        const last = nOrNull(r.last_backup);
        if (last == null) continue;
        if (now - last >= 30 * DAY) {
          // Past 30 days the week mail is covered by the month mail: never send it after (or instead of) it.
          if (!(n(r.s30) > last)) await send("Your Whimbrel backup is a month old", "None of your computers has made a verified Whimbrel backup for 30 days. Open Whimbrel on a computer that is on your account and choose Back up now in Settings.", "stale30_notified_at_unix_ms");
        } else if (now - last >= 7 * DAY && !(n(r.s7) > last)) {
          await send("Your Whimbrel backup is a week old", "None of your computers has made a verified Whimbrel backup for 7 days. Open Whimbrel on a computer that is on your account, and check that it is on power and online.", "stale7_notified_at_unix_ms");
        }
      } else if (until != null && now < n(r.lapsed_at) + limits.lapseGraceMs) {
        const from = n(r.lapsed_at);
        const keptUntil = from + limits.lapseGraceMs;
        // Sent already means stamped at or after the lapse: a removal and its first mail share one run's time.
        const sentSince = (stamp: unknown) => (nOrNull(stamp) ?? -1) >= from;
        if (now >= keptUntil - 7 * DAY && !sentSince(r.final)) {
          await send(`Your Whimbrel backups will be deleted on ${longDate(keptUntil)}`, `Your Whimbrel plan ended, and your hosted backups are kept until ${longDate(keptUntil)}. Restore or download them before then, or start your plan again to keep them.`, "lapse_final_notified_at_unix_ms");
        } else if (!sentSince(r.lapse)) {
          await send("Your Whimbrel backups are kept for 30 days", `Your Whimbrel plan ended. New backups have stopped, and your hosted backups are kept until ${longDate(keptUntil)}. You can restore or download them until then, and starting your plan again resumes them.`, "lapse_notified_at_unix_ms");
        }
      }
    } catch (err) {
      console.error("backup cron: warning failed for account", id, err);
    }
  }
  return sent;
}
