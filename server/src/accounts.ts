import type { PlanState } from "./stripe";
import { revokeRelayLabel, tombstoneAccountLabels } from "./mcpRelay";

export interface SqlRow {
  [column: string]: unknown;
}

export interface SqlStatement {
  sql: string;
  params: unknown[];
}

export interface SqlExecutor {
  execute(sql: string, params: unknown[]): Promise<SqlRow[]>;
  /** Runs every statement in ONE transaction: all apply or none do (any
   * statement's error rolls the whole batch back and rejects). Returns
   * each statement's rows, in order. A statement that matches no rows is
   * not an error, so later statements must guard on earlier ones. */
  batch(stmts: SqlStatement[]): Promise<SqlRow[][]>;
}

/** Not auto-run by this module. Run once against the real Turso
 * control-plane database as a manual setup step (e.g. via `turso db
 * shell`), not on every Worker cold start — repeated DDL execution on
 * every request is unnecessary overhead for a schema that essentially
 * never changes. This schema is for the CONTROL-PLANE database only
 * (account/device registry) — it holds no sync payload data; each
 * account's actual encrypted rows live in that account's own data-plane
 * database, provisioned separately (see `turso.ts`'s
 * `createAccountDatabase`). */
export const SCHEMA_SQL = `
CREATE TABLE IF NOT EXISTS account (
  id TEXT PRIMARY KEY,
  email TEXT NOT NULL,
  google_sub TEXT NOT NULL UNIQUE,
  data_db_name TEXT NOT NULL,
  data_db_url TEXT NOT NULL,
  created_at_unix_ms INTEGER NOT NULL,
  last_seen_unix_ms INTEGER,
  warned_at_unix_ms INTEGER,
  unlimited INTEGER NOT NULL DEFAULT 0,
  reset_notice_pending_unix_ms INTEGER,
  deleting_since_unix_ms INTEGER,
  plan TEXT NOT NULL DEFAULT 'free',
  plan_until_unix_ms INTEGER,
  plan_interval TEXT,
  stripe_customer_id TEXT,
  stripe_subscription_id TEXT,
  plan_renews INTEGER NOT NULL DEFAULT 1,
  ai_credit_micros INTEGER NOT NULL DEFAULT 0,
  ai_open_holds INTEGER NOT NULL DEFAULT 0,
  plan_tier TEXT,
  ai_allowance_micros INTEGER NOT NULL DEFAULT 0,
  ai_allowance_expires_ms INTEGER
);

CREATE TABLE IF NOT EXISTS ai_ledger (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('purchase','usage','refund')),
  micros INTEGER NOT NULL,
  model TEXT,
  input_tokens INTEGER,
  output_tokens INTEGER,
  stripe_ref TEXT UNIQUE,
  created_at_unix_ms INTEGER NOT NULL,
  shortfall_micros INTEGER,
  from_allowance_micros INTEGER
);

CREATE TABLE IF NOT EXISTS ai_hold (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  micros INTEGER NOT NULL,
  created_at_unix_ms INTEGER NOT NULL,
  from_allowance_micros INTEGER NOT NULL DEFAULT 0,
  allowance_expires_ms INTEGER
);
CREATE INDEX IF NOT EXISTS ai_hold_account ON ai_hold(account_id);
CREATE INDEX IF NOT EXISTS ai_ledger_account ON ai_ledger(account_id);

CREATE TABLE IF NOT EXISTS ai_allowance_grant (
  grant_key TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  micros INTEGER NOT NULL,
  period_end_unix_ms INTEGER NOT NULL,
  created_at_unix_ms INTEGER NOT NULL,
  line_start_unix_ms INTEGER,
  line_end_unix_ms INTEGER,
  subscription_id TEXT
);
CREATE INDEX IF NOT EXISTS ai_allowance_grant_account ON ai_allowance_grant(account_id);

CREATE TABLE IF NOT EXISTS server_setting (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS stripe_event (
  id TEXT PRIMARY KEY,
  received_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS device (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES account(id),
  public_key TEXT NOT NULL,
  name TEXT,
  platform TEXT,
  status TEXT NOT NULL,
  enrolled_at_unix_ms INTEGER NOT NULL,
  revoked_at_unix_ms INTEGER,
  last_seen_unix_ms INTEGER,
  replaces_device_id TEXT,
  resetting_since_unix_ms INTEGER,
  runner_token_hash TEXT,
  recovery_enrolled_at_unix_ms INTEGER
);

CREATE UNIQUE INDEX IF NOT EXISTS device_account_public_key_idx ON device(account_id, public_key);

CREATE TABLE IF NOT EXISTS waitlist (
  account_id TEXT NOT NULL,
  wants TEXT NOT NULL,
  platform TEXT,
  created_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS retired_database (
  name TEXT NOT NULL,
  account_id TEXT NOT NULL,
  retired_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS account_creation (
  ip_bucket TEXT NOT NULL,
  created_at_unix_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS account_creation_ip ON account_creation(ip_bucket, created_at_unix_ms);

CREATE TABLE IF NOT EXISTS deleted_device (
  key_hash TEXT PRIMARY KEY,
  deleted_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS start_fresh_claim (
  account_id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  claimed_at_unix_ms INTEGER NOT NULL,
  database_name TEXT,
  done_at_unix_ms INTEGER
);
CREATE TABLE IF NOT EXISTS mcp_relay_label (
  label TEXT PRIMARY KEY,
  account_id TEXT,
  device_id TEXT,
  created_at_unix_ms INTEGER NOT NULL,
  released_at_unix_ms INTEGER,
  gen INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS mcp_relay_label_live ON mcp_relay_label(account_id, device_id) WHERE released_at_unix_ms IS NULL;

CREATE TABLE IF NOT EXISTS backup_account (
  account_id TEXT PRIMARY KEY,
  recovery_blob TEXT,
  verifier_public_key TEXT,
  recovery_version INTEGER,
  recovery_updated_at_unix_ms INTEGER,
  recovery_fail_count INTEGER NOT NULL DEFAULT 0,
  recovery_fail_window_unix_ms INTEGER NOT NULL DEFAULT 0,
  last_backup_at_unix_ms INTEGER,
  bytes_stored INTEGER NOT NULL DEFAULT 0,
  last_gc_at_unix_ms INTEGER NOT NULL DEFAULT 0,
  stale7_notified_at_unix_ms INTEGER,
  stale30_notified_at_unix_ms INTEGER,
  lapse_notified_at_unix_ms INTEGER,
  lapse_final_notified_at_unix_ms INTEGER,
  bytes_pending INTEGER NOT NULL DEFAULT 0,
  upload_session_id TEXT,
  upload_device_id TEXT,
  upload_session_expires_unix_ms INTEGER,
  recovery_set_by_device TEXT
);

CREATE TABLE IF NOT EXISTS backup_listed (
  account_id TEXT PRIMARY KEY,
  removed_at_unix_ms INTEGER
);

CREATE TABLE IF NOT EXISTS backup_series (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  created_at_unix_ms INTEGER NOT NULL,
  last_upload_at_unix_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS backup_series_account ON backup_series(account_id);

CREATE TABLE IF NOT EXISTS backup_snapshot (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  series_id TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'daily',
  created_at_unix_ms INTEGER NOT NULL,
  verified_at_unix_ms INTEGER,
  retired_at_unix_ms INTEGER,
  keep_until_unix_ms INTEGER,
  bytes INTEGER NOT NULL DEFAULT 0,
  chunk_count INTEGER NOT NULL DEFAULT 0,
  chunk_ids TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS backup_snapshot_account ON backup_snapshot(account_id, series_id);

CREATE TABLE IF NOT EXISTS backup_purge (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('account','retired')),
  due_at_unix_ms INTEGER NOT NULL,
  sweeps_left INTEGER NOT NULL DEFAULT 1,
  created_at_unix_ms INTEGER NOT NULL,
  old_recovery_blob TEXT,
  old_verifier_public_key TEXT,
  old_recovery_version INTEGER
);
CREATE INDEX IF NOT EXISTS backup_purge_due ON backup_purge(due_at_unix_ms);

CREATE TABLE IF NOT EXISTS backup_challenge (
  nonce_hash TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  device_public_key TEXT NOT NULL,
  expires_at_unix_ms INTEGER NOT NULL
);
`;

export type PhoneAudience = "ios" | "android";
/** "cloud" is the headless routine runner; it is only ever created by the
 * runner registration route, never from a request body (see platformFor). */
export type DevicePlatform = "mac" | "windows" | "ios" | "android" | "cloud";

/** A phone Google audience always wins; otherwise only "mac" or "windows"
 * from the body is trusted. Old builds that send nothing count as a Mac. */
export function platformFor(bodyPlatform: unknown, phone: PhoneAudience | null): DevicePlatform {
  if (phone) return phone;
  return bodyPlatform === "windows" ? "windows" : "mac";
}

export interface AccountRecord {
  id: string;
  email: string;
  googleSub: string;
  dataDbName: string;
  dataDbUrl: string;
  /** Set while the account is being deleted; every route refuses it then. */
  deletingSinceUnixMs?: number | null;
  plan: "free" | "cloud";
  planUntilUnixMs: number | null;
  planInterval: "month" | "year" | null;
  stripeCustomerId: string | null;
  stripeSubscriptionId: string | null;
  /** False once a Cloud subscription is cancelled: it ends at planUntilUnixMs. */
  planRenews: boolean;
  /** Which paid product; null for free accounts (a lapsed Plus never reports "plus"). */
  planTier: "cloud" | "plus" | null;
  /** Monthly AI allowance left, in micro-dollars; spendable only while aiAllowanceExpiresMs is in the future. */
  aiAllowanceMicros: number;
  aiAllowanceExpiresMs: number | null;
}

/** Thrown when a route touches an account that is claimed for deletion. */
export class AccountDeletingError extends Error {}

export const ACCOUNT_COLUMNS =
  "id, email, google_sub, data_db_name, data_db_url, deleting_since_unix_ms, plan, plan_until_unix_ms, plan_interval, stripe_customer_id, stripe_subscription_id, plan_renews, plan_tier, ai_allowance_micros, ai_allowance_expires_ms";

/** "resetting" is a pending swap device partway through a fresh-start
 * reset: it is treated like "pending" everywhere until the reset finishes. */
export type DeviceStatus = "approved" | "pending" | "resetting" | "revoked";

export interface DeviceRecord {
  id: string;
  accountId: string;
  publicKey: string;
  name: string | null;
  platform: string | null;
  status: DeviceStatus;
  enrolledAtUnixMs: number;
  revokedAtUnixMs: number | null;
  /** When the device last made an authenticated call (null if never/unknown). */
  lastSeenUnixMs?: number | null;
  /** Set on a pending swap: the device this one revokes when approved. */
  replacesDeviceId?: string | null;
}

const DEVICE_COLUMNS =
  "id, account_id, public_key, name, platform, status, enrolled_at_unix_ms, revoked_at_unix_ms, replaces_device_id, last_seen_unix_ms";

/** Returns the account for `googleSub` if it has signed in before, or
 * `null` if it hasn't. Read-only — never creates anything. Callers use
 * this to decide whether a new data-plane database needs provisioning
 * before calling `getOrCreateAccount`. */
export async function findAccountByGoogleSub(db: SqlExecutor, googleSub: string): Promise<AccountRecord | null> {
  const rows = await db.execute(`SELECT ${ACCOUNT_COLUMNS} FROM account WHERE google_sub = ?`, [googleSub]);
  if (rows.length === 0) return null;
  return rowToAccount(rows[0]);
}

/** Returns the existing account if `googleSub` has signed in before
 * (ignoring `dataDbNameForNewAccount`/`dataDbUrlForNewAccount` in that case
 * — the account's original data-plane database is never changed),
 * otherwise creates a new account with those values and returns it. Uses
 * INSERT OR IGNORE plus a re-select rather than a bare INSERT: two
 * concurrent first sign-ins for the same `googleSub` would otherwise race
 * on the UNIQUE constraint — with IGNORE, exactly one insert wins and
 * both callers converge on the same account (including the same
 * `dataDbName`/`dataDbUrl` — the winner's, not necessarily the caller's
 * own candidate). */
export async function getOrCreateAccount(
  db: SqlExecutor,
  email: string,
  googleSub: string,
  nowUnixMs: number,
  dataDbNameForNewAccount: string,
  dataDbUrlForNewAccount: string,
): Promise<AccountRecord> {
  const existing = await findAccountByGoogleSub(db, googleSub);
  if (existing) {
    return existing;
  }
  const id = crypto.randomUUID();
  await db.execute(
    "INSERT OR IGNORE INTO account (id, email, google_sub, data_db_name, data_db_url, created_at_unix_ms) VALUES (?, ?, ?, ?, ?, ?)",
    [id, email, googleSub, dataDbNameForNewAccount, dataDbUrlForNewAccount, nowUnixMs],
  );
  const created = await findAccountByGoogleSub(db, googleSub);
  if (!created) {
    throw new Error("account insert did not materialize");
  }
  return created;
}

export async function findDeviceByPublicKey(
  db: SqlExecutor,
  accountId: string,
  publicKey: string,
): Promise<DeviceRecord | null> {
  const rows = await db.execute(
    `SELECT ${DEVICE_COLUMNS} FROM device WHERE account_id = ? AND public_key = ?`,
    [accountId, publicKey],
  );
  if (rows.length === 0) return null;
  return rowToDevice(rows[0]);
}

/** Finds a device by its own row id, regardless of which account it
 * belongs to — callers (the device-approval route) are responsible for
 * checking `accountId` against the caller's own account before trusting
 * this result for anything account-scoped. */
export async function findDeviceById(db: SqlExecutor, deviceId: string): Promise<DeviceRecord | null> {
  const rows = await db.execute(
    `SELECT ${DEVICE_COLUMNS} FROM device WHERE id = ?`,
    [deviceId],
  );
  if (rows.length === 0) return null;
  return rowToDevice(rows[0]);
}

/** Lists every device on the account in insertion order (SQLite rowid),
 * including revoked ones — callers filter by `status` themselves if they
 * only want pending or active devices. Insertion order is what the
 * device-limit race check relies on: the database serialises inserts, so
 * unlike a client clock it can't disagree with who actually came first. */
export async function listDevicesForAccount(db: SqlExecutor, accountId: string): Promise<DeviceRecord[]> {
  const rows = await db.execute(
    `SELECT ${DEVICE_COLUMNS} FROM device WHERE account_id = ? ORDER BY rowid`,
    [accountId],
  );
  return rows.map(rowToDevice);
}

const NEVER_AUTO_REPLACED = new Set(["cloud", "ios"]);

/** The old entries that `target`, a newly enrolled device, replaces: a
 * reinstall or a fresh sign-in enrols a new device and leaves the old entry
 * behind, silent from then on. A match is an approved device on the same
 * account with the same non-null name and platform (never a cloud runner),
 * other than the approver and the target, that has not checked in since the
 * target enrolled (#1279). iPhones never match: iOS reports every iPhone's
 * name as "iPhone", so the name cannot tell a reinstall from a second phone. */
export function staleDuplicatesOf(devices: DeviceRecord[], target: DeviceRecord, approverId: string): DeviceRecord[] {
  if (target.name == null || target.platform == null || NEVER_AUTO_REPLACED.has(target.platform)) return [];
  return devices.filter(
    (d) =>
      d.id !== target.id &&
      d.id !== approverId &&
      d.accountId === target.accountId &&
      d.status === "approved" &&
      d.name === target.name &&
      d.platform === target.platform &&
      (d.lastSeenUnixMs ?? d.enrolledAtUnixMs) < target.enrolledAtUnixMs,
  );
}

/** Revokes an approved device only if it is still silent since `sinceUnixMs`
 * (no check-in at or after it), so a device that comes back between the
 * read and the revoke is kept. Returns whether it was revoked. */
export async function revokeIfSilentSince(
  db: SqlExecutor,
  deviceId: string,
  sinceUnixMs: number,
  nowUnixMs: number,
): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE device SET status = 'revoked', revoked_at_unix_ms = ? WHERE id = ? AND status = 'approved' AND COALESCE(last_seen_unix_ms, enrolled_at_unix_ms) < ? RETURNING id",
    [nowUnixMs, deviceId, sinceUnixMs],
  );
  if (rows.length > 0) await revokeRelayLabel(db, deviceId, nowUnixMs);
  return rows.length > 0;
}

/** Counts every device row for the account, including revoked ones. */
export async function countDevicesForAccount(db: SqlExecutor, accountId: string): Promise<number> {
  const rows = await db.execute("SELECT COUNT(*) as count FROM device WHERE account_id = ?", [accountId]);
  return Number(rows[0].count);
}

/** Counts only non-revoked device rows for the account. This is the count
 * that decides whether a newly-enrolling device is the account's "first"
 * device (auto-approved) — using `countDevicesForAccount` (which includes
 * revoked rows) here would permanently lock an account out once its only
 * device is revoked, since the count would never return to zero. */
export async function countActiveDevicesForAccount(db: SqlExecutor, accountId: string): Promise<number> {
  // A cloud runner is not a person's device: it never makes a real device "not first".
  const rows = await db.execute(
    "SELECT COUNT(*) as count FROM device WHERE account_id = ? AND status != 'revoked' AND COALESCE(platform, '') != 'cloud'",
    [accountId],
  );
  return Number(rows[0].count);
}

/** Enrolls a new device at the given status. Callers decide the status:
 * the account's first device is "approved" (it generates the group key
 * itself), every later device starts "pending" until an already-approved
 * device hands it the group key. */
export async function enrollDevice(
  db: SqlExecutor,
  accountId: string,
  publicKey: string,
  status: DeviceStatus,
  nowUnixMs: number,
  platform: DevicePlatform = "mac",
): Promise<DeviceRecord> {
  const id = crypto.randomUUID();
  await db.execute(
    "INSERT INTO device (id, account_id, public_key, status, enrolled_at_unix_ms, platform) VALUES (?, ?, ?, ?, ?, ?)",
    [id, accountId, publicKey, status, nowUnixMs, platform],
  );
  return {
    id,
    accountId,
    publicKey,
    name: null,
    platform,
    status,
    enrolledAtUnixMs: nowUnixMs,
    revokedAtUnixMs: null,
    replacesDeviceId: null,
  };
}

/** Registers the headless runner as an approved `cloud` device. Only the
 * SHA-256 of the runner token is stored, never the token itself. */
export async function enrollRunnerDevice(
  db: SqlExecutor,
  accountId: string,
  publicKey: string,
  name: string,
  runnerTokenHash: string,
  nowUnixMs: number,
): Promise<DeviceRecord> {
  const id = crypto.randomUUID();
  await db.execute(
    "INSERT INTO device (id, account_id, public_key, name, platform, status, enrolled_at_unix_ms, runner_token_hash) VALUES (?, ?, ?, ?, 'cloud', 'approved', ?, ?)",
    [id, accountId, publicKey, name, nowUnixMs, runnerTokenHash],
  );
  return { id, accountId, publicKey, name, platform: "cloud", status: "approved", enrolledAtUnixMs: nowUnixMs, revokedAtUnixMs: null, replacesDeviceId: null };
}

/** True when the account has an approved device that is not the cloud runner. */
export async function hasApprovedNonCloudDevice(db: SqlExecutor, accountId: string): Promise<boolean> {
  const rows = await db.execute(
    "SELECT COUNT(*) as count FROM device WHERE account_id = ? AND status = 'approved' AND COALESCE(platform, '') != 'cloud'",
    [accountId],
  );
  return Number(rows[0].count) > 0;
}

/** Every `cloud` device row with this public key (across accounts) and its stored token hash. */
export async function findRunnerDevicesByPublicKey(
  db: SqlExecutor,
  publicKey: string,
): Promise<{ device: DeviceRecord; runnerTokenHash: string | null }[]> {
  const rows = await db.execute(
    `SELECT ${DEVICE_COLUMNS}, runner_token_hash FROM device WHERE public_key = ? AND platform = 'cloud'`,
    [publicKey],
  );
  return rows.map((r) => ({ device: rowToDevice(r), runnerTokenHash: r.runner_token_hash == null ? null : (r.runner_token_hash as string) }));
}

/** Flips a pending device's status to approved. Does not check the
 * device's current status or account ownership — callers (the Worker
 * route) are responsible for verifying the device is pending and belongs
 * to the approving device's account before calling this. */
export async function approveDevice(db: SqlExecutor, deviceId: string): Promise<boolean> {
  // Only pending (or already approved: "Re-send Key") rows; a device that was
  // revoked or claimed for a reset in the meantime is left alone.
  const rows = await db.execute(
    "UPDATE device SET status = 'approved' WHERE id = ? AND status IN ('pending', 'approved') RETURNING id",
    [deviceId],
  );
  return rows.length === 1;
}

/** Marks a device revoked and records when. Does not check the device's
 * current status or account ownership — callers (the Worker route) are
 * responsible for verifying the target belongs to the revoking device's
 * account, and isn't already revoked, before calling this. */
export async function revokeDevice(db: SqlExecutor, deviceId: string, nowUnixMs: number): Promise<void> {
  await db.execute("UPDATE device SET status = 'revoked', revoked_at_unix_ms = ? WHERE id = ?", [nowUnixMs, deviceId]);
  await revokeRelayLabel(db, deviceId, nowUnixMs);
}

/** Sets a device's name. Does not check account ownership — callers (the
 * Worker route) are responsible for only ever calling this with the
 * authenticated caller's own device id, never an arbitrary target. */
export async function setDeviceName(db: SqlExecutor, deviceId: string, name: string): Promise<void> {
  await db.execute("UPDATE device SET name = ? WHERE id = ?", [name, deviceId]);
}

/** Marks a pending device as a swap for `replacesDeviceId` (or clears it with null). */
export async function setReplacesDevice(db: SqlExecutor, deviceId: string, replacesDeviceId: string | null): Promise<void> {
  await db.execute("UPDATE device SET replaces_device_id = ? WHERE id = ?", [replacesDeviceId, deviceId]);
}

/** Removes a device row outright. Only used to undo an enrolment that lost the device-limit race. */
/** Appended to a revoked device's key when it asks to join again (#1339), with the row id after it. */
export const RETIRED_KEY_MARK = "#retired-";

/** Moves a revoked device's key aside so the same key can enrol again as a new device (#1339). The revoked row stays,
 * with its id, so its backup series and `recoveryNeedsReconfirm` still see a revoked device. False when the row is not
 * (or no longer) revoked. */
export async function retireRevokedDeviceKey(db: SqlExecutor, deviceId: string, publicKey: string): Promise<boolean> {
  // Only from the key itself, so two racing requests never mark it twice.
  const rows = await db.execute(
    "UPDATE device SET public_key = public_key || ? || id WHERE id = ? AND status = 'revoked' AND public_key = ? RETURNING id",
    [RETIRED_KEY_MARK, deviceId, publicKey],
  );
  return rows.length > 0;
}

/** Puts a retired key back when its new enrolment was refused, so nothing enrols that key later without asking. */
export async function restoreRetiredDeviceKey(db: SqlExecutor, deviceId: string, publicKey: string): Promise<void> {
  await db.execute("UPDATE device SET public_key = ? WHERE id = ? AND status = 'revoked'", [publicKey, deviceId]);
}

export async function deleteDevice(db: SqlExecutor, deviceId: string): Promise<void> {
  await db.execute("DELETE FROM device WHERE id = ?", [deviceId]);
}

/** Points the account at a new data-plane database after a fresh-start
 * reset, and flags the reset notice email for the cron to send. Returns
 * false, changing nothing, when the account is claimed for deletion (or gone). */
export async function setAccountDatabase(
  db: SqlExecutor,
  accountId: string,
  name: string,
  url: string,
  nowUnixMs: number,
): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE account SET data_db_name = ?, data_db_url = ?, reset_notice_pending_unix_ms = ? WHERE id = ? AND deleting_since_unix_ms IS NULL RETURNING id",
    [name, url, nowUnixMs, accountId],
  );
  return rows.length === 1;
}

/** Records the Stripe customer for an account. Returns false, changing
 * nothing, when the account is claimed for deletion (or gone). */
export async function setStripeCustomer(db: SqlExecutor, accountId: string, customerId: string): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE account SET stripe_customer_id = ? WHERE id = ? AND deleting_since_unix_ms IS NULL RETURNING id",
    [customerId, accountId],
  );
  return rows.length === 1;
}

/** Stores a subscription's plan on the account. Cloud takes over the account
 * (and clears an inactivity warning, so a warned-then-paid account is warned
 * afresh after the plan ends); free only ends the subscription the account
 * is on, so a late event for an old subscription never ends a newer one.
 * Nothing is written to an account claimed for deletion. */
export async function applyPlan(db: SqlExecutor, accountId: string, subscriptionId: string, state: PlanState): Promise<boolean> {
  const set = [state.plan, state.untilUnixMs, state.interval, state.renews ? 1 : 0, subscriptionId];
  // The paid branch stores the tier (a paid plan without one is Cloud); the
  // free branch clears it, so a lapsed Plus account never reports "plus".
  const rows =
    state.plan === "cloud"
      ? await db.execute(
          "UPDATE account SET plan = ?, plan_until_unix_ms = ?, plan_interval = ?, plan_renews = ?, stripe_subscription_id = ?, plan_tier = ?, warned_at_unix_ms = NULL WHERE id = ? AND deleting_since_unix_ms IS NULL RETURNING id",
          [...set, state.tier === "plus" ? "plus" : "cloud", accountId],
        )
      : await db.execute(
          "UPDATE account SET plan = ?, plan_until_unix_ms = ?, plan_interval = ?, plan_renews = ?, stripe_subscription_id = ?, plan_tier = NULL WHERE id = ? AND stripe_subscription_id = ? AND deleting_since_unix_ms IS NULL RETURNING id",
          [...set, accountId, subscriptionId],
        );
  return rows.length === 1;
}

/** Marks the plan ended once its subscription is cancelled, so a retried
 * deletion skips the cancel. */
export async function endPlan(db: SqlExecutor, accountId: string): Promise<void> {
  await db.execute("UPDATE account SET plan = 'free', plan_tier = NULL, stripe_subscription_id = NULL WHERE id = ?", [accountId]);
}

// ponytail: stripe_event is never pruned; prune in the cron past ~100k rows.
export async function stripeEventSeen(db: SqlExecutor, id: string): Promise<boolean> {
  return (await db.execute("SELECT 1 FROM stripe_event WHERE id = ?", [id])).length > 0;
}

export async function recordStripeEvent(db: SqlExecutor, id: string, nowUnixMs: number): Promise<void> {
  await db.execute("INSERT OR IGNORE INTO stripe_event (id, received_at_unix_ms) VALUES (?, ?)", [id, nowUnixMs]);
}

/** Takes one of `limit` account-creation slots for an IP bucket in the
 * window after `sinceUnixMs`. A single statement, so concurrent first
 * sign-ins can't all see the last free slot (KV get-then-put could).
 * ponytail: one row per account ever created, never pruned; prune in the
 * cron if the table ever grows large enough to matter. */
export async function reserveAccountCreation(
  db: SqlExecutor,
  ipBucket: string,
  limit: number,
  sinceUnixMs: number,
  nowUnixMs: number,
): Promise<boolean> {
  const rows = await db.execute(
    "INSERT INTO account_creation (ip_bucket, created_at_unix_ms) SELECT ?, ? WHERE (SELECT COUNT(*) FROM account_creation WHERE ip_bucket = ? AND created_at_unix_ms > ?) < ? RETURNING ip_bucket",
    [ipBucket, nowUnixMs, ipBucket, sinceUnixMs, limit],
  );
  return rows.length === 1;
}

/** Queues a data-plane database for deletion by the cron (after 30 days). */
export async function retireDatabase(db: SqlExecutor, accountId: string, name: string, nowUnixMs: number): Promise<void> {
  await db.execute("INSERT INTO retired_database (name, account_id, retired_at_unix_ms) VALUES (?, ?, ?)", [
    name,
    accountId,
    nowUnixMs,
  ]);
}

/** Takes back `retireDatabase` for a database that is still in use (a reset
 * that failed before switching the account). Matches the exact row this
 * reset wrote, so another reset's row is never removed. */
export async function unretireDatabase(
  db: SqlExecutor,
  accountId: string,
  name: string,
  retiredAtUnixMs: number,
): Promise<void> {
  await db.execute("DELETE FROM retired_database WHERE account_id = ? AND name = ? AND retired_at_unix_ms = ?", [
    accountId,
    name,
    retiredAtUnixMs,
  ]);
}

/** Atomically claims a pending swap device for a reset by moving it to
 * "resetting". Returns false when another request already claimed it, or the
 * account is claimed for deletion (the deletion claim in turn refuses while a
 * device is resetting, so the two exclude each other). The claim time lets
 * the cron hand back a claim whose reset crashed. */
export async function claimSwapForReset(db: SqlExecutor, deviceId: string, nowUnixMs = Date.now()): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE device SET status = 'resetting', resetting_since_unix_ms = ? WHERE id = ? AND status = 'pending' AND replaces_device_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM account WHERE account.id = device.account_id AND account.deleting_since_unix_ms IS NOT NULL) RETURNING id",
    [nowUnixMs, deviceId],
  );
  return rows.length === 1;
}

/** Undoes `claimSwapForReset` when a later reset step fails, so the client
 * can retry. Only a still-resetting device goes back: one revoked in the
 * meantime stays revoked. */
export async function unclaimSwapForReset(db: SqlExecutor, deviceId: string): Promise<void> {
  await db.execute(
    "UPDATE device SET status = 'pending', resetting_since_unix_ms = NULL WHERE id = ? AND status = 'resetting'",
    [deviceId],
  );
}

/** The cron's version of `unclaimSwapForReset`: only a claim still older
 * than `beforeUnixMs`, so a claim retaken since the device was listed stays. */
export async function recoverStuckReset(db: SqlExecutor, deviceId: string, beforeUnixMs: number): Promise<void> {
  await db.execute(
    "UPDATE device SET status = 'pending', resetting_since_unix_ms = NULL WHERE id = ? AND status = 'resetting' AND resetting_since_unix_ms < ?",
    [deviceId, beforeUnixMs],
  );
}

/** Finishes a reset: approves the still-resetting device and clears its swap
 * link. Returns false if the device was revoked while the reset ran. */
export async function finishReset(db: SqlExecutor, deviceId: string): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE device SET status = 'approved', replaces_device_id = NULL, resetting_since_unix_ms = NULL WHERE id = ? AND status = 'resetting' RETURNING id",
    [deviceId],
  );
  return rows.length === 1;
}

/** Approved devices, other than `exceptDeviceId`, seen since `sinceUnixMs`. */
export async function recentlySeenApprovedDevices(
  db: SqlExecutor,
  accountId: string,
  exceptDeviceId: string,
  sinceUnixMs: number,
): Promise<{ id: string; name: string | null; platform: string | null }[]> {
  const rows = await db.execute(
    "SELECT id, name, platform FROM device WHERE account_id = ? AND status = 'approved' AND id != ? AND last_seen_unix_ms >= ? AND COALESCE(platform, '') != 'cloud'",
    [accountId, exceptDeviceId, sinceUnixMs],
  );
  return rows.map((r) => ({
    id: r.id as string,
    name: r.name == null ? null : (r.name as string),
    platform: r.platform == null ? null : (r.platform as string),
  }));
}

/** `wants` is stored as a JSON array of the allowed waitlist values. Returns
 * false, inserting nothing, when the account is claimed for deletion (or gone). */
export async function addToWaitlist(
  db: SqlExecutor,
  accountId: string,
  wants: string[],
  platform: DevicePlatform,
  nowUnixMs: number,
): Promise<boolean> {
  const rows = await db.execute(
    "INSERT INTO waitlist (account_id, wants, platform, created_at_unix_ms) SELECT ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM account WHERE id = ? AND deleting_since_unix_ms IS NULL) RETURNING account_id",
    [accountId, JSON.stringify(wants), platform, nowUnixMs, accountId],
  );
  return rows.length === 1;
}

/** Records an authenticated contact: stamps the account (clearing any
 * pending inactivity warning) and the calling device. Throws
 * AccountDeletingError for an account claimed for deletion, or gone. The
 * account row is written first: it serialises with the deletion claim, which
 * needs the warning this clears. */
export async function touchLastSeen(
  db: SqlExecutor,
  accountId: string,
  deviceId: string,
  nowUnixMs: number,
): Promise<void> {
  const rows = await db.execute(
    "UPDATE account SET last_seen_unix_ms = ?, warned_at_unix_ms = NULL WHERE id = ? AND deleting_since_unix_ms IS NULL RETURNING id",
    [nowUnixMs, accountId],
  );
  if (rows.length === 0) throw new AccountDeletingError();
  await db.execute("UPDATE device SET last_seen_unix_ms = ? WHERE id = ?", [nowUnixMs, deviceId]);
}

// ---- account deletion and the inactivity cron ----

/** Claims an inactive account for deletion, re-checking the inactivity
 * conditions in the same statement so a contact since it was read wins. An
 * account on UNLIMITED_EMAILS (marked in backup_listed), or taken off it after
 * `removedBeforeUnixMs`, is refused: it is still inside its notice.
 * Both claims refuse while a device is resetting (a reset could otherwise
 * switch the account to a database the deletion never sees). */
export async function claimInactiveForDeletion(
  db: SqlExecutor,
  accountId: string,
  nowUnixMs: number,
  warnedBeforeUnixMs: number,
  removedBeforeUnixMs: number,
): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE account SET deleting_since_unix_ms = ? WHERE id = ? AND deleting_since_unix_ms IS NULL AND warned_at_unix_ms < ? AND last_seen_unix_ms < warned_at_unix_ms AND (plan_until_unix_ms IS NULL OR plan_until_unix_ms < warned_at_unix_ms) AND ai_credit_micros <= 0 AND NOT EXISTS (SELECT 1 FROM device WHERE device.account_id = account.id AND device.status = 'resetting') AND NOT EXISTS (SELECT 1 FROM backup_listed l WHERE l.account_id = account.id AND (l.removed_at_unix_ms IS NULL OR l.removed_at_unix_ms > ?)) RETURNING id",
    [nowUnixMs, accountId, warnedBeforeUnixMs, removedBeforeUnixMs],
  );
  return rows.length === 1;
}

/** Claims an account for a self-serve deletion. */
export async function claimForDeletion(db: SqlExecutor, accountId: string, nowUnixMs: number): Promise<boolean> {
  const rows = await db.execute(
    "UPDATE account SET deleting_since_unix_ms = ? WHERE id = ? AND deleting_since_unix_ms IS NULL AND NOT EXISTS (SELECT 1 FROM device WHERE device.account_id = account.id AND device.status = 'resetting') RETURNING id",
    [nowUnixMs, accountId],
  );
  return rows.length === 1;
}

export async function findAccountById(db: SqlExecutor, accountId: string): Promise<AccountRecord | null> {
  const rows = await db.execute(`SELECT ${ACCOUNT_COLUMNS} FROM account WHERE id = ?`, [accountId]);
  return rows.length === 0 ? null : rowToAccount(rows[0]);
}

/** Accounts claimed for deletion before `beforeUnixMs` whose deletion never finished. */
export async function staleDeletionClaims(db: SqlExecutor, beforeUnixMs: number): Promise<AccountRecord[]> {
  const rows = await db.execute(`SELECT ${ACCOUNT_COLUMNS} FROM account WHERE deleting_since_unix_ms < ?`, [beforeUnixMs]);
  return rows.map(rowToAccount);
}

/** True while some account uses `name` as its data database. */
export async function isCurrentDatabase(db: SqlExecutor, name: string): Promise<boolean> {
  return (await db.execute("SELECT 1 FROM account WHERE data_db_name = ?", [name])).length > 0;
}

/** Retired databases of one account that no account currently uses. */
export async function retiredDatabasesForAccount(db: SqlExecutor, accountId: string): Promise<string[]> {
  const rows = await db.execute(
    "SELECT name FROM retired_database WHERE account_id = ? AND name NOT IN (SELECT data_db_name FROM account)",
    [accountId],
  );
  return rows.map((r) => r.name as string);
}

/** Retired databases older than `beforeUnixMs` that no account currently uses. */
export async function expiredRetiredDatabases(db: SqlExecutor, beforeUnixMs: number): Promise<string[]> {
  const rows = await db.execute(
    "SELECT name FROM retired_database WHERE retired_at_unix_ms < ? AND name NOT IN (SELECT data_db_name FROM account)",
    [beforeUnixMs],
  );
  return rows.map((r) => r.name as string);
}

export async function forgetRetiredDatabase(db: SqlExecutor, name: string): Promise<void> {
  await db.execute("DELETE FROM retired_database WHERE name = ?", [name]);
}

/** Runs backup-table work, tolerating a database the backup migration (0008) has not reached yet: only a
 * "no such table: backup_..." error is swallowed (and logged), so account delete and reset keep working if
 * the Worker is deployed before the migration is applied. Any other error still throws. */
export async function tolerateMissingBackupTables(what: string, fn: () => Promise<void>): Promise<void> {
  try {
    await fn();
  } catch (err) {
    if (/no such table:\s*"?backup_/i.test(String((err as Error)?.message ?? err))) {
      console.warn(`backup tables missing (migration 0008 not applied yet), skipped: ${what}`);
      return;
    }
    throw err;
  }
}

/** Removes the account's registry rows. The account row goes first: if a
 * later delete fails, the leftovers are orphans nothing reads, whereas an
 * account left with no devices would auto-approve the next sign-in onto a
 * database that no longer exists. */
export async function deleteAccountRows(db: SqlExecutor, accountId: string): Promise<void> {
  await db.execute("DELETE FROM account WHERE id = ?", [accountId]);
  await db.execute("DELETE FROM device WHERE account_id = ?", [accountId]);
  await db.execute("DELETE FROM waitlist WHERE account_id = ?", [accountId]);
  await db.execute("DELETE FROM retired_database WHERE account_id = ?", [accountId]);
  // Start fresh's claim (migration 0010); a registry that has not run it has no such table.
  try {
    await db.execute("DELETE FROM start_fresh_claim WHERE account_id = ?", [accountId]);
  } catch (err) {
    if (!/no such table:\s*"?start_fresh_claim/i.test(String((err as Error)?.message ?? err))) throw err;
  }
  // MCP relay labels (migration 0011) are tombstoned, not deleted: the name is never reused.
  await tombstoneAccountLabels(db, accountId, Date.now());
  // Whimbrel AI credit is forfeited with the account.
  await db.execute("DELETE FROM ai_hold WHERE account_id = ?", [accountId]);
  await db.execute("DELETE FROM ai_ledger WHERE account_id = ?", [accountId]);
  await db.execute("DELETE FROM ai_allowance_grant WHERE account_id = ?", [accountId]);
  // Hosted backups: the registry rows go with the account. backup_purge is NOT cleared here: it is
  // what deletes the account's objects from R2 (queued by deleteAccount before this runs). Its 'retired'
  // rows carry the old recovery blob and verifier for 30 days; those die with the account (the account
  // purge sweeps the whole prefix, retired objects included).
  // Its own call: a registry without migration 0012 must not skip the deletes below.
  await tolerateMissingBackupTables("deleteAccountRows listed mark", async () => {
    await db.execute("DELETE FROM backup_listed WHERE account_id = ?", [accountId]);
  });
  await tolerateMissingBackupTables("deleteAccountRows", async () => {
    await db.execute("UPDATE backup_purge SET old_recovery_blob = NULL, old_verifier_public_key = NULL, old_recovery_version = NULL WHERE account_id = ?", [accountId]);
    await db.execute("DELETE FROM backup_snapshot WHERE account_id = ?", [accountId]);
    await db.execute("DELETE FROM backup_series WHERE account_id = ?", [accountId]);
    await db.execute("DELETE FROM backup_challenge WHERE account_id = ?", [accountId]);
    await db.execute("DELETE FROM backup_account WHERE account_id = ?", [accountId]);
  });
}

// Devices of a deleted account (migration 0009). Only a hash of the device key is kept.

const DELETED_DEVICE_KEEP_MS = 365 * 24 * 60 * 60 * 1000;

async function deviceKeyHash(publicKey: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(publicKey));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** Before migration 0009 these behave as if nothing was ever recorded. */
async function unlessNoDeletedDeviceTable<T>(fallback: T, fn: () => Promise<T>): Promise<T> {
  try {
    return await fn();
  } catch (err) {
    if (/no such table:\s*"?deleted_device/i.test(String((err as Error)?.message ?? err))) return fallback;
    throw err;
  }
}

/** Records every device of the account except `exceptPublicKey`, the one asking for the deletion
 * (the Mac keeps its key, and must be able to turn sync on again). */
export async function recordDeletedDevices(db: SqlExecutor, accountId: string, exceptPublicKey: string, nowUnixMs: number): Promise<void> {
  await unlessNoDeletedDeviceTable(undefined, async () => {
    for (const device of await listDevicesForAccount(db, accountId)) {
      if (device.publicKey === exceptPublicKey) continue;
      await db.execute("INSERT OR REPLACE INTO deleted_device (key_hash, deleted_at_unix_ms) VALUES (?, ?)", [
        await deviceKeyHash(device.publicKey),
        nowUnixMs,
      ]);
    }
  });
}

export async function isDeletedDevice(db: SqlExecutor, publicKey: string): Promise<boolean> {
  const hash = await deviceKeyHash(publicKey);
  return unlessNoDeletedDeviceTable(false, async () =>
    (await db.execute("SELECT 1 as found FROM deleted_device WHERE key_hash = ?", [hash])).length > 0,
  );
}

export async function forgetDeletedDevice(db: SqlExecutor, publicKey: string): Promise<void> {
  const hash = await deviceKeyHash(publicKey);
  await unlessNoDeletedDeviceTable(undefined, async () => {
    await db.execute("DELETE FROM deleted_device WHERE key_hash = ?", [hash]);
  });
}

export async function pruneDeletedDevices(db: SqlExecutor, nowUnixMs: number): Promise<void> {
  await unlessNoDeletedDeviceTable(undefined, async () => {
    await db.execute("DELETE FROM deleted_device WHERE deleted_at_unix_ms < ?", [nowUnixMs - DELETED_DEVICE_KEEP_MS]);
  });
}

/** Accounts from before last-seen existed count as seen now, never as idle. */
export async function backfillLastSeen(db: SqlExecutor, nowUnixMs: number): Promise<void> {
  await db.execute("UPDATE account SET last_seen_unix_ms = ? WHERE last_seen_unix_ms IS NULL", [nowUnixMs]);
}

/** Devices claimed for a reset before `beforeUnixMs` (the reset crashed). */
export async function stuckResettingDevices(db: SqlExecutor, beforeUnixMs: number): Promise<string[]> {
  const rows = await db.execute("SELECT id FROM device WHERE status = 'resetting' AND resetting_since_unix_ms < ?", [
    beforeUnixMs,
  ]);
  return rows.map((r) => r.id as string);
}

export async function pendingResetNotices(
  db: SqlExecutor,
): Promise<{ id: string; email: string; resetAtUnixMs: number }[]> {
  const rows = await db.execute(
    "SELECT id, email, reset_notice_pending_unix_ms FROM account WHERE reset_notice_pending_unix_ms IS NOT NULL",
    [],
  );
  return rows.map((r) => ({ id: r.id as string, email: r.email as string, resetAtUnixMs: Number(r.reset_notice_pending_unix_ms) }));
}

/** Clears the notice only if no newer reset has replaced it since it was read. */
export async function clearResetNotice(db: SqlExecutor, accountId: string, resetAtUnixMs: number): Promise<void> {
  await db.execute("UPDATE account SET reset_notice_pending_unix_ms = NULL WHERE id = ? AND reset_notice_pending_unix_ms = ?", [
    accountId,
    resetAtUnixMs,
  ]);
}

/** Unwarned accounts last seen before `seenBeforeUnixMs`. Like a live plan,
 * Whimbrel AI credit exempts an account from the inactivity warning and
 * deletion (credit doesn't expire), here and in the three statements below. */
export async function accountsToWarn(db: SqlExecutor, seenBeforeUnixMs: number): Promise<{ id: string; email: string }[]> {
  const rows = await db.execute(
    "SELECT id, email FROM account WHERE warned_at_unix_ms IS NULL AND last_seen_unix_ms < ? AND (plan_until_unix_ms IS NULL OR plan_until_unix_ms < ?) AND ai_credit_micros <= 0",
    [seenBeforeUnixMs, seenBeforeUnixMs],
  );
  return rows.map((r) => ({ id: r.id as string, email: r.email as string }));
}

/** Records a sent warning, unless a device made contact since the account was
 * read (which would leave a warning that can never lead to deletion). */
export async function markWarned(db: SqlExecutor, accountId: string, nowUnixMs: number, seenBeforeUnixMs: number): Promise<void> {
  await db.execute(
    "UPDATE account SET warned_at_unix_ms = ? WHERE id = ? AND warned_at_unix_ms IS NULL AND last_seen_unix_ms < ? AND (plan_until_unix_ms IS NULL OR plan_until_unix_ms < ?) AND ai_credit_micros <= 0",
    [nowUnixMs, accountId, seenBeforeUnixMs, seenBeforeUnixMs],
  );
}

/** Accounts warned before `warnedBeforeUnixMs` with no contact since the warning. */
export async function accountsToDelete(db: SqlExecutor, warnedBeforeUnixMs: number): Promise<AccountRecord[]> {
  const rows = await db.execute(
    `SELECT ${ACCOUNT_COLUMNS} FROM account WHERE warned_at_unix_ms < ? AND last_seen_unix_ms < warned_at_unix_ms AND (plan_until_unix_ms IS NULL OR plan_until_unix_ms < warned_at_unix_ms) AND ai_credit_micros <= 0`,
    [warnedBeforeUnixMs],
  );
  return rows.map(rowToAccount);
}

/** The accounts the nightly job has seen on UNLIMITED_EMAILS: null while still marked listed, else when it
 * found them gone. Throws before migration 0012, so the caller can tell that from "none". */
export async function listedMarks(db: SqlExecutor): Promise<Map<string, number | null>> {
  const rows = await db.execute("SELECT account_id, removed_at_unix_ms FROM backup_listed", []);
  return new Map(rows.map((r) => [r.account_id as string, r.removed_at_unix_ms == null ? null : Number(r.removed_at_unix_ms)]));
}

/** Every pending or resetting swap device, across all accounts. */
export async function swapDevices(
  db: SqlExecutor,
): Promise<{ id: string; status: DeviceStatus; replacesDeviceId: string; enrolledAtUnixMs: number }[]> {
  const rows = await db.execute(
    "SELECT id, status, replaces_device_id, enrolled_at_unix_ms FROM device WHERE status IN ('pending', 'resetting') AND replaces_device_id IS NOT NULL",
    [],
  );
  return rows.map((r) => ({
    id: r.id as string,
    status: r.status as DeviceStatus,
    replacesDeviceId: r.replaces_device_id as string,
    enrolledAtUnixMs: Number(r.enrolled_at_unix_ms),
  }));
}

/** Deletes a device only while it is still pending (not approved or claimed
 * meanwhile) and no live swap has come to point at it since it was listed. */
export async function deletePendingDevice(db: SqlExecutor, deviceId: string): Promise<void> {
  await db.execute(
    "DELETE FROM device WHERE id = ? AND status = 'pending' AND NOT EXISTS (SELECT 1 FROM device d2 WHERE d2.replaces_device_id = device.id AND d2.status IN ('pending', 'resetting'))",
    [deviceId],
  );
}

function rowToAccount(row: SqlRow): AccountRecord {
  return {
    id: row.id as string,
    email: row.email as string,
    googleSub: row.google_sub as string,
    dataDbName: row.data_db_name as string,
    dataDbUrl: row.data_db_url as string,
    deletingSinceUnixMs: row.deleting_since_unix_ms == null ? null : Number(row.deleting_since_unix_ms),
    plan: row.plan === "cloud" ? "cloud" : "free",
    planUntilUnixMs: row.plan_until_unix_ms == null ? null : Number(row.plan_until_unix_ms),
    planInterval: row.plan_interval === "month" || row.plan_interval === "year" ? row.plan_interval : null,
    stripeCustomerId: row.stripe_customer_id == null ? null : (row.stripe_customer_id as string),
    stripeSubscriptionId: row.stripe_subscription_id == null ? null : (row.stripe_subscription_id as string),
    planRenews: row.plan_renews == null ? true : Number(row.plan_renews) !== 0,
    planTier: row.plan_tier === "cloud" || row.plan_tier === "plus" ? row.plan_tier : null,
    aiAllowanceMicros: row.ai_allowance_micros == null ? 0 : Number(row.ai_allowance_micros),
    aiAllowanceExpiresMs: row.ai_allowance_expires_ms == null ? null : Number(row.ai_allowance_expires_ms),
  };
}

function rowToDevice(row: SqlRow): DeviceRecord {
  return {
    id: row.id as string,
    accountId: row.account_id as string,
    publicKey: row.public_key as string,
    name: row.name == null ? null : (row.name as string),
    platform: row.platform == null ? null : (row.platform as string),
    status: row.status as DeviceStatus,
    enrolledAtUnixMs: Number(row.enrolled_at_unix_ms),
    revokedAtUnixMs: row.revoked_at_unix_ms == null ? null : Number(row.revoked_at_unix_ms),
    replacesDeviceId: row.replaces_device_id == null ? null : (row.replaces_device_id as string),
    lastSeenUnixMs: row.last_seen_unix_ms == null ? null : Number(row.last_seen_unix_ms),
  };
}
