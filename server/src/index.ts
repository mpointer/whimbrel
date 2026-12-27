import type { ExecutionContext, KVNamespace, R2Bucket, ScheduledController } from "@cloudflare/workers-types";
import { connect } from "@tursodatabase/serverless";
import { hasDeviceLimit, isEmailAllowed, isSignInAllowed } from "./allowlist";
import { allowedAudiences, googleJwks, verifyGoogleIdToken } from "./googleAuth";
import { mintDeviceToken, createAccountDatabase, deleteAccountDatabase, rotateAllTokens } from "./turso";
import { isCloud, kindOf, limitCheck } from "./limits";
import { handleRunnerAuth, registerRunner } from "./runner";
import { storeWrappedKeyForHandoff, fetchAndConsumeWrappedKey } from "./handoff";
import { ipBucket, rateLimit, rateLimited } from "./rateLimit";
import { deleteAccount, runInactivity } from "./inactivity";
import { aiBalance, allowanceView, creditPurchase, grantDueYearlyMonths, lastPurchaseMicros, purchaseByStripeRef, readAllowanceSetting, refundPurchase, settleStaleHolds, writeGrant, yearlyMonthAt, zeroAllowance } from "./aiCredit";
import { billingConfigured, isAiCreditEvent, isPlusSubscription, planFromSubscription, plusLinePeriod, stripeRequest, subscriptionIdOf, verifyStripeSignature } from "./stripe";
import { handleAiMessages, offeredAiModels } from "./aiProxy";
import { YEARLY_GRANTS_CRON } from "./schedules";
import { EMAIL_FROM, EMAIL_REPLY_TO, sendEmail } from "./email";
import * as bk from "./backup";
import { RELAY_LABEL_DOMAIN, TICKET_LIFETIME_S, acmeName, checkProof, cloudflareDns, isAcmeValue, labelForDevice, makeChallenge, ownLiveLabel, releaseLabel, signTicket, type RelayDeps, type RelayDns } from "./mcpRelay";
import {
  findAccountByGoogleSub,
  getOrCreateAccount,
  findDeviceByPublicKey,
  restoreRetiredDeviceKey,
  retireRevokedDeviceKey,
  findDeviceById,
  countActiveDevicesForAccount,
  enrollDevice,
  platformFor,
  touchLastSeen,
  listDevicesForAccount,
  approveDevice,
  revokeDevice,
  setDeviceName,
  staleDuplicatesOf,
  revokeIfSilentSince,
  setReplacesDevice,
  deleteDevice,
  setAccountDatabase,
  retireDatabase,
  reserveAccountCreation,
  unretireDatabase,
  claimSwapForReset,
  unclaimSwapForReset,
  finishReset,
  recentlySeenApprovedDevices,
  addToWaitlist,
  claimForDeletion,
  findAccountById,
  setStripeCustomer,
  applyPlan,
  stripeEventSeen,
  recordStripeEvent,
  recordDeletedDevices,
  isDeletedDevice,
  forgetDeletedDevice,
  AccountDeletingError,
  type AccountRecord,
  type DevicePlatform,
  type PhoneAudience,
  type DeviceRecord,
  type SqlExecutor,
  type SqlRow,
  type SqlStatement,
} from "./accounts";

export interface Env {
  GOOGLE_CLIENT_ID: string;
  /** iOS app OAuth client ID; empty/unset = iOS tokens rejected. */
  GOOGLE_IOS_CLIENT_ID?: string;
  /** Android app Web OAuth client ID; empty/unset = Android tokens rejected. */
  GOOGLE_ANDROID_CLIENT_ID?: string;
  TURSO_DATABASE_URL: string;
  TURSO_DATABASE_AUTH_TOKEN: string;
  TURSO_PLATFORM_API_TOKEN: string;
  TURSO_ORG_SLUG: string;
  TURSO_DB_GROUP: string;
  ALLOWED_GOOGLE_EMAILS: string;
  /** Exactly "true" opens sign-in to any verified Google account. */
  OPEN_SIGN_IN?: string;
  /** Comma-separated emails exempt from the free device limit. */
  UNLIMITED_EMAILS?: string;
  /** Comma-separated emails allowed to register a cloud routine runner (author-only phase). */
  RUNNER_EMAILS?: string;
  RESEND_API_KEY?: string;
  /** "on" lets Start fresh email the account. Unset or anything else: no start-fresh email, whatever RESEND_API_KEY is. */
  START_FRESH_EMAIL?: string;
  STRIPE_SECRET_KEY?: string;
  STRIPE_WEBHOOK_SECRET?: string;
  STRIPE_PRICE_MONTHLY?: string;
  STRIPE_PRICE_YEARLY?: string;
  /** Whimbrel Plus prices; unset = Plus checkout answers billing_unavailable. */
  STRIPE_PRICE_PLUS_MONTHLY?: string;
  STRIPE_PRICE_PLUS_YEARLY?: string;
  /** Optional Billing Portal configuration (`bpc_…`) for Whimbrel; the Stripe
   * account is shared, so the default portal could offer another product. */
  STRIPE_PORTAL_CONFIGURATION?: string;
  /** Whimbrel's own Anthropic key for the AI credit proxy; unset = 503 ai_unavailable. */
  ANTHROPIC_API_KEY?: string;
  ENROLLMENT_HANDOFF: KVNamespace;
  /** Hosted backups (R2 bucket `whimbrel-backups`). Unset = the backup routes answer 503 backups_unavailable. */
  BACKUPS?: R2Bucket;
  /** Rollout flag for hosted backups and recovery: a comma-separated email list. Empty or unset = everyone. */
  BACKUP_EMAILS?: string;
  /** MCP relay: the domain the labels live under (<label>.<domain>), the one the ACME records are written in. Must be
   * exactly "mcp.whimbrelapp.com", the domain the app has built in (core/mcp-relay-client/src/tls.rs): any other value
   * makes every relay route answer 503 relay_unavailable. Unset = /acme and /acme/clear answer 503 relay_unavailable. */
  MCP_RELAY_DOMAIN?: string;
  /** MCP relay allow-list: a comma-separated email list (case and spaces ignored). FAILS CLOSED: unset or empty means no
   * account may use the relay, and every relay route answers 403 relay_not_enabled. */
  MCP_RELAY_EMAILS?: string;
  /** Secret: base64 of the 32-byte Ed25519 seed that signs tunnel tickets (see wrangler.env.d.ts). */
  MCP_RELAY_TICKET_SIGNING_KEY?: string;
  /** Secrets for the ACME DNS-01 records of the relay domain's zone. */
  CLOUDFLARE_DNS_TOKEN?: string;
  CLOUDFLARE_ZONE_ID?: string;
}

/** Wraps the real Turso SQL connection behind the SqlExecutor interface
 * accounts.ts is written against. `TURSO_DATABASE_URL`/`TURSO_DATABASE_AUTH_TOKEN`
 * point at the control-plane database (account/device registry only —
 * never sync payload data). Not unit-tested directly — there is no way to
 * exercise a real Turso connection without a live database; this function
 * is exercised by an actual deploy, not this task's test suite. Note: this
 * function (and therefore `connect()`) is evaluated as part of each
 * exported handler's default `db` parameter, which runs BEFORE that
 * handler's own try block — a synchronous throw here (e.g. a missing
 * `TURSO_DATABASE_URL`) is caught by the top-level `fetch` handler's
 * try/catch instead, not by any individual route handler's. */
function tursoSqlExecutor(env: Env): SqlExecutor {
  const conn = connect({ url: env.TURSO_DATABASE_URL, authToken: env.TURSO_DATABASE_AUTH_TOKEN });
  return {
    async execute(sql: string, params: unknown[]): Promise<SqlRow[]> {
      const stmt = await conn.prepare(sql);
      if (stmt.reader) {
        return (await stmt.all(params)) as SqlRow[];
      }
      await stmt.run(params);
      return [];
    },
    async batch(stmts: SqlStatement[]): Promise<SqlRow[][]> {
      // With a mode, the client sends one Hrana request: BEGIN IMMEDIATE,
      // each statement gated on the one before succeeding, COMMIT, and a
      // ROLLBACK if anything failed. It throws on any statement error.
      const results = (await conn.batch(
        stmts.map((s) => ({ sql: s.sql, args: s.params as unknown[] })),
        "immediate",
      )) as { rows: SqlRow[] }[];
      return results.map((r) => r.rows);
    },
  };
}

const DEVICE_TOKEN_EXPIRATION = "1d";

const accountDeleting = () => Response.json({ error: "account_deleting" }, { status: 503 });

/** A route's catch-all: an account claimed for deletion is a 503, anything else a 502. */
function backendError(label: string, err: unknown): Response {
  if (err instanceof AccountDeletingError) return accountDeleting();
  console.error(`${label} failed`, err);
  return Response.json({ error: "sync backend unavailable" }, { status: 502 });
}

/** `findAccountByGoogleSub`, but an account claimed for deletion throws
 * AccountDeletingError: no route may mint, enrol or touch it. */
async function liveAccount(db: SqlExecutor, googleSub: string): Promise<AccountRecord | null> {
  const account = await findAccountByGoogleSub(db, googleSub);
  if (account?.deletingSinceUnixMs != null) throw new AccountDeletingError();
  return account;
}

/** `db` defaults to a real Turso connection built from `env`; tests pass a
 * fake `SqlExecutor` directly so the route's real business logic
 * (first-device auto-approval, revocation, pending status, per-account
 * database provisioning) can be exercised against real `accounts.ts`
 * functions instead of mocking them all away. */
export async function handleGoogleAuth(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: { idToken?: string; devicePublicKey?: string; platform?: unknown; startFresh?: unknown; requestAgain?: unknown };
  try {
    body = (await request.json()) as typeof body;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  if (
    typeof body.idToken !== "string" ||
    body.idToken.length === 0 ||
    typeof body.devicePublicKey !== "string" ||
    body.devicePublicKey.length === 0
  ) {
    return Response.json({ error: "idToken and devicePublicKey are required" }, { status: 400 });
  }

  let identity;
  try {
    identity = await verifyGoogleIdToken(body.idToken, allowedAudiences(env), googleJwks());
  } catch {
    return Response.json({ error: "invalid Google ID token" }, { status: 401 });
  }

  if (!isSignInAllowed(identity.email, env)) {
    return Response.json({ error: "email not allowed" }, { status: 403 });
  }

  try {
    const now = Date.now();

    const existingAccount = await liveAccount(db, identity.googleSub);
    // A phone must never become the account's first device (it can't create
    // the group key). Blank GOOGLE_IOS_CLIENT_ID / GOOGLE_ANDROID_CLIENT_ID never match (reject-by-default).
    const phone = phoneAudience(env, identity.audience);
    // This device belonged to a deleted account: don't recreate it unless the user turned sync on by hand.
    // Checked before the phone rule, so a phone learns the account is gone and clears its copy.
    if (!existingAccount && body.startFresh !== true && (await isDeletedDevice(db, body.devicePublicKey))) {
      return Response.json({ error: "account_deleted" }, { status: 403 });
    }
    if (phone && !existingAccount) return desktopRequired(); // before createAccountDatabase
    let dataDbName: string;
    let dataDbUrl: string;
    if (existingAccount) {
      dataDbName = existingAccount.dataDbName;
      dataDbUrl = existingAccount.dataDbUrl;
    } else {
      // Three a day per client IP (IPv6 by /64), reserved in the registry
      // before the database exists, so a burst can't overshoot. Skipped when
      // the header is absent (only outside Cloudflare). Fails closed: each
      // new account costs a database.
      const ip = request.headers.get("CF-Connecting-IP");
      if (ip) {
        const reserved = await reserveAccountCreation(db, ipBucket(ip), 3, now - 24 * 60 * 60 * 1000, now).catch((err) => {
          console.error("handleGoogleAuth: creation reservation failed, refusing", err);
          return false;
        });
        if (!reserved) return rateLimited();
      }
      const candidateDbName = `kestrel-sync-${crypto.randomUUID()}`;
      const createdDb = await createAccountDatabase(
        {
          platformApiToken: env.TURSO_PLATFORM_API_TOKEN,
          organizationSlug: env.TURSO_ORG_SLUG,
          group: env.TURSO_DB_GROUP,
        },
        candidateDbName,
      );
      dataDbName = createdDb.name;
      dataDbUrl = createdDb.url;
    }
    // An existing account is only ever re-read, never re-inserted: if it was
    // deleted since the read above, inserting would recreate it on its
    // deleted database.
    const account = existingAccount
      ? await liveAccount(db, identity.googleSub)
      : await getOrCreateAccount(db, identity.email, identity.googleSub, now, dataDbName, dataDbUrl);
    if (!account) return accountDeleting();
    // Lost a simultaneous first sign-in: the winner's database is the
    // account's, so ours is unused. Delete it now; if that fails, the cron
    // retries it from the retired list.
    if (!existingAccount && account.dataDbName !== dataDbName) {
      const orphan = dataDbName;
      await deleteAccountDatabase(
        { platformApiToken: env.TURSO_PLATFORM_API_TOKEN, organizationSlug: env.TURSO_ORG_SLUG },
        orphan,
      ).catch(async (err) => {
        console.error("handleGoogleAuth: orphan delete failed, retiring it", err);
        await retireDatabase(db, account.id, orphan, now);
      });
    }

    // Signing in to a live account again. Tidying only, so a failure never blocks a sign-in.
    await forgetDeletedDevice(db, body.devicePublicKey).catch((err) => console.error("handleGoogleAuth: forget failed", err));
    let device = await findDeviceByPublicKey(db, account.id, body.devicePublicKey);
    // A removed device asks to join again, only when the person presses the button (#1339). Its revoked row keeps its
    // id (backups, the recovery-key check) and moves its key aside; the same key then enrols as a new device, pending
    // until another device approves it, under the same limits as any new device. A silent renewal never sends this.
    if (device?.status === "revoked" && body.requestAgain === true) {
      if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `auth:${identity.googleSub}`, 30, 10 * 60))) return rateLimited();
      const revokedId = device.id;
      const publicKey = body.devicePublicKey;
      if (await retireRevokedDeviceKey(db, revokedId, publicKey)) {
        const restore = () => restoreRetiredDeviceKey(db, revokedId, publicKey);
        let enrolled: DeviceRecord | Response;
        try {
          enrolled = await enrolNewDevice(db, env, account, publicKey, platformFor(body.platform, phone), phone, now);
        } catch (err) {
          await restore().catch((restoreErr) => console.error("handleGoogleAuth: restoring a retired key failed", restoreErr));
          throw err;
        }
        if (enrolled instanceof Response) {
          await restore();
          return enrolled;
        }
        device = enrolled;
      }
    }
    if (device === null) {
      // Only new device keys count: a known device (a pending one polls every
      // few seconds) is never limited.
      if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `auth:${identity.googleSub}`, 30, 10 * 60))) return rateLimited();
      const enrolled = await enrolNewDevice(db, env, account, body.devicePublicKey, platformFor(body.platform, phone), phone, now);
      if (enrolled instanceof Response) return enrolled;
      device = enrolled;
    }

    if (device.status === "revoked") {
      return Response.json({ error: "device revoked" }, { status: 403 });
    }
    await touchLastSeen(db, account.id, device.id, now);
    // A device mid-reset gets no token until the reset has switched the
    // account to its new database.
    if (device.status === "pending" || device.status === "resetting") {
      return Response.json({ status: "pending" });
    }

    const tursoToken = await mintDeviceToken(
      {
        platformApiToken: env.TURSO_PLATFORM_API_TOKEN,
        organizationSlug: env.TURSO_ORG_SLUG,
        databaseName: account.dataDbName,
      },
      DEVICE_TOKEN_EXPIRATION,
    );
    const wrappedGroupKey = await fetchAndConsumeWrappedKey(env.ENROLLMENT_HANDOFF, device.id);

    return Response.json({
      status: "approved",
      tursoToken,
      tursoDatabaseUrl: account.dataDbUrl,
      wrappedGroupKey,
    });
  } catch (err) {
    return backendError("handleGoogleAuth", err);
  }
}

interface AuthenticatedApprovedDeviceRequestBody {
  idToken?: string;
  devicePublicKey?: string;
}

function phoneAudience(env: Env, audience: string): PhoneAudience | null {
  if (env.GOOGLE_IOS_CLIENT_ID && audience === env.GOOGLE_IOS_CLIENT_ID) return "ios";
  if (env.GOOGLE_ANDROID_CLIENT_ID && audience === env.GOOGLE_ANDROID_CLIENT_ID) return "android";
  return null;
}

/** Validates the body's credentials and the Google token, and applies the
 * sign-in gate. Does not look at the account or device. */
async function verifyCaller(
  body: AuthenticatedApprovedDeviceRequestBody,
  env: Env,
): Promise<{ email: string; googleSub: string; phone: PhoneAudience | null; devicePublicKey: string } | Response> {
  if (
    typeof body.idToken !== "string" ||
    body.idToken.length === 0 ||
    typeof body.devicePublicKey !== "string" ||
    body.devicePublicKey.length === 0
  ) {
    return Response.json({ error: "idToken and devicePublicKey are required" }, { status: 400 });
  }
  let identity;
  try {
    identity = await verifyGoogleIdToken(body.idToken, allowedAudiences(env), googleJwks());
  } catch {
    return Response.json({ error: "invalid Google ID token" }, { status: 401 });
  }
  if (!isSignInAllowed(identity.email, env)) {
    return Response.json({ error: "email not allowed" }, { status: 403 });
  }
  return {
    email: identity.email,
    googleSub: identity.googleSub,
    phone: phoneAudience(env, identity.audience),
    devicePublicKey: body.devicePublicKey,
  };
}

const desktopRequired = () => Response.json({ error: "desktop_required" }, { status: 409 });

/** Enrols a device with no existing row: the account's first active device
 * is approved (and must not be a phone), any later one is pending, and the
 * free device limit is enforced after the insert. */
async function enrolNewDevice(
  db: SqlExecutor,
  env: Env,
  account: AccountRecord,
  publicKey: string,
  platform: DevicePlatform,
  phone: PhoneAudience | null,
  now: number,
): Promise<DeviceRecord | Response> {
  const activeDeviceCount = await countActiveDevicesForAccount(db, account.id);
  if (phone && activeDeviceCount === 0) return desktopRequired();
  const status = activeDeviceCount === 0 ? "approved" : "pending";
  const device = await enrollDevice(db, account.id, publicKey, status, now, platform);
  const limited = await deviceLimitAfterEnrol(db, env, account, device, () => deleteDevice(db, device.id), now);
  return limited ?? device;
}

function deviceLimitResponse(kind: string, holders: DeviceRecord[]): Response {
  return Response.json(
    { error: "device_limit", kind, devices: holders.map(({ id, name, platform }) => ({ id, name, platform })) },
    { status: 409 },
  );
}

/** Runs after `device` is written. A device only counts rows inserted before
 * its own, so of two racing enrolments the later insert always yields:
 * either both see each other, or only the later one sees the earlier.
 * Calls `undo` to take back the write when over the limit, and also when
 * the check itself fails, so a transient error never leaves an unchecked
 * row behind. Returns the 409 to send, or null. */
async function deviceLimitAfterEnrol(
  db: SqlExecutor,
  env: Env,
  account: AccountRecord,
  device: DeviceRecord,
  undo: () => Promise<void>,
  now: number,
): Promise<Response | null> {
  if (!hasDeviceLimit(account.email, env, isCloud(account, now))) return null;
  try {
    const devices = await listDevicesForAccount(db, device.accountId);
    const own = devices.findIndex((d) => d.id === device.id);
    const earlier = (own < 0 ? devices : devices.slice(0, own)).filter((d) => d.id !== device.replacesDeviceId);
    const check = limitCheck(earlier, device.platform, false);
    if (check.ok) return null;
    await undo();
    return deviceLimitResponse(check.kind, check.holders);
  } catch (err) {
    await undo().catch((undoErr) => console.error("device limit undo failed", undoErr));
    throw err;
  }
}

/** Revokes a device and rotates every token on the account's database, so
 * the device's already-issued token stops working too. */
async function revokeAndRotate(db: SqlExecutor, env: Env, account: AccountRecord, deviceId: string): Promise<void> {
  await revokeDevice(db, deviceId, Date.now());
  await rotateAllTokens({
    platformApiToken: env.TURSO_PLATFORM_API_TOKEN,
    organizationSlug: env.TURSO_ORG_SLUG,
    databaseName: account.dataDbName,
  });
}

/** Shared auth gate for routes that require the caller to already be an
 * approved device on some account (used by `handleListDevices` and
 * `handleApproveDevice` — NOT by `handleGoogleAuth`, which has its own
 * distinct pending/first-device enrollment logic). Returns either the
 * authenticated `{account, device}` pair, or a `Response` the caller
 * should return immediately. */
async function authenticateApprovedDevice(
  body: AuthenticatedApprovedDeviceRequestBody,
  env: Env,
  db: SqlExecutor,
  allowPending = false,
): Promise<{ account: AccountRecord; device: DeviceRecord; phone: PhoneAudience | null } | Response> {
  const caller = await verifyCaller(body, env);
  if (caller instanceof Response) return caller;
  const account = await liveAccount(db, caller.googleSub);
  if (!account) {
    return Response.json({ error: "device not approved" }, { status: 403 });
  }
  const device = await findDeviceByPublicKey(db, account.id, caller.devicePublicKey);
  const waiting = device?.status === "pending" || device?.status === "resetting";
  if (!device || (device.status !== "approved" && !(allowPending && waiting))) {
    return Response.json({ error: "device not approved" }, { status: 403 });
  }
  await touchLastSeen(db, account.id, device.id, Date.now());
  return { account, device, phone: caller.phone };
}

/** `db` defaults to a real Turso connection built from `env`, same
 * pattern as `handleGoogleAuth`. */
export async function handleListDevices(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: AuthenticatedApprovedDeviceRequestBody;
  try {
    body = (await request.json()) as AuthenticatedApprovedDeviceRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }

  try {
    const authResult = await authenticateApprovedDevice(body, env, db);
    if (authResult instanceof Response) return authResult;

    const devices = await listDevicesForAccount(db, authResult.account.id);
    return Response.json({ devices });
  } catch (err) {
    return backendError("handleListDevices", err);
  }
}

interface ApproveDeviceRequestBody extends AuthenticatedApprovedDeviceRequestBody {
  wrappedGroupKey?: string;
}

/** `db` defaults to a real Turso connection built from `env`, same
 * pattern as `handleGoogleAuth`/`handleListDevices`. `targetDeviceId` is
 * the pending device's row id, taken from the route's `:id` path segment.
 * Only a `revoked` target device is rejected — an already-`approved`
 * device can be re-pushed a new wrapped key (e.g. after the handoff
 * store's 5-minute TTL expired before it polled), matching the design
 * spec's stated recovery path. This grants nothing an attacker doesn't
 * already have: the blob is wrapped to that specific device's own public
 * key, and the caller must already be an approved device on the same
 * account to reach this point at all. */
export async function handleApproveDevice(
  request: Request,
  env: Env,
  targetDeviceId: string,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: ApproveDeviceRequestBody;
  try {
    body = (await request.json()) as ApproveDeviceRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  if (typeof body.wrappedGroupKey !== "string" || body.wrappedGroupKey.length === 0) {
    return Response.json({ error: "wrappedGroupKey is required" }, { status: 400 });
  }

  try {
    const authResult = await authenticateApprovedDevice(body, env, db);
    if (authResult instanceof Response) return authResult;

    const targetDevice = await findDeviceById(db, targetDeviceId);
    if (!targetDevice || targetDevice.accountId !== authResult.account.id) {
      // Same 404 for "doesn't exist" and "belongs to a different account"
      // — never let a caller distinguish the two, which would leak
      // whether a device id exists on an account that isn't theirs.
      return Response.json({ error: "device not found" }, { status: 404 });
    }
    if (targetDevice.status === "revoked") {
      return Response.json({ error: "device is revoked" }, { status: 400 });
    }
    if (targetDevice.status === "resetting") {
      return Response.json({ error: "device is resetting" }, { status: 400 });
    }

    // A pending row that isn't a swap can still be over the limit (enrolled
    // before the limit existed, or left behind by a failed check), so check
    // again here rather than trust that it was checked at enrolment.
    // A re-enrolled device (a reinstall or a fresh sign-in) replaces the old
    // entry it left behind: approving it removes that entry, like a swap, so
    // the old entry neither piles up nor counts against the limit (#1279).
    const now = Date.now();
    const freshNonSwap = targetDevice.status === "pending" && !targetDevice.replacesDeviceId;
    const accountDevices = freshNonSwap ? await listDevicesForAccount(db, authResult.account.id) : [];
    const stale = freshNonSwap ? staleDuplicatesOf(accountDevices, targetDevice, authResult.device.id) : [];
    if (freshNonSwap && hasDeviceLimit(authResult.account.email, env, isCloud(authResult.account, now))) {
      // The old entries this approval removes don't count; every other device does.
      const others = accountDevices.filter((d) => d.id !== targetDevice.id && !stale.some((s) => s.id === d.id));
      const check = limitCheck(others, targetDevice.platform, false);
      if (!check.ok) return deviceLimitResponse(check.kind, check.holders);
    }

    await storeWrappedKeyForHandoff(env.ENROLLMENT_HANDOFF, targetDevice.id, body.wrappedGroupKey);
    if (!(await approveDevice(db, targetDevice.id))) {
      // Revoked or claimed for a reset since it was read above. Drop the key
      // just stored, so a reset device never picks up the old group key.
      await fetchAndConsumeWrappedKey(env.ENROLLMENT_HANDOFF, targetDevice.id);
      const now = await findDeviceById(db, targetDevice.id);
      return Response.json(
        { error: now?.status === "resetting" ? "device is resetting" : "device is revoked" },
        { status: 400 },
      );
    }
    // Approving a swap retires the computer or phone it replaces. The link is
    // cleared only after the revoke, so a failed revoke is retried by
    // approving again.
    if (targetDevice.replacesDeviceId) {
      // The replaced computer's relay label is released by its revoke (revokeDevice), and its tickets go stale. The new
      // computer never takes that label over: it gets a fresh one when it turns cloud apps on.
      const replaced = await findDeviceById(db, targetDevice.replacesDeviceId);
      if (replaced && replaced.accountId === authResult.account.id && replaced.status !== "revoked") {
        await revokeAndRotate(db, env, authResult.account, replaced.id);
      }
      await setReplacesDevice(db, targetDevice.id, null);
    }
    // Removing the old entries is best effort: the approval has already
    // happened, so a failure here is logged rather than reported as a failed
    // approval, and an entry left behind stays in the list to remove by hand.
    // Tokens are rotated first, so an entry is never revoked while its token
    // still works. An old device that signs in again after the rotation has
    // checked in, so the conditional revoke keeps it.
    if (stale.length > 0) {
      try {
        await rotateAllTokens({
          platformApiToken: env.TURSO_PLATFORM_API_TOKEN,
          organizationSlug: env.TURSO_ORG_SLUG,
          databaseName: authResult.account.dataDbName,
        });
        for (const d of stale) await revokeIfSilentSince(db, d.id, targetDevice.enrolledAtUnixMs, Date.now());
      } catch (err) {
        console.error("handleApproveDevice: removing the old entries failed", err);
      }
    }

    return Response.json({ status: "approved" });
  } catch (err) {
    return backendError("handleApproveDevice", err);
  }
}

/** `db` defaults to a real Turso connection built from `env`, same pattern
 * as `handleApproveDevice`. `targetDeviceId` is the device to revoke,
 * taken from the route's `:id` path segment. Rejects an already-revoked
 * target with 400, matching `handleApproveDevice`'s revoked-target
 * handling shape, so a caller can tell "just revoked it" apart from
 * "already was revoked" rather than getting a silent 200 either way.
 * After updating the device's own status, rotates every token for the
 * account's data-plane database — the only lever Turso's API exposes for
 * actually cutting off access rather than just blocking future
 * re-approval (see docs/superpowers/specs/2026-07-31-device-revocation-and-naming-design.md). */
export async function handleRevokeDevice(
  request: Request,
  env: Env,
  targetDeviceId: string,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: AuthenticatedApprovedDeviceRequestBody;
  try {
    body = (await request.json()) as AuthenticatedApprovedDeviceRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }

  try {
    const authResult = await authenticateApprovedDevice(body, env, db);
    if (authResult instanceof Response) return authResult;

    const targetDevice = await findDeviceById(db, targetDeviceId);
    if (!targetDevice || targetDevice.accountId !== authResult.account.id) {
      return Response.json({ error: "device not found" }, { status: 404 });
    }
    if (targetDevice.status === "revoked") {
      return Response.json({ error: "device is already revoked" }, { status: 400 });
    }

    await revokeAndRotate(db, env, authResult.account, targetDevice.id);

    return Response.json({ status: "revoked" });
  } catch (err) {
    return backendError("handleRevokeDevice", err);
  }
}

/** Registers the headless cloud runner as a device. Same auth as approve:
 * the caller is a Google-authed, approved device. The body carries only the
 * runner's public key, name and the SHA-256 of its token; the token and the
 * group key reach the runner out of band and never pass through here. */
export async function handleRegisterRunner(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: AuthenticatedApprovedDeviceRequestBody & { runnerPublicKey?: unknown; name?: unknown; runnerTokenHash?: unknown };
  try {
    body = (await request.json()) as typeof body;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  try {
    const authResult = await authenticateApprovedDevice(body, env, db);
    if (authResult instanceof Response) return authResult;
    return await registerRunner(db, env, authResult.account, body, Date.now());
  } catch (err) {
    return backendError("handleRegisterRunner", err);
  }
}

// ---- MCP relay (src/mcpRelay.ts) ----

const relayUnavailable = () => Response.json({ error: "relay_unavailable" }, { status: 503 });
/** The account is not on MCP_RELAY_EMAILS. */
const relayNotEnabled = () => Response.json({ error: "relay_not_enabled" }, { status: 403 });
const plusRequired = () => Response.json({ error: "plus required" }, { status: 402 });
const noContent = () => new Response(null, { status: 204 });

const hasRelayPlan = (account: AccountRecord, now: number): boolean => paidTier(account, now) !== null;

/** A relay call without a good `proof` (see mcpRelay.ts, "Device proof"): one fixed answer for missing, malformed,
 * expired, or minted for another device. */
const deviceProofRequired = () => Response.json({ error: "device_proof_required" }, { status: 401 });

/** Shared by the relay routes: parses the body, authenticates an approved device, checks the account is on
 * MCP_RELAY_EMAILS (403 relay_not_enabled otherwise, on every route), checks MCP_RELAY_DOMAIN is unset or the domain the
 * app has built in (503 otherwise), checks the body's `proof` that the caller holds that device's private key (every
 * route but /challenge, which hands the proof out), and runs `fn`. The app reads a /challenge 200 as "enabled" and its
 * 403 relay_not_enabled as "not enabled", so the allow-list check comes before the 503s below.
 * The proof key derives from MCP_RELAY_TICKET_SIGNING_KEY, so without it every relay route answers 503.
 * A registry that has not had migration 0011 yet answers 503 relay_unavailable. */
async function relayRoute(
  name: string,
  request: Request,
  env: Env,
  db: SqlExecutor,
  now: number,
  fn: (c: { body: AuthenticatedApprovedDeviceRequestBody & Record<string, unknown>; account: AccountRecord; device: DeviceRecord; seed: string }) => Promise<Response>,
  requireProof = true,
): Promise<Response> {
  let body: AuthenticatedApprovedDeviceRequestBody & Record<string, unknown>;
  try {
    body = (await request.json()) as typeof body;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  try {
    const auth = await authenticateApprovedDevice(body, env, db);
    if (auth instanceof Response) return auth;
    if (!isEmailAllowed(auth.account.email, env.MCP_RELAY_EMAILS)) return relayNotEnabled();
    if (env.MCP_RELAY_DOMAIN && env.MCP_RELAY_DOMAIN !== RELAY_LABEL_DOMAIN) {
      console.error(
        `${name}: MCP_RELAY_DOMAIN is ${JSON.stringify(env.MCP_RELAY_DOMAIN)}, but the app only uses ${RELAY_LABEL_DOMAIN}. Every relay route answers 503 until it is set to ${RELAY_LABEL_DOMAIN} or removed.`,
      );
      return relayUnavailable();
    }
    const seed = env.MCP_RELAY_TICKET_SIGNING_KEY;
    if (!seed) return relayUnavailable();
    if (requireProof && !(await checkProof(seed, auth.account.id, auth.device.id, body.proof, now))) return deviceProofRequired();
    return await fn({ body, account: auth.account, device: auth.device, seed });
  } catch (err) {
    if (err instanceof Error && /no such table: mcp_relay_label/.test(err.message)) return relayUnavailable();
    return backendError(name, err);
  }
}

/** POST /v1/mcp-relay/challenge -> { challenge, expUnix }: this device's proof, sealed to its own public key. Only the
 * holder of the private key can open it and send it back as `proof: { value, expUnix }` on the other relay routes.
 * Not plan-gated (acme/clear and release are not either) and does not touch the label table. */
export async function handleMcpRelayChallenge(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  _deps: RelayDeps = {},
): Promise<Response> {
  return relayRoute(
    "handleMcpRelayChallenge",
    request,
    env,
    db,
    now,
    async ({ account, device, seed }) => {
      const out = await makeChallenge(seed, account.id, device.id, device.publicKey, now);
      if (!out) return Response.json({ error: "device key unusable" }, { status: 400 });
      return Response.json(out);
    },
    false,
  );
}

/** POST /v1/mcp-relay/label -> { label }. */
export async function handleMcpRelayLabel(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  deps: RelayDeps = {},
): Promise<Response> {
  return relayRoute("handleMcpRelayLabel", request, env, db, now, async ({ account, device }) => {
    const { label } = await labelForDevice(db, account.id, device.id, now, deps.newLabel);
    return Response.json({ label });
  });
}

/** POST /v1/mcp-relay/ticket -> { ticket, expUnix }. Plus and Cloud only. */
export async function handleMcpRelayTicket(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  deps: RelayDeps = {},
): Promise<Response> {
  return relayRoute("handleMcpRelayTicket", request, env, db, now, async ({ account, device, seed }) => {
    if (!hasRelayPlan(account, now)) return plusRequired();
    const { label, gen } = await labelForDevice(db, account.id, device.id, now, deps.newLabel);
    const expUnix = Math.floor(now / 1000) + TICKET_LIFETIME_S;
    const ticket = await signTicket({ label, account_id: account.id, device_id: device.id, exp_unix: expUnix, gen }, seed);
    return Response.json({ ticket, expUnix });
  });
}

/** The DNS writer and domain for an ACME call, or null when the relay is not configured. */
function relayDns(env: Env, deps: RelayDeps): { dns: RelayDns; domain: string } | null {
  const domain = env.MCP_RELAY_DOMAIN;
  if (!domain) return null;
  if (deps.dns) return { dns: deps.dns, domain };
  if (!env.CLOUDFLARE_DNS_TOKEN || !env.CLOUDFLARE_ZONE_ID) return null;
  return { dns: cloudflareDns(env.CLOUDFLARE_DNS_TOKEN, env.CLOUDFLARE_ZONE_ID), domain };
}

/** POST /v1/mcp-relay/acme { value } -> 204. The record name always comes from the caller's own label. */
export async function handleMcpRelayAcme(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  deps: RelayDeps = {},
): Promise<Response> {
  return relayRoute("handleMcpRelayAcme", request, env, db, now, async ({ body, account, device }) => {
    if (!isAcmeValue(body.value)) return Response.json({ error: "value must be 43 base64url characters" }, { status: 400 });
    if (!hasRelayPlan(account, now)) return plusRequired();
    const target = relayDns(env, deps);
    if (!target) return relayUnavailable();
    const label = await ownLiveLabel(db, account.id, device.id);
    if (!label) return Response.json({ error: "no label" }, { status: 409 });
    await target.dns.setTxt(acmeName(label, target.domain), body.value);
    return noContent();
  });
}

/** POST /v1/mcp-relay/acme/clear -> 204. Not plan-gated: a lapsed account can still tidy its record. */
export async function handleMcpRelayAcmeClear(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  deps: RelayDeps = {},
): Promise<Response> {
  return relayRoute("handleMcpRelayAcmeClear", request, env, db, now, async ({ account, device }) => {
    const target = relayDns(env, deps);
    if (!target) return relayUnavailable();
    const label = await ownLiveLabel(db, account.id, device.id);
    if (!label) return noContent();
    await target.dns.clearTxt(acmeName(label, target.domain));
    return noContent();
  });
}

/** POST /v1/mcp-relay/release -> 204. */
export async function handleMcpRelayRelease(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  _deps: RelayDeps = {},
): Promise<Response> {
  return relayRoute("handleMcpRelayRelease", request, env, db, now, async ({ account, device }) => {
    await releaseLabel(db, account.id, device.id, now);
    return noContent();
  });
}

interface SetDeviceNameRequestBody extends AuthenticatedApprovedDeviceRequestBody {
  name?: string;
}

/** `db` defaults to a real Turso connection built from `env`, same pattern
 * as the other device routes. Unlike `handleApproveDevice`/
 * `handleRevokeDevice`, there is no `:id` path segment — this always
 * operates on the calling device's own record, resolved by
 * `authenticateApprovedDevice` from the request's own `idToken`/
 * `devicePublicKey`, never an arbitrary target (see
 * docs/superpowers/specs/2026-07-31-device-revocation-and-naming-design.md). */
export async function handleSetDeviceName(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: SetDeviceNameRequestBody;
  try {
    body = (await request.json()) as SetDeviceNameRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  if (typeof body.name !== "string" || body.name.length === 0) {
    return Response.json({ error: "name is required" }, { status: 400 });
  }

  try {
    // Pending devices may name themselves so the approver sees what they are approving.
    // The name is unverified text: control/format/private/unassigned/line-separator characters are
    // stripped, spaces collapsed, and it is capped at 100 code points; the comparison code is what vouches for the device.
    // Bound the input first (cheap), then strip non-printing/layout characters, collapse spaces.
    const name = [...body.name.slice(0, 400).replace(/[\p{Cc}\p{Cf}\p{Cs}\p{Co}\p{Cn}\p{Zl}\p{Zp}]/gu, "").replace(/\s+/g, " ")]
      .slice(0, 100)
      .join("")
      .trim();
    if (name.length === 0) {
      return Response.json({ error: "name is required" }, { status: 400 });
    }
    const authResult = await authenticateApprovedDevice(body, env, db, true);
    if (authResult instanceof Response) return authResult;

    await setDeviceName(db, authResult.device.id, name);

    return Response.json({ status: "ok" });
  } catch (err) {
    return backendError("handleSetDeviceName", err);
  }
}

interface SwapDeviceRequestBody extends AuthenticatedApprovedDeviceRequestBody {
  platform?: unknown;
  replaceDeviceId?: string;
}

/** The "use this computer instead" path at the device limit. The caller is
 * not yet approved: it enrols (or stays) pending with `replaces_device_id`
 * set, and the replaced device keeps syncing until something approves the
 * caller, at which point `handleApproveDevice` revokes it. */
export async function handleSwapDevice(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: SwapDeviceRequestBody;
  try {
    body = (await request.json()) as SwapDeviceRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }

  try {
    const caller = await verifyCaller(body, env);
    if (caller instanceof Response) return caller;
    const account = await liveAccount(db, caller.googleSub);
    if (!account) {
      return Response.json({ error: "device not found" }, { status: 404 });
    }
    const existing = await findDeviceByPublicKey(db, account.id, caller.devicePublicKey);
    if (existing?.status === "revoked") {
      return Response.json({ error: "device revoked" }, { status: 403 });
    }
    if (existing?.status === "approved") {
      return Response.json({ error: "device already approved" }, { status: 400 });
    }
    if (existing?.status === "resetting") {
      return Response.json({ error: "reset_in_progress" }, { status: 409 });
    }
    const now = Date.now();
    let target = typeof body.replaceDeviceId === "string" ? await findDeviceById(db, body.replaceDeviceId) : null;
    // Swapping out another pending swap (the device the limit named) means
    // swapping out the device that swap was going to replace.
    if (target?.status === "pending" && target.replacesDeviceId && target.accountId === account.id && target.id !== existing?.id) {
      const orphan = target;
      target = await findDeviceById(db, orphan.replacesDeviceId!);
      // That device is gone, so the old swap can never complete. Swap out
      // the orphaned swap itself instead: the caller stays pending, so the
      // only ways forward are an approved device's approval or a reset (with
      // its quiet-period check and notice), never an automatic approval.
      if (!target || target.accountId !== account.id || target.status === "revoked") target = orphan;
    }
    if (target?.accountId === account.id && target.status === "resetting") {
      return Response.json({ error: "reset_in_progress" }, { status: 409 });
    }
    // Same 404 for missing, revoked, or on another account, as in approve/revoke.
    if (!target || target.accountId !== account.id || target.status === "revoked" || target.id === existing?.id) {
      return Response.json({ error: "device not found" }, { status: 404 });
    }
    const platform = existing ? existing.platform : platformFor(body.platform, caller.phone);
    if (kindOf(platform) !== kindOf(target.platform)) {
      return Response.json({ error: "swap_kind_mismatch" }, { status: 400 });
    }

    // The newest swap of a device wins: older pending swaps of the same
    // target are abandoned attempts. Left in place, they would hold the slot
    // and, if later approved, leave two computers.
    for (const d of await listDevicesForAccount(db, account.id)) {
      if (d.id !== existing?.id && d.status === "pending" && d.replacesDeviceId === target.id) await deleteDevice(db, d.id);
    }

    const device =
      existing ?? (await enrollDevice(db, account.id, caller.devicePublicKey, "pending", now, platformFor(body.platform, caller.phone)));
    await setReplacesDevice(db, device.id, target.id);
    const limited = await deviceLimitAfterEnrol(db, env, account, { ...device, replacesDeviceId: target.id }, () =>
      existing ? setReplacesDevice(db, device.id, existing.replacesDeviceId ?? null) : deleteDevice(db, device.id),
      now,
    );
    if (limited) return limited;
    await touchLastSeen(db, account.id, device.id, now);
    return Response.json({ status: "pending" });
  } catch (err) {
    return backendError("handleSwapDevice", err);
  }
}

const WAITLIST_WANTS = ["more_devices", "routines_while_closed", "phone_notifications", "backups", "practice"];

interface WaitlistRequestBody extends AuthenticatedApprovedDeviceRequestBody {
  wants?: unknown;
  platform?: unknown;
}

/** "Join the waitlist" at the device limit. The caller's device need not be
 * enrolled (it was just refused), but the account must exist. */
export async function handleWaitlist(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: WaitlistRequestBody;
  try {
    body = (await request.json()) as WaitlistRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  const sent = Array.isArray(body.wants) ? body.wants : [];
  const wants = WAITLIST_WANTS.filter((w) => sent.includes(w));
  if (wants.length === 0) {
    return Response.json({ error: "wants_required" }, { status: 400 });
  }

  try {
    const caller = await verifyCaller(body, env);
    if (caller instanceof Response) return caller;
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `waitlist:${caller.googleSub}`, 5, 24 * 60 * 60))) return rateLimited();
    const account = await liveAccount(db, caller.googleSub);
    if (!account) {
      return Response.json({ error: "device not approved" }, { status: 403 });
    }
    const now = Date.now();
    const device = await findDeviceByPublicKey(db, account.id, caller.devicePublicKey);
    if (device && device.status !== "revoked") await touchLastSeen(db, account.id, device.id, now);
    if (!(await addToWaitlist(db, account.id, wants, platformFor(body.platform, caller.phone), now))) throw new AccountDeletingError();
    return Response.json({ status: "ok" });
  } catch (err) {
    return backendError("handleWaitlist", err);
  }
}

/** The auth recipe for the billing routes: like the waitlist, the caller's
 * device need not be enrolled (at the free limit it was just refused). The
 * Google token proves account ownership; nothing here grants sync access. */
async function billingAccount(
  body: AuthenticatedApprovedDeviceRequestBody,
  env: Env,
  db: SqlExecutor,
  now: number,
): Promise<{ account: AccountRecord; googleSub: string } | Response> {
  const caller = await verifyCaller(body, env);
  if (caller instanceof Response) return caller;
  const account = await liveAccount(db, caller.googleSub);
  if (!account) return Response.json({ error: "device not approved" }, { status: 403 });
  const device = await findDeviceByPublicKey(db, account.id, caller.devicePublicKey);
  if (device && device.status !== "revoked") await touchLastSeen(db, account.id, device.id, now);
  return { account, googleSub: caller.googleSub };
}

const billingUnavailable = () => Response.json({ error: "billing_unavailable" }, { status: 503 });
/** Stripe's own error body never reaches the client. */
const billingFailed = () => Response.json({ error: "billing_failed" }, { status: 502 });

async function readBody(request: Request): Promise<AuthenticatedApprovedDeviceRequestBody | null> {
  try {
    return (await request.json()) as AuthenticatedApprovedDeviceRequestBody;
  } catch {
    return null;
  }
}

/** Which paid product the account is on, or null when it is not on a paid
 * plan (gated like the plan fields, so a lapsed Plus never reports "plus").
 * A paid account stored before tiers existed has no tier and is Cloud. */
function paidTier(account: AccountRecord, now: number): "cloud" | "plus" | null {
  return isCloud(account, now) ? (account.planTier ?? "cloud") : null;
}

/** True when a Plus checkout can work: billing is configured and both Plus
 * price ids are set (non-empty). The app offers Plus only then. */
function plusAvailable(env: Env): boolean {
  const set = (p: string | undefined) => typeof p === "string" && p !== "";
  return billingConfigured(env) && set(env.STRIPE_PRICE_PLUS_MONTHLY) && set(env.STRIPE_PRICE_PLUS_YEARLY);
}

/** The Plus price ids that are set. */
function plusPriceIds(env: Env): string[] {
  return [env.STRIPE_PRICE_PLUS_MONTHLY, env.STRIPE_PRICE_PLUS_YEARLY].filter((p): p is string => typeof p === "string" && p !== "");
}

/** The caller's plan, for the app's Cloud row. */
export async function handleAccountPlan(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
): Promise<Response> {
  const body = await readBody(request);
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const auth = await billingAccount(body, env, db, now);
    if (auth instanceof Response) return auth;
    const { account } = auth;
    const cloud = isCloud(account, now);
    return Response.json({
      plan: cloud ? "cloud" : "free",
      until: cloud ? account.planUntilUnixMs : null,
      interval: cloud ? account.planInterval : null,
      renews: cloud ? account.planRenews : null,
      plan_tier: paidTier(account, now),
      billing: billingConfigured(env),
      plus_available: plusAvailable(env),
    });
  } catch (err) {
    return backendError("handleAccountPlan", err);
  }
}

/** Starts a Stripe Checkout session for Cloud or Plus (`plan`, default
 * "cloud" for old clients) and returns its URL. */
export async function handleBillingCheckout(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  fetcher: typeof fetch = fetch,
  now: number = Date.now(),
): Promise<Response> {
  const body = (await readBody(request)) as (AuthenticatedApprovedDeviceRequestBody & { interval?: unknown; plan?: unknown }) | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  const interval = body.interval;
  if (interval !== "month" && interval !== "year") return Response.json({ error: "interval_required" }, { status: 400 });
  const plan = body.plan === undefined ? "cloud" : body.plan;
  if (plan !== "cloud" && plan !== "plus") return Response.json({ error: "plan_invalid" }, { status: 400 });
  if (!billingConfigured(env)) return billingUnavailable();
  try {
    const auth = await billingAccount(body, env, db, now);
    if (auth instanceof Response) return auth;
    const { account, googleSub } = auth;
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `billing:${googleSub}`, 20, 60 * 60))) return rateLimited();
    // v1: no switching between Cloud and Plus; an account on either is refused.
    if (isCloud(account, now)) return Response.json({ error: "already_cloud" }, { status: 409 });
    // After the 409, so a paid account always hears already_cloud, whatever is set.
    const price =
      plan === "plus"
        ? interval === "year" ? env.STRIPE_PRICE_PLUS_YEARLY : env.STRIPE_PRICE_PLUS_MONTHLY
        : interval === "year" ? env.STRIPE_PRICE_YEARLY : env.STRIPE_PRICE_MONTHLY;
    // Never send Stripe an undefined price: an unset Plus price is unavailable.
    if (!price) return billingUnavailable();
    const params: Record<string, string> = {
      mode: "subscription",
      "line_items[0][price]": price,
      "line_items[0][quantity]": "1",
      client_reference_id: account.id,
      "subscription_data[metadata][account_id]": account.id,
      "automatic_tax[enabled]": "true",
      billing_address_collection: "required",
      success_url: "https://whimbrelapp.com/cloud/thanks/",
      cancel_url: "https://whimbrelapp.com/cloud/cancelled/",
    };
    // The tier rides on the subscription, so a renewal on a retired Plus price stays Plus.
    if (plan === "plus") params["subscription_data[metadata][tier]"] = "plus";
    // Plus only: Checkout shows an "Add promotion code" box. Nothing changes
    // until a promotion code exists in Stripe. Cloud is retired for new buyers.
    if (plan === "plus") params.allow_promotion_codes = "true";
    if (account.stripeCustomerId) {
      params.customer = account.stripeCustomerId;
      params["customer_update[address]"] = "auto";
    } else {
      params.customer_email = account.email;
    }
    const res = await stripeRequest(env.STRIPE_SECRET_KEY!, "POST", "checkout/sessions", params, fetcher);
    if (!res.ok || typeof res.body?.url !== "string") return billingFailed();
    return Response.json({ url: res.body.url });
  } catch (err) {
    return backendError("handleBillingCheckout", err);
  }
}

/** The AI credit packs, in dollars, and what each costs in cents before tax. */
const AI_PACKS: Record<string, number> = { "10": 1000, "25": 2500 };

/** Starts a Stripe Checkout session (one-time payment) for a pack of AI
 * credit and returns its URL. The webhook credits it. */
export async function handleAiCheckout(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  fetcher: typeof fetch = fetch,
  now: number = Date.now(),
): Promise<Response> {
  const body = (await readBody(request)) as (AuthenticatedApprovedDeviceRequestBody & { pack?: unknown }) | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  const cents = typeof body.pack === "string" && Object.hasOwn(AI_PACKS, body.pack) ? AI_PACKS[body.pack] : null;
  if (cents === null) return Response.json({ error: "pack_required" }, { status: 400 });
  if (!billingConfigured(env)) return billingUnavailable();
  try {
    const auth = await billingAccount(body, env, db, now);
    if (auth instanceof Response) return auth;
    const { account, googleSub } = auth;
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `billing:${googleSub}`, 20, 60 * 60))) return rateLimited();
    // The Stripe account is shared: the webhook acts only on kind=ai_credit,
    // on the session (purchase) and on the PaymentIntent (refund).
    const params: Record<string, string> = {
      mode: "payment",
      "line_items[0][price_data][currency]": "usd",
      "line_items[0][price_data][unit_amount]": String(cents),
      "line_items[0][price_data][product_data][name]": "Whimbrel AI credit",
      "line_items[0][price_data][product_data][tax_code]": "txcd_10000000",
      "line_items[0][price_data][tax_behavior]": "exclusive",
      "line_items[0][quantity]": "1",
      "metadata[kind]": "ai_credit",
      "metadata[account_id]": account.id,
      "payment_intent_data[metadata][kind]": "ai_credit",
      "payment_intent_data[metadata][account_id]": account.id,
      "automatic_tax[enabled]": "true",
      // Charge in USD only, so the subtotal is always one of AI_PACKS.
      "adaptive_pricing[enabled]": "false",
      billing_address_collection: "required",
      success_url: "https://whimbrelapp.com/ai/thanks/",
      cancel_url: "https://whimbrelapp.com/ai/cancelled/",
    };
    if (account.stripeCustomerId) {
      params.customer = account.stripeCustomerId;
      params["customer_update[address]"] = "auto";
    } else {
      params.customer_email = account.email;
    }
    const res = await stripeRequest(env.STRIPE_SECRET_KEY!, "POST", "checkout/sessions", params, fetcher);
    if (!res.ok || typeof res.body?.url !== "string") return billingFailed();
    return Response.json({ url: res.body.url });
  } catch (err) {
    return backendError("handleAiCheckout", err);
  }
}

/** The caller's AI credit balance (prepaid) and the size of their newest
 * purchase, both in micro-dollars, plus the Plus allowance left (0 once
 * expired), its expiry (null unless some allowance is left, so a client never
 * shows a stale date after a zero) and the paid tier (null unless on a paid plan). */
export async function handleAiBalance(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
): Promise<Response> {
  const body = await readBody(request);
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const auth = await billingAccount(body, env, db, now);
    if (auth instanceof Response) return auth;
    // Its own bucket: the app polls this, and polling must never block checkout.
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `ai-balance:${auth.googleSub}`, 120, 60 * 60))) return rateLimited();
    const id = auth.account.id;
    const allowance = allowanceView(auth.account, now);
    return Response.json({
      balance_micros: await aiBalance(db, id),
      last_purchase_micros: await lastPurchaseMicros(db, id),
      allowance_micros: allowance.allowanceMicros,
      allowance_expires_ms: allowance.allowanceMicros > 0 ? allowance.allowanceExpiresMs : null,
      plan_tier: paidTier(auth.account, now),
    });
  } catch (err) {
    return backendError("handleAiBalance", err);
  }
}

/** The models Whimbrel AI offers (`offeredAiModels`), newest first, for the
 * app's model picker. Same body and sign-in as the balance, with its own
 * rate-limit bucket. */
export async function handleAiModels(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  fetcher: typeof fetch = fetch,
): Promise<Response> {
  const body = await readBody(request);
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const auth = await billingAccount(body, env, db, now);
    if (auth instanceof Response) return auth;
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `ai-models:${auth.googleSub}`, 60, 60 * 60))) return rateLimited();
    return Response.json({ models: await offeredAiModels(env, fetcher) });
  } catch (err) {
    return backendError("handleAiModels", err);
  }
}

/** Opens the Stripe customer portal for an account that has paid before. */
export async function handleBillingPortal(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  fetcher: typeof fetch = fetch,
): Promise<Response> {
  const body = await readBody(request);
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  if (!billingConfigured(env)) return billingUnavailable();
  try {
    const auth = await billingAccount(body, env, db, Date.now());
    if (auth instanceof Response) return auth;
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `billing:${auth.googleSub}`, 20, 60 * 60))) return rateLimited();
    const customer = auth.account.stripeCustomerId;
    if (!customer) return Response.json({ error: "no_subscription" }, { status: 409 });
    const params: Record<string, string> = { customer, return_url: "https://whimbrelapp.com/cloud/thanks/" };
    if (env.STRIPE_PORTAL_CONFIGURATION) params.configuration = env.STRIPE_PORTAL_CONFIGURATION;
    const res = await stripeRequest(env.STRIPE_SECRET_KEY!, "POST", "billing_portal/sessions", params, fetcher);
    if (!res.ok || typeof res.body?.url !== "string") return billingFailed();
    return Response.json({ url: res.body.url });
  } catch (err) {
    return backendError("handleBillingPortal", err);
  }
}

/** The Stripe account is shared with another product: a subscription is ours
 * to act on when it is on one of Whimbrel's four prices (Cloud and Plus,
 * monthly and yearly), or when its
 * `metadata.account_id` names `accountId`, a Whimbrel account that exists (so a
 * renewal on a retired price still lands). Pass null when no account matched. */
function isWhimbrelSubscription(sub: any, env: Env, accountId: string | null): boolean {
  if (accountId !== null && sub?.metadata?.account_id === accountId) return true;
  const items: any[] = Array.isArray(sub?.items?.data) ? sub.items.data : [];
  return items.some((i) => {
    const price = i?.price?.id;
    return typeof price === "string" && (price === env.STRIPE_PRICE_MONTHLY || price === env.STRIPE_PRICE_YEARLY || plusPriceIds(env).includes(price));
  });
}

/** Not an error to the caller: Stripe retries any non-2xx for three days. */
const stripeRetryLater = () => Response.json({ error: "stripe_unavailable" }, { status: 500 });

/** Emails the alert address so Mike can refund a duplicate by hand. When no
 * email goes out, the log carries everything the refund needs (ids only,
 * never the person's email address). */
async function alertDuplicateSubscription(env: Env, accountId: string, kept: string, cancelled: string, customer: unknown, fetcher: typeof fetch) {
  console.error("billing: duplicate subscription cancelled", cancelled, "kept", kept);
  const sent =
    !!env.RESEND_API_KEY &&
    (await sendEmail(
    env.RESEND_API_KEY,
    {
      from: EMAIL_FROM,
      to: EMAIL_REPLY_TO,
      subject: "Refund a duplicate Whimbrel Cloud subscription",
      text:
        `Account ${accountId} started a second Whimbrel Cloud subscription while one was live. ` +
        `${cancelled} was cancelled at once; ${kept} is kept. ` +
        `Refund what ${cancelled} charged by hand in Stripe (customer ${typeof customer === "string" ? customer : "unknown"}).`,
    },
    fetcher,
  ));
  if (!sent) console.error("billing: duplicate alert not sent", "account", accountId, "cancelled", cancelled, "kept", kept, "customer", customer);
}

/** Emails the alert address after cancelling a subscription whose account
 * is deleted or being deleted (a Checkout completed late, say). Ids only. */
async function alertDeletedAccountSubscription(env: Env, accountId: string, subscriptionId: string, customer: unknown, fetcher: typeof fetch) {
  console.error("billing: deleted account's subscription cancelled", subscriptionId);
  const sent =
    !!env.RESEND_API_KEY &&
    (await sendEmail(
    env.RESEND_API_KEY,
    {
      from: EMAIL_FROM,
      to: EMAIL_REPLY_TO,
      subject: "Refund a Whimbrel Cloud subscription for a deleted account",
      text:
        `Subscription ${subscriptionId} was cancelled because the account was deleted (account ${accountId}). ` +
        `No refund was issued: refund by hand in Stripe what it charged (customer ${typeof customer === "string" ? customer : "unknown"}).`,
    },
    fetcher,
  ));
  if (!sent) console.error("billing: deleted account alert not sent", "account", accountId, "subscription", subscriptionId, "customer", customer);
}

/** Stripe amounts are cents; credit is micro-dollars. */
const MICROS_PER_CENT = 10_000;

/** Emails the alert address when a paid AI credit session could not be
 * credited (missing or deleting account, or an unusable payload), so Mike
 * can refund it by hand. Ids and the amount only. Returns true once the
 * email is sent; anything else asks Stripe to redeliver the event, so the
 * alert is tried again rather than lost. */
async function alertUncreditedAiPurchase(env: Env, session: any, accountId: unknown, reason: string, fetcher: typeof fetch): Promise<Response | null> {
  const cents = session?.amount_total;
  const currency = typeof session?.currency === "string" ? session.currency.toUpperCase() : "unknown currency";
  const amount = typeof cents === "number" ? `${(cents / 100).toFixed(2)} ${currency}` : "an unknown amount";
  console.error("ai credit: paid session not credited", session?.id, "account", accountId, reason);
  const sent =
    !!env.RESEND_API_KEY &&
    (await sendEmail(
      env.RESEND_API_KEY,
      {
        from: EMAIL_FROM,
        to: EMAIL_REPLY_TO,
        subject: "Refund a Whimbrel AI credit purchase that was not credited",
        text:
          `Checkout session ${session?.id ?? "unknown"} paid ${amount} for AI credit but was not credited (${reason}, account ${String(accountId)}). ` +
          `Refund it by hand in Stripe (payment ${typeof session?.payment_intent === "string" ? session.payment_intent : "unknown"}).`,
      },
      fetcher,
    ));
  if (sent) return null;
  console.error("ai credit: uncredited alert not sent", "session", session?.id, "account", accountId);
  return stripeRetryLater();
}

/** Credits a paid AI credit Checkout Session: its pre-tax subtotal (ruling
 * R2), once per PaymentIntent (ruling R6: the refund path finds the purchase
 * by it). Only what was sold is credited: USD, a subtotal that is exactly one
 * pack, no discount. A paid session that cannot be credited is alerted and
 * skipped; Stripe is not asked to retry what can never succeed, only an
 * alert that failed to send. Returns a Response only when Stripe must
 * retry. */
async function creditAiSession(env: Env, db: SqlExecutor, session: any, now: number, fetcher: typeof fetch): Promise<Response | null> {
  if (session?.payment_status !== "paid") {
    console.log("ai credit: session not paid", session?.id, session?.payment_status);
    return null;
  }
  const accountId = session.metadata?.account_id;
  const account = typeof accountId === "string" ? await findAccountById(db, accountId) : null;
  if (!account || account.deletingSinceUnixMs != null) {
    return alertUncreditedAiPurchase(env, session, accountId, account ? "account being deleted" : "account missing", fetcher);
  }
  const cents = session.amount_subtotal;
  const pi = session.payment_intent;
  const discount = session.total_details?.amount_discount;
  if (session.currency !== "usd" || !Object.values(AI_PACKS).includes(cents) || (discount != null && discount !== 0)) {
    return alertUncreditedAiPurchase(env, session, accountId, "not a USD pack at full price", fetcher);
  }
  if (typeof pi !== "string") {
    return alertUncreditedAiPurchase(env, session, accountId, "no payment intent", fetcher);
  }
  if (await creditPurchase(db, account.id, cents * MICROS_PER_CENT, pi, now)) return null;
  // Not credited: a repeat of a purchase already credited, or the account
  // was deleted (or claimed for deletion) after it was read above.
  if (await purchaseByStripeRef(db, pi)) return null;
  return alertUncreditedAiPurchase(env, session, accountId, "account deleted before the credit landed", fetcher);
}

/** Handles `charge.refunded`. The purchase is found by the charge's
 * PaymentIntent. Each refund on the charge is applied once, keyed on the
 * refund id (ruling R4), and removes its pre-tax share of what was credited:
 * round(refund / charge amount x credited) (ruling R6). Failed or cancelled
 * refunds are skipped. Returns a Response only when Stripe must retry. */
async function refundAiCharge(db: SqlExecutor, key: string, charge: any, now: number, fetcher: typeof fetch): Promise<Response | null> {
  const piField = charge?.payment_intent;
  const pi = typeof piField === "string" ? piField : piField?.id;
  const purchase = typeof pi === "string" ? await purchaseByStripeRef(db, pi) : null;
  if (!purchase) {
    // Another product's charge is recorded and ignored. An AI credit charge
    // with no purchase row may be a refund Stripe sent before the purchase
    // event: retry (event not recorded) until the purchase lands.
    let meta = charge?.metadata;
    if (meta?.kind !== "ai_credit" && typeof piField === "string") {
      const res = await stripeRequest(key, "GET", `payment_intents/${encodeURIComponent(piField)}`, {}, fetcher);
      if (!res.ok) return stripeRetryLater();
      meta = res.body?.metadata;
    } else if (meta?.kind !== "ai_credit") {
      meta = piField?.metadata;
    }
    if (meta?.kind !== "ai_credit") return null;
    console.error("ai credit: refund with no purchase row yet", charge?.id, "payment", pi);
    return stripeRetryLater();
  }
  const chargeCents = charge?.amount;
  if (!Number.isSafeInteger(chargeCents) || chargeCents <= 0) {
    console.error("ai credit: refunded charge without a whole amount", charge?.id);
    return null;
  }
  // Recent API versions leave `refunds` off the Charge: list them instead.
  let refunds: any[];
  if (Array.isArray(charge?.refunds?.data) && charge.refunds.has_more !== true) {
    refunds = charge.refunds.data;
  } else {
    if (typeof charge?.id !== "string") return null;
    const res = await stripeRequest(key, "GET", "refunds", { charge: charge.id, limit: "100" }, fetcher);
    if (!res.ok || !Array.isArray(res.body?.data)) return stripeRetryLater();
    refunds = res.body.data;
  }
  for (const r of refunds) {
    if (typeof r?.id !== "string" || r.status === "failed" || r.status === "canceled") continue;
    if (!Number.isSafeInteger(r.amount) || r.amount < 0) {
      console.error("ai credit: refund without a whole amount", r.id);
      continue;
    }
    const micros = Math.round((r.amount / chargeCents) * purchase.micros);
    await refundPurchase(db, purchase.accountId, micros, r.id, now);
  }
  return null;
}

/** Grants the Plus allowance for a paid `invoice.paid` payload of the kept
 * Plus subscription. Only `subscription_create` and `subscription_cycle`
 * grant (`subscription_update` grants nothing in v1), and only with a whole
 * amount paid of 0 or more: a $0 invoice (a promotion code, or a renewal
 * paid from the customer's credit balance) grants when the invoice subtotal
 * and its Plus line are positive; a free trial's $0 line grants nothing.
 * The invoice id is the grant key, so a redelivered event grants once; the
 * expiry is the Plus line's period end; the row records `subId`. A paid
 * grant that does not refill the allowance (the expiry guard refused it, or
 * the invoice was refunded before it was paid) is logged, by ids only, so a
 * refused refill is never silent. Errors throw, so the webhook answers a
 * retryable error and does not record the event.
 *
 * When the payload's first page of lines has no Plus line and Stripe says
 * there are more (`lines.has_more`), the invoice's lines are read once
 * (GET invoices/{id}/lines, up to 100); still none is the "no readable Plus
 * line" case (retry). */
async function grantForInvoice(
  db: SqlExecutor,
  accountId: string,
  subId: string,
  invoice: any,
  sub: any,
  interval: "month" | "year" | null,
  plusPrices: string[],
  now: number,
  stripeKey: string,
  fetcher: typeof fetch,
): Promise<Response | null> {
  const reason = invoice?.billing_reason;
  if (reason !== "subscription_create" && reason !== "subscription_cycle") return null;
  // Only a whole, non-negative amount paid can grant. A $0 paid invoice (a
  // promotion code or the customer's credit balance covered it) grants only
  // when its Plus line is positive before the discount (checked below).
  const amountPaid = invoice?.amount_paid;
  if (!Number.isSafeInteger(amountPaid) || amountPaid < 0) {
    console.log("billing: plus invoice paid with no usable amount, no grant", invoice?.id);
    return null;
  }
  const zeroPaid = amountPaid === 0;
  // A $0 invoice with nothing priced on it (a free trial, an invoice of other
  // lines) is not a month of Plus.
  if (zeroPaid && !(Number.isSafeInteger(invoice?.subtotal) && invoice.subtotal > 0)) {
    console.log("billing: plus invoice paid with no amount, no grant", invoice?.id);
    return null;
  }
  if (typeof invoice?.id !== "string") return null;
  let period = plusLinePeriod(invoice, sub, plusPrices);
  if (period === null && invoice?.lines?.has_more === true) {
    const res = await stripeRequest(stripeKey, "GET", `invoices/${encodeURIComponent(invoice.id)}/lines`, { limit: "100" }, fetcher);
    if (!res.ok || !Array.isArray(res.body?.data)) return stripeRetryLater();
    period = plusLinePeriod({ lines: { data: res.body.data } }, sub, plusPrices);
  }
  if (period === "invalid") {
    // The Plus line's period is not a range. The paid invoice's lines never
    // change, so a retry would fail the same way for 3 days: log, no grant.
    console.error("billing: paid plus invoice line period is not a range, no grant", invoice.id);
    return null;
  }
  if (zeroPaid && period !== null && !(period.amountCents !== null && period.amountCents > 0)) {
    // The $0 invoice's Plus line is itself $0 (a trial): the subtotal was something else.
    console.log("billing: plus invoice paid with no amount, no grant", invoice.id);
    return null;
  }
  if (period === null) {
    // A paid Plus invoice we cannot read a period from: retry (Stripe
    // reports the failing endpoint) rather than drop a paid allowance.
    console.error("billing: paid plus invoice without a plus line period", invoice.id);
    return stripeRetryLater();
  }
  // A yearly line grants the month it is paid in: month 1 normally, a later
  // month when paid late (the cron grants the months after it, keyed on this
  // invoice). A monthly line keeps its own period end: Stripe anchors it on
  // the billing day, so after a short month it can end later than start + 1
  // month.
  let periodEndUnixMs = period.endMs;
  if (interval === "year") {
    const month = yearlyMonthAt(period.startMs, period.endMs, now);
    periodEndUnixMs = month ? month.endMs : period.endMs;
    if (month && month.n > 1) console.log("billing: yearly plus invoice paid late, granting month", month.n, invoice.id);
  }
  // grantAllowance refuses an ended period. A late invoice.paid can be
  // legitimate, so this is logged, not retried.
  if (periodEndUnixMs <= now) console.error("billing: paid plus invoice for a period already ended, no grant", invoice.id);
  const result = await writeGrant(
    db,
    { accountId, grantKey: invoice.id, micros: await readAllowanceSetting(db), periodEndUnixMs, lineStartUnixMs: period.startMs, lineEndUnixMs: period.endMs, subscriptionId: subId },
    now,
  );
  if (result.written && !result.refilled) {
    console.error("billing: paid plus invoice grant refused by the expiry guard, allowance not refilled", invoice.id, subId, accountId);
  } else if (!result.written && periodEndUnixMs > now) {
    // A repeat key: a redelivery (nothing to say) or a refund tombstone.
    const prior = await db.execute("SELECT micros FROM ai_allowance_grant WHERE grant_key = ?", [invoice.id]);
    if (prior.length > 0 && Number(prior[0].micros) === 0) console.error("billing: paid plus invoice was refunded before it was paid, no grant", invoice.id, subId, accountId);
  }
  return null;
}

/** A refunded charge of a Plus invoice zeroes the unspent allowance of the
 * account on that subscription (Mike's ruling); only a full refund does, a
 * partial one changes nothing. A prepaid AI credit charge
 * is refundAiCharge's alone and never touches the allowance; a refund of a
 * subscription the account is not on (a cancelled duplicate) or of another
 * product's invoice is ignored. Stripe failures ask for a retry.
 *
 * Only a refund of the invoice behind the CURRENT window zeroes: one of its
 * grant rows (the invoice id, or "<invoice id>:m<n>" for a yearly invoice's
 * months) has a line end later than now (its period end when the row has no
 * line bounds). A refund of an older invoice whose line has ended zeroes
 * nothing and writes no marker (logged). A refund of an invoice with no
 * grant row yet zeroes and writes a tombstone under the invoice id, so its
 * invoice.paid, when it comes, grants nothing, unless the invoice's own Plus
 * line (as Stripe returns it) has already ended: an older invoice that never
 * granted (paid after its line ended) is treated like any ended line. */
async function zeroRefundedPlusInvoice(env: Env, db: SqlExecutor, charge: any, now: number, fetcher: typeof fetch): Promise<Response | null> {
  if (charge?.metadata?.kind === "ai_credit") return null;
  const piField = charge?.payment_intent;
  const pi = typeof piField === "string" ? piField : piField?.id;
  if (piField?.metadata?.kind === "ai_credit") return null;
  if (typeof pi === "string" && (await purchaseByStripeRef(db, pi))) return null;
  if (!Number.isSafeInteger(charge?.amount) || charge.amount <= 0 || charge.amount_refunded !== charge.amount) return null;
  const key = env.STRIPE_SECRET_KEY!;
  // Older API versions put the invoice on the Charge; newer ones find it
  // through Stripe's "List all payments for an invoice", filtered by the
  // PaymentIntent.
  let invoiceId: unknown = typeof charge?.invoice === "string" ? charge.invoice : charge?.invoice?.id;
  if (typeof invoiceId !== "string") {
    if (typeof pi !== "string") return null;
    const res = await stripeRequest(key, "GET", "invoice_payments", { "payment[type]": "payment_intent", "payment[payment_intent]": pi, limit: "1" }, fetcher);
    if (!res.ok) return stripeRetryLater();
    const inv = res.body?.data?.[0]?.invoice;
    invoiceId = typeof inv === "string" ? inv : inv?.id;
    if (typeof invoiceId !== "string") return null;
  }
  const inv = await stripeRequest(key, "GET", `invoices/${encodeURIComponent(invoiceId as string)}`, {}, fetcher);
  if (!inv.ok) return stripeRetryLater();
  const subField = inv.body?.parent?.subscription_details?.subscription ?? inv.body?.subscription;
  const subId = typeof subField === "string" ? subField : subField?.id;
  if (typeof subId !== "string") return null;
  const res = await stripeRequest(key, "GET", `subscriptions/${encodeURIComponent(subId)}`, {}, fetcher);
  if (!res.ok) return stripeRetryLater();
  const sub = res.body;
  const metaId = sub?.metadata?.account_id;
  const account = typeof metaId === "string" ? await findAccountById(db, metaId) : null;
  if (!isWhimbrelSubscription(sub, env, account?.id ?? null) || !isPlusSubscription(sub, plusPriceIds(env))) return null;
  if (!account || account.deletingSinceUnixMs != null || account.stripeSubscriptionId !== subId) {
    console.log("billing: plus refund not zeroed", subId);
    return null;
  }
  const invId = invoiceId as string;
  const rows = await db.execute(
    "SELECT micros, period_end_unix_ms, line_end_unix_ms FROM ai_allowance_grant WHERE account_id = ? AND (grant_key = ? OR substr(grant_key, 1, ?) = ?)",
    [account.id, invId, invId.length + 2, `${invId}:m`],
  );
  if (rows.length === 0) {
    // No grant row: an invoice not granted yet (zero and tombstone it), or
    // an older one that never granted (paid after its line ended), which,
    // like any refund of an ended line, changes nothing.
    const line = plusLinePeriod(inv.body, sub, plusPriceIds(env));
    if (line !== null && line !== "invalid" && line.endMs <= now) {
      console.log("billing: plus refund of an invoice not behind the current window, allowance kept", invId, subId);
      return null;
    }
    await zeroAllowance(db, account.id, now, { subscriptionId: subId, mode: "refund", tombstoneKey: invId });
    return null;
  }
  const current = rows.some((r) => Number(r.micros) > 0 && Number(r.line_end_unix_ms ?? r.period_end_unix_ms) > now);
  if (!current) {
    console.log("billing: plus refund of an invoice not behind the current window, allowance kept", invId, subId);
    return null;
  }
  await zeroAllowance(db, account.id, now, { subscriptionId: subId, mode: "refund" });
  return null;
}

/** Stripe's webhook. Verified on the raw body; each event id is handled
 * once. The plan comes from a fresh read of the subscription, never the
 * event payload, because Stripe does not order its events. Stripe failures
 * return 500 (event not recorded) so Stripe retries; events for unknown or
 * deleting accounts write nothing, but a live Cloud subscription of theirs is
 * cancelled and alerted. */
export async function handleBillingWebhook(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  fetcher: typeof fetch = fetch,
  now: number = Date.now(),
): Promise<Response> {
  if (!billingConfigured(env)) return billingUnavailable();
  const raw = await request.text();
  if (!(await verifyStripeSignature(raw, request.headers.get("stripe-signature"), env.STRIPE_WEBHOOK_SECRET!, now))) {
    console.log("billing webhook: bad signature");
    return Response.json({ error: "bad_signature" }, { status: 400 });
  }
  let event: any;
  try {
    event = JSON.parse(raw);
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  if (typeof event?.id !== "string") return Response.json({ error: "invalid JSON body" }, { status: 400 });
  const received = async () => {
    await recordStripeEvent(db, event.id, now);
    return Response.json({ received: true });
  };
  try {
    if (await stripeEventSeen(db, event.id)) return Response.json({ received: true });
    // Whimbrel AI credit: a one-time payment, never a subscription.
    const aiSessionEvent = event.type === "checkout.session.completed" || event.type === "checkout.session.async_payment_succeeded";
    if (aiSessionEvent && event.data?.object?.mode === "payment") {
      const retry = isAiCreditEvent(event) ? await creditAiSession(env, db, event.data.object, now, fetcher) : null;
      return retry ?? (await received());
    }
    if (event.type === "charge.refunded") {
      const charge = event.data?.object;
      const retry = (await refundAiCharge(db, env.STRIPE_SECRET_KEY!, charge, now, fetcher)) ?? (await zeroRefundedPlusInvoice(env, db, charge, now, fetcher));
      return retry ?? (await received());
    }
    const subId = subscriptionIdOf(event);
    if (typeof subId !== "string") return await received();
    const key = env.STRIPE_SECRET_KEY!;
    const res = await stripeRequest(key, "GET", `subscriptions/${encodeURIComponent(subId)}`, {}, fetcher);
    // A 404 too: it means a wrong or test/live-mismatched key, so recording
    // the event would drop a paid checkout; Stripe retries for days.
    if (!res.ok) return stripeRetryLater();
    const sub = res.body;
    const obj = event.data?.object;
    const metaId = sub?.metadata?.account_id;
    const accountId = typeof metaId === "string" ? metaId : obj?.client_reference_id;
    const account = typeof accountId === "string" ? await findAccountById(db, accountId) : null;
    // Another product's subscription, invoice or checkout: acknowledge, touch nothing.
    if (!isWhimbrelSubscription(sub, env, account?.id ?? null)) {
      console.log("billing: ignored subscription", sub?.id, sub?.status);
      return await received();
    }
    const plusPrices = plusPriceIds(env);
    let state = planFromSubscription(sub, now, plusPrices);
    if (event.type === "invoice.paid" && isPlusSubscription(sub, plusPrices)) {
      // Paid Plus invoices that cannot grant, made visible in the logs.
      if (state === null) console.log("billing: paid plus invoice, subscription status gives no plan, no grant", sub?.id, sub?.status);
      if (typeof metaId !== "string") console.log("billing: paid plus invoice, subscription has no account_id metadata, no grant", sub?.id);
    }
    if (!account || account.deletingSinceUnixMs != null) {
      // A Checkout completed (or renewed) after the account was deleted would
      // charge forever: cancel it (no proration, no refund) and alert. The
      // account's own stored subscription is left to deleteAccount.
      if (typeof metaId === "string" && state?.plan === "cloud" && account?.stripeSubscriptionId !== subId) {
        const del = await stripeRequest(key, "DELETE", `subscriptions/${encodeURIComponent(subId)}`, {}, fetcher);
        if (!del.ok && del.status !== 404) {
          console.error("billing: deleted account cancel failed", del.status, subId);
          return stripeRetryLater();
        }
        await alertDeletedAccountSubscription(env, metaId, subId, sub?.customer, fetcher);
      }
      return await received();
    }
    let applyId = subId;
    let keptSub = sub;
    const stored = account.stripeSubscriptionId;
    // ponytail: read-then-cancel, so two concurrent first events for two new
    // subscriptions can both miss each other; Mike's refund-by-hand covers it.
    if (state?.plan === "cloud" && stored && stored !== subId) {
      const other = await stripeRequest(key, "GET", `subscriptions/${encodeURIComponent(stored)}`, {}, fetcher);
      if (!other.ok && other.status !== 404) return stripeRetryLater();
      // Only two Whimbrel subscriptions on one account are a duplicate.
      const otherState = other.ok && isWhimbrelSubscription(other.body, env, account.id) ? planFromSubscription(other.body, now, plusPrices) : null;
      if (otherState?.plan === "cloud") {
        // Two live subscriptions: keep the older, cancel the newer (no proration, no refund).
        const storedIsOlder = (other.body?.created ?? 0) <= (sub?.created ?? 0);
        const [kept, cancelled] = storedIsOlder ? [stored, subId] : [subId, stored];
        const del = await stripeRequest(key, "DELETE", `subscriptions/${encodeURIComponent(cancelled)}`, {}, fetcher);
        if (!del.ok && del.status !== 404) {
          console.error("billing: duplicate cancel failed", del.status, "cancelling", cancelled, "kept", kept);
          return stripeRetryLater();
        }
        await alertDuplicateSubscription(env, account.id, kept, cancelled, storedIsOlder ? sub?.customer : other.body?.customer, fetcher);
        applyId = kept;
        if (storedIsOlder) {
          state = otherState;
          keptSub = other.body;
        }
      }
    }
    // The customer comes from the kept subscription, so Manage never opens
    // a cancelled duplicate's portal.
    const applied = state !== null && (await applyPlan(db, account.id, applyId, state));
    if (applied && state!.plan === "cloud") {
      const customer = keptSub?.customer;
      if (typeof customer === "string" && customer !== account.stripeCustomerId) await setStripeCustomer(db, account.id, customer);
      // The monthly allowance: only a paid first or renewal invoice of the
      // kept Plus subscription grants (a duplicate being cancelled never does).
      if (event.type === "invoice.paid" && applyId === subId && state!.tier === "plus") {
        const retry = await grantForInvoice(db, account.id, subId, obj, keptSub, state!.interval, plusPrices, now, key, fetcher);
        if (retry) return retry;
      }
    }
    // An ended Plus subscription (cancelled now, unpaid, expired, paused)
    // takes its unspent allowance with it. applyPlan only ends the
    // subscription the account is on, so a stale event zeroes nothing.
    // "cancel" mode: the expiry becomes now + 1, so a new subscription
    // bought straight after always gets its first month.
    if (applied && state!.plan === "free" && (account.planTier === "plus" || isPlusSubscription(keptSub, plusPrices))) {
      await zeroAllowance(db, account.id, now, { subscriptionId: applyId, mode: "cancel" });
    }
    return await received();
  } catch (err) {
    return backendError("handleBillingWebhook", err);
  }
}

interface ResetAccountRequestBody extends AuthenticatedApprovedDeviceRequestBody {
  confirm?: unknown;
}

const RESET_QUIET_MS = 7 * 24 * 60 * 60 * 1000;

/** The fresh start, when nothing that holds the group key is left to
 * approve a swap. Only a pending swap device on a computer may call it (a
 * phone can't make a group key, so a phone reset would lock the account),
 * and only when no other approved device has been seen for 7 days, so a
 * stolen Google session can't use swap + reset to take over a live account.
 *
 * The device is claimed atomically by moving it to "resetting", so
 * concurrent resets can't make two databases. While resetting it is treated
 * like a pending device: auth mints no token, so nothing can write to the old
 * database through it. It becomes approved only after the account has
 * switched to the new database. Any failure hands the claim back (unless the
 * device was revoked meanwhile) so the client can retry.
 *
 * The old database is not deleted here: its tokens are rotated, it is
 * recorded in `retired_database` for the cron to delete after 30 days, and
 * the account is flagged for a reset notice email. */
export async function handleResetAccount(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
): Promise<Response> {
  let body: ResetAccountRequestBody;
  try {
    body = (await request.json()) as ResetAccountRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  if (body.confirm !== true) {
    return Response.json({ error: "reset_confirm_required" }, { status: 400 });
  }

  try {
    const authResult = await authenticateApprovedDevice(body, env, db, true);
    if (authResult instanceof Response) return authResult;
    const { account, device, phone } = authResult;
    if (device.status !== "pending" || !device.replacesDeviceId) {
      return Response.json({ error: "device not approved" }, { status: 403 });
    }
    if (phone || kindOf(device.platform) !== "computer") {
      return Response.json({ error: "reset_requires_computer" }, { status: 403 });
    }
    const now = Date.now();
    const active = await recentlySeenApprovedDevices(db, account.id, device.id, now - RESET_QUIET_MS);
    if (active.length > 0) {
      return Response.json({ error: "other_device_active", devices: active }, { status: 403 });
    }
    if (!(await claimSwapForReset(db, device.id))) {
      return Response.json({ error: "reset_in_progress" }, { status: 409 });
    }

    const dbConfig = {
      platformApiToken: env.TURSO_PLATFORM_API_TOKEN,
      organizationSlug: env.TURSO_ORG_SLUG,
      group: env.TURSO_DB_GROUP,
    };
    let created: { name: string; url: string } | undefined;
    let oldRetired = false;
    let switched = false;
    try {
      // The revokes release the other computers' relay labels. The reset computer does not take one over.
      for (const other of await listDevicesForAccount(db, account.id)) {
        if (other.id !== device.id && other.status !== "revoked") await revokeDevice(db, other.id, now);
      }
      created = await createAccountDatabase(dbConfig, `kestrel-sync-${crypto.randomUUID()}`);
      // No token issued before now can write to the copy being retired.
      await rotateAllTokens({ ...dbConfig, databaseName: account.dataDbName });
      // Recorded before the switch, so it is never lost if a later step fails.
      await retireDatabase(db, account.id, account.dataDbName, now);
      oldRetired = true;
      // Fenced: if a deletion claimed the account meanwhile, abort through the
      // failure path below (the new database is retired, the device unclaimed).
      if (!(await setAccountDatabase(db, account.id, created.name, created.url, now))) throw new AccountDeletingError();
      switched = true;
      // The old group key is gone for good, so the old hosted backups (sealed under it) and the recovery
      // blob that wraps it are retired: hidden now, purged after 30 days. A failure here is a failed
      // reset (the device is unclaimed and the client retries; this step is idempotent).
      await bk.retireAccountBackups(db, account.id, now);
      if (!(await finishReset(db, device.id))) {
        // Revoked while the reset ran: the account is reset, but this device gets nothing.
        return Response.json({ error: "device revoked" }, { status: 403 });
      }
    } catch (err) {
      try {
        if (!switched) {
          // A database made but never switched to is retired, not leaked;
          // the old one is still live, so it must not stay queued for deletion.
          if (created) await retireDatabase(db, account.id, created.name, now);
          if (oldRetired) await unretireDatabase(db, account.id, account.dataDbName, now);
        }
      } finally {
        // Back to pending so the client can retry (a retry after the switch
        // just makes and switches to another empty database).
        await unclaimSwapForReset(db, device.id);
      }
      throw err;
    }

    const tursoToken = await mintDeviceToken(
      {
        platformApiToken: env.TURSO_PLATFORM_API_TOKEN,
        organizationSlug: env.TURSO_ORG_SLUG,
        databaseName: created.name,
      },
      DEVICE_TOKEN_EXPIRATION,
    );
    return Response.json({ status: "approved", tursoToken, tursoDatabaseUrl: created.url, wrappedGroupKey: null });
  } catch (err) {
    return backendError("handleResetAccount", err);
  }
}

/** Self-serve deletion from an approved device: the data database (and any
 * retired ones), then every registry row for the account. Same confirm flag
 * and error code as the reset. */
export async function handleDeleteAccount(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  fetcher: typeof fetch = fetch,
): Promise<Response> {
  let body: ResetAccountRequestBody;
  try {
    body = (await request.json()) as ResetAccountRequestBody;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  if (body.confirm !== true) {
    return Response.json({ error: "reset_confirm_required" }, { status: 400 });
  }

  try {
    const authResult = await authenticateApprovedDevice(body, env, db);
    if (authResult instanceof Response) return authResult;
    // The claim shuts every other route out before anything is deleted.
    if (!(await claimForDeletion(db, authResult.account.id, Date.now()))) return accountDeleting();
    // A failure to record must not stop the deletion the user asked for.
    await recordDeletedDevices(db, authResult.account.id, body.devicePublicKey as string, Date.now()).catch((err) =>
      console.error("handleDeleteAccount: recording devices failed", err),
    );
    await deleteAccount(db, env, authResult.account, fetcher);
    return Response.json({ status: "deleted" });
  } catch (err) {
    return backendError("handleDeleteAccount", err);
  }
}

// ---------------------------------------------------------------------------------------------
// Hosted backups and account recovery (docs/superpowers/specs/2026-11-29-backups-restore-design.md).
// The logic is in ./backup; these are the routes. Google-token routes take the usual body; the chunk and
// manifest routes take the bearer session `begin` minted. The server only ever sees ciphertext.

const backupsUnavailable = () => Response.json({ error: "backups_unavailable" }, { status: 503 });
const sessionInvalid = () => Response.json({ error: "session_invalid" }, { status: 401 });

/** Why an account has no (or only restore) access, in a word the app can switch on, plus plain words. */
async function backupReason(db: SqlExecutor, account: AccountRecord, access: bk.BackupAccess): Promise<{ reason: string; message: string } | null> {
  if (access === "full") return null;
  if (access === "restore_only") return { reason: "plan_ended", message: "Your plan ended. You can still restore or download your backups until they expire." };
  if (account.planUntilUnixMs == null) return { reason: "free_plan", message: "Hosted backups are included in Plus." };
  // "Deleted" only once the nightly job has done it.
  const fate = (await bk.backupsRemoved(db, account.id)) ? "were deleted" : "are scheduled for deletion";
  return { reason: "plan_ended", message: `Your plan ended more than 30 days ago, so your hosted backups ${fate}.` };
}

/** The Google-token gate for the backup routes: an approved device that is not the headless runner. A
 * revoked device never gets here (authenticateApprovedDevice refuses it). `computerOnly` also refuses a
 * phone (phones are not backup sources, spec section 16). */
async function backupCaller(
  body: AuthenticatedApprovedDeviceRequestBody,
  env: Env,
  db: SqlExecutor,
  now: number,
  opts: { computerOnly?: boolean; requireRollout?: boolean } = {},
): Promise<{ account: AccountRecord; device: DeviceRecord; access: bk.BackupAccess; rolledOut: boolean; removedAt: number | null } | Response> {
  const auth = await authenticateApprovedDevice(body, env, db);
  if (auth instanceof Response) return auth;
  const { account, device, phone } = auth;
  if (device.platform === "cloud") return Response.json({ error: "backups_not_for_runner" }, { status: 403 });
  if (opts.computerOnly && (phone || kindOf(device.platform) !== "computer")) {
    return Response.json({ error: "backups_computer_only" }, { status: 403 });
  }
  const rolledOut = bk.backupRolledOut(env, account.email);
  if (opts.requireRollout && !rolledOut) {
    return Response.json({ error: "backups_not_available", reason: "not_rolled_out" }, { status: 403 });
  }
  const removedAt = await bk.removedFromListAt(db, account.id, now);
  return { account, device, access: bk.backupAccessFor(env, account, now, bk.BACKUP_LIMITS, removedAt), rolledOut, removedAt };
}

/** What the app shows on its Backups card. The app decides nothing from the plan: it renders this. */
export async function handleBackupStatus(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  const body = await readBody(request);
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const caller = await backupCaller(body, env, db, now);
    if (caller instanceof Response) return caller;
    const { account, access, rolledOut, removedAt } = caller;
    const row = await bk.getBackupAccount(db, account.id);
    const why = !rolledOut ? { reason: "not_rolled_out", message: "Hosted backups are not available on your account yet." } : await backupReason(db, account, access);
    const stored = row?.bytesStored ?? 0;
    const devices = await bk.seriesDevices(db, account.id);
    return Response.json({
      available: env.BACKUPS !== undefined,
      eligible: rolledOut && access === "full" && env.BACKUPS !== undefined,
      access: rolledOut ? access : "none",
      reason: why?.reason ?? null,
      message: why?.message ?? null,
      account_id: account.id,
      last_backup_at: row?.lastBackupAtUnixMs ?? null,
      bytes_stored: stored,
      retired_bytes: await bk.retiredBytes(db, account.id),
      soft_cap_bytes: limits.softCapBytes,
      hard_cap_bytes: limits.hardCapBytes,
      soft_cap_reached: stored >= limits.softCapBytes,
      hard_cap_reached: stored >= limits.hardCapBytes,
      series: await bk.seriesCount(db, account.id),
      series_devices: devices,
      last_backup_device_id: devices.find((d) => d.last_backup_at != null)?.device_id ?? null,
      restorable_until: access === "restore_only" ? bk.restorableUntil(account, limits, removedAt) : null,
      recovery_key: {
        exists: !!row?.recoveryBlob,
        version: row?.recoveryVersion ?? null,
        updated_at: row?.recoveryUpdatedAtUnixMs ?? null,
        // The device that set it has been signed out since: ask the owner to confirm or replace the key.
        reconfirm_needed: await bk.recoveryNeedsReconfirm(db, account.id),
      },
    });
  } catch (err) {
    return backendError("handleBackupStatus", err);
  }
}

/** Mints a session: `upload` (a computer backing up; entitlement, cap, series and the 20 hour rule are
 * checked here, never in the app) or `restore` (download, allowed for 30 days after a lapse). */
export async function handleBackupBegin(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  const body = (await readBody(request)) as (AuthenticatedApprovedDeviceRequestBody & { mode?: unknown; kind?: unknown; manual?: unknown }) | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  const mode = body.mode;
  if (mode !== "upload" && mode !== "restore") return Response.json({ error: "mode_required" }, { status: 400 });
  const kind = body.kind === "before_restore" ? "before_restore" : "daily";
  if (!env.BACKUPS) return backupsUnavailable();
  try {
    const caller = await backupCaller(body, env, db, now, { computerOnly: true, requireRollout: true });
    if (caller instanceof Response) return caller;
    const { account, device, access } = caller;
    const why = await backupReason(db, account, access);
    if (mode === "upload" ? access !== "full" : access === "none") {
      return Response.json({ error: "backups_not_available", ...why }, { status: 403 });
    }
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `backup-begin:${account.id}`, limits.beginsPerHour, 60 * 60))) return rateLimited();
    const row = await bk.getBackupAccount(db, account.id);
    const stored = row?.bytesStored ?? 0;
    if (mode === "upload") {
      if (stored >= limits.hardCapBytes) {
        return Response.json({ error: "backup_cap_reached", bytes_stored: stored, hard_cap_bytes: limits.hardCapBytes }, { status: 403 });
      }
      // Retired (reset) bytes are off the live cap but not unbounded: a loop of reset and upload must not buy
      // storage. Live is held to the cap atomically, so live + retired <= 2 x cap while retired <= cap here.
      // The figure is the summed `bytes` of retired snapshots (over-counts shared chunks, the safe side).
      const retired = await bk.retiredBytes(db, account.id);
      if (retired > limits.hardCapBytes) {
        return Response.json({ error: "backup_cap_reached", reason: "retired_bytes", retired_bytes: retired, bytes_stored: stored, hard_cap_bytes: limits.hardCapBytes }, { status: 403 });
      }
      if (kind === "daily" && body.manual !== true) {
        const recent = await bk.recentVerified(db, account.id, device.id, now - limits.alreadyDoneMs);
        if (recent != null) return Response.json({ error: "already_done", last_backup_at: recent }, { status: 409 });
      }
      await bk.ensureBackupAccount(db, account.id);
    }
    const snapshot = crypto.randomUUID();
    let budgetBase = stored;
    if (mode === "upload") {
      // One open upload session per account: a second computer waits for the first to commit or expire.
      // The slot comes first, and the series is made only once the session is certain, so a refused
      // computer never gets a series (which would count toward the limit) and nothing is deleted for it.
      const claimed = await bk.claimUploadSlot(db, account.id, device.id, snapshot, now + limits.sessionTtlMs, now);
      if (claimed === null) return Response.json({ error: "upload_in_progress" }, { status: 409 });
      budgetBase = claimed;
      if (budgetBase >= limits.hardCapBytes) {
        await bk.releaseUploadSlot(db, account.id, snapshot);
        return Response.json({ error: "backup_cap_reached", bytes_stored: budgetBase, hard_cap_bytes: limits.hardCapBytes }, { status: 403 });
      }
      try {
        if (!(await bk.ensureSeries(db, account.id, device.id, now, limits))) {
          await bk.releaseUploadSlot(db, account.id, snapshot);
          return Response.json({ error: "too_many_series", max: limits.maxSeries }, { status: 409 });
        }
      } catch (err) {
        await bk.releaseUploadSlot(db, account.id, snapshot).catch(() => {});
        throw err;
      }
    }
    const { token, session } = await bk.createSession(
      env.ENROLLMENT_HANDOFF,
      { account: account.id, device: device.id, snapshot, mode, kind, series: device.id, budget: Math.max(0, limits.hardCapBytes - budgetBase) },
      now,
      limits.sessionTtlMs,
    );
    return Response.json({
      token,
      snapshot_id: snapshot,
      account_id: account.id,
      expires_at: session.expires,
      max_object_bytes: limits.maxObjectBytes,
      budget_bytes: session.budget,
      soft_cap_reached: budgetBase >= limits.softCapBytes,
    });
  } catch (err) {
    return backendError("handleBackupBegin", err);
  }
}

/** The caller's verified snapshots, newest first, for the restore picker (decrypted on the device). */
export async function handleBackupSnapshots(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
): Promise<Response> {
  const body = await readBody(request);
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const caller = await backupCaller(body, env, db, now, { requireRollout: true });
    if (caller instanceof Response) return caller;
    if (caller.access === "none") return Response.json({ error: "backups_not_available", ...(await backupReason(db, caller.account, caller.access)) }, { status: 403 });
    const snapshots = (await bk.listSnapshots(db, caller.account.id)).filter((s) => s.retiredAtUnixMs == null && s.verifiedAtUnixMs != null);
    return Response.json({
      account_id: caller.account.id,
      snapshots: snapshots.map((s) => ({ id: s.id, series: s.seriesId, kind: s.kind, created_at: s.createdAtUnixMs, bytes: s.bytes, chunks: s.chunkCount, keep_until: s.keepUntilUnixMs })),
    });
  } catch (err) {
    return backendError("handleBackupSnapshots", err);
  }
}

/** The bearer-session gate for the chunk, manifest, missing, commit and verify routes. */
async function backupSession(
  request: Request,
  env: Env,
  db: SqlExecutor,
  now: number,
  modes: ("upload" | "restore")[],
): Promise<{ session: bk.BackupSession; token: string; bucket: bk.BackupBucket } | Response> {
  if (!env.BACKUPS) return backupsUnavailable();
  const m = /^Bearer (\S+)$/.exec(request.headers.get("authorization") ?? "");
  const session = await bk.readSession(env.ENROLLMENT_HANDOFF, m ? m[1] : null, now);
  if (!session || !(await bk.sessionHolderLive(db, session))) return sessionInvalid();
  if (!modes.includes(session.mode)) return Response.json({ error: "session_mode" }, { status: 403 });
  return { session, token: m![1], bucket: env.BACKUPS as unknown as bk.BackupBucket };
}

/** Stores one sealed object. It needs a Content-Length (R2 wants a known length), refuses one over the
 * limit before reading the body, then checks the bytes really are that long and start with the sealed
 * format byte. The key comes from the caller, built from the SESSION's account. */
async function putSealedObject(
  request: Request,
  s: { session: bk.BackupSession; token: string; bucket: bk.BackupBucket },
  db: SqlExecutor,
  key: string,
  limits: bk.BackupLimits,
): Promise<Response> {
  const declared = request.headers.get("content-length");
  if (declared === null || !/^\d{1,12}$/.test(declared)) return Response.json({ error: "length_required" }, { status: 411 });
  const length = Number(declared);
  if (length > limits.maxObjectBytes) return Response.json({ error: "too_large", max_object_bytes: limits.maxObjectBytes }, { status: 413 });
  if (length < limits.minObjectBytes) return Response.json({ error: "bad_object" }, { status: 400 });
  const bytes = await request.arrayBuffer();
  if (bytes.byteLength !== length) return Response.json({ error: "length_mismatch" }, { status: bytes.byteLength > limits.maxObjectBytes ? 413 : 400 });
  if (new Uint8Array(bytes)[0] !== limits.sealedVersion) return Response.json({ error: "bad_object" }, { status: 400 });
  // The cap is enforced by ONE atomic statement that every put (of every session) reserves against, before
  // R2 is touched, so parallel sessions and parallel puts cannot together pass it. Only the GROWTH over what
  // the key already holds is reserved: the `missing` route asks clients to re-put old chunks, and a retried
  // put must not count twice. (Two parallel puts of one new id both see it absent and both reserve; the
  // commit then corrects the count to the real listing.)
  const { account, snapshot } = s.session;
  const existing = await s.bucket.head(key);
  const growth = Math.max(0, length - (existing?.size ?? 0));
  if (growth === 0 ? !(await bk.slotHeld(db, account, snapshot)) : !(await bk.reserveBytes(db, account, snapshot, growth, limits.hardCapBytes))) {
    return (await bk.slotHeld(db, account, snapshot))
      ? Response.json({ error: "backup_cap_reached" }, { status: 403 })
      : sessionInvalid();
  }
  try {
    // Always written: re-putting an id is harmless (same plaintext, still opens) and refreshes its age.
    await s.bucket.put(key, bytes);
  } catch (err) {
    await bk.releaseBytes(db, account, snapshot, growth);
    throw err;
  }
  return Response.json({ stored: true, bytes: length });
}

/** PUT /v1/backup/chunk/<64 hex>: one sealed chunk, into the session account's own prefix. */
export async function handleBackupChunkPut(
  request: Request,
  env: Env,
  chunkId: string,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  try {
    const s = await backupSession(request, env, db, now, ["upload"]);
    if (s instanceof Response) return s;
    if (!bk.isChunkId(chunkId)) return Response.json({ error: "invalid_chunk_id" }, { status: 400 });
    return await putSealedObject(request, s, db, bk.chunkKey(s.session.account, chunkId), limits);
  } catch (err) {
    return backendError("handleBackupChunkPut", err);
  }
}

/** PUT /v1/backup/manifest: the sealed manifest of the session's snapshot (the id comes from the session). */
export async function handleBackupManifestPut(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  try {
    const s = await backupSession(request, env, db, now, ["upload"]);
    if (s instanceof Response) return s;
    return await putSealedObject(request, s, db, bk.manifestKey(s.session.account, s.session.snapshot), limits);
  } catch (err) {
    return backendError("handleBackupManifestPut", err);
  }
}

/** GET /v1/backup/chunk/<id>, for a restore session or an upload session's spot check. */
export async function handleBackupChunkGet(
  request: Request,
  env: Env,
  chunkId: string,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
): Promise<Response> {
  try {
    const s = await backupSession(request, env, db, now, ["upload", "restore"]);
    if (s instanceof Response) return s;
    if (!bk.isChunkId(chunkId)) return Response.json({ error: "invalid_chunk_id" }, { status: 400 });
    const obj = await s.bucket.get(bk.chunkKey(s.session.account, chunkId));
    if (!obj) return Response.json({ error: "not_found" }, { status: 404 });
    return new Response(obj.body as never, { headers: { "content-type": "application/octet-stream", "content-length": String(obj.size) } });
  } catch (err) {
    return backendError("handleBackupChunkGet", err);
  }
}

/** GET /v1/backup/manifest/<snapshot id>: a live snapshot of the session's account (or the session's own). */
export async function handleBackupManifestGet(
  request: Request,
  env: Env,
  snapshotId: string,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
): Promise<Response> {
  try {
    const s = await backupSession(request, env, db, now, ["upload", "restore"]);
    if (s instanceof Response) return s;
    if (!bk.isSafeId(snapshotId)) return Response.json({ error: "invalid_snapshot_id" }, { status: 400 });
    if (snapshotId !== s.session.snapshot) {
      const row = await bk.findSnapshot(db, s.session.account, snapshotId);
      if (!row || row.retiredAtUnixMs != null) return Response.json({ error: "not_found" }, { status: 404 });
    }
    const obj = await s.bucket.get(bk.manifestKey(s.session.account, snapshotId));
    if (!obj) return Response.json({ error: "not_found" }, { status: 404 });
    return new Response(obj.body as never, { headers: { "content-type": "application/octet-stream", "content-length": String(obj.size) } });
  } catch (err) {
    return backendError("handleBackupManifestGet", err);
  }
}

function chunkIdList(v: unknown, limits: bk.BackupLimits): string[] | Response {
  if (!Array.isArray(v) || v.length > limits.maxChunksPerCall || !v.every(bk.isChunkId)) {
    return Response.json({ error: "invalid_chunk_ids", max: limits.maxChunksPerCall }, { status: 400 });
  }
  return [...new Set(v as string[])];
}

/** POST /v1/backup/missing {chunkIds}: which of these the device must still upload. An object that is old
 * and referenced by no snapshot counts as missing, because the garbage collector may take it before this
 * snapshot commits; putting it again refreshes its age. */
export async function handleBackupMissing(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  const body = (await readBody(request)) as { chunkIds?: unknown } | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const s = await backupSession(request, env, db, now, ["upload"]);
    if (s instanceof Response) return s;
    const ids = chunkIdList(body.chunkIds, limits);
    if (ids instanceof Response) return ids;
    const prefix = `${bk.accountPrefix(s.session.account)}c/`;
    const listing = await bk.listAll(s.bucket, prefix, limits.gcListPages);
    if (!listing.complete) return Response.json({ error: "too_many_objects" }, { status: 507 });
    const have = new Map(listing.objects.map((o) => [o.key.slice(prefix.length), o]));
    const refs = await bk.referencedChunkIds(db, s.session.account);
    const reuseCutoff = now - (limits.gcMinAgeMs - limits.sessionTtlMs - 60 * 60 * 1000);
    const missing = ids.filter((id) => {
      const o = have.get(id);
      return !o || (!refs.has(id) && o.uploaded.getTime() < reuseCutoff);
    });
    return Response.json({ missing });
  } catch (err) {
    return backendError("handleBackupMissing", err);
  }
}

/** POST /v1/backup/commit {chunkIds}: records the snapshot once its manifest and every listed chunk are
 * in the bucket, and the account's real total is within the hard cap. The snapshot is not "verified" yet. */
export async function handleBackupCommit(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  const body = (await readBody(request)) as { chunkIds?: unknown } | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const s = await backupSession(request, env, db, now, ["upload"]);
    if (s instanceof Response) return s;
    const ids = chunkIdList(body.chunkIds, limits);
    if (ids instanceof Response) return ids;
    const account = s.session.account;
    // A commit that already landed (the response was lost, or two commits raced) answers with the existing
    // snapshot, so the client learns the backup exists instead of seeing a dead session.
    const committed = async (): Promise<Response | null> => {
      const row = await bk.findSnapshot(db, account, s.session.snapshot);
      if (!row || row.retiredAtUnixMs != null) return null;
      const stored = (await bk.getBackupAccount(db, account))?.bytesStored ?? 0;
      return Response.json({ snapshot_id: row.id, bytes: row.bytes, chunks: row.chunkCount, bytes_stored: stored, soft_cap_reached: stored >= limits.softCapBytes, already_committed: true });
    };
    const prior = await committed();
    if (prior) return prior;
    // Every check runs BEFORE the slot closes, so a failed check (R2 listing error, a missing manifest or
    // chunk, over the cap) leaves the session alive and the same token can retry after fixing it. The cap
    // stays atomic meanwhile: every put reserves against the slot until the close below.
    const listing = await bk.listAll(s.bucket, bk.accountPrefix(account), limits.gcListPages);
    if (!listing.complete) return Response.json({ error: "too_many_objects" }, { status: 507 });
    const sizes = new Map(listing.objects.map((o) => [o.key, o.size]));
    const manifestSize = sizes.get(bk.manifestKey(account, s.session.snapshot));
    if (manifestSize === undefined) return Response.json({ error: "manifest_missing" }, { status: 409 });
    const missing = ids.filter((id) => !sizes.has(bk.chunkKey(account, id)));
    if (missing.length) return Response.json({ error: "missing_chunks", missing: missing.slice(0, 50) }, { status: 409 });
    // What counts against the cap leaves out objects only retired (reset) snapshots hold.
    const total = await bk.liveBytes(db, account, listing.objects);
    if (total > limits.hardCapBytes) return Response.json({ error: "backup_cap_reached", bytes_stored: total, hard_cap_bytes: limits.hardCapBytes }, { status: 403 });
    const retired = await bk.retiredBytes(db, account);
    if (total + retired > 2 * limits.hardCapBytes) {
      return Response.json({ error: "backup_cap_reached", reason: "retired_bytes", retired_bytes: retired, bytes_stored: total, hard_cap_bytes: limits.hardCapBytes }, { status: 403 });
    }
    const bytes = manifestSize + ids.reduce((sum, id) => sum + sizes.get(bk.chunkKey(account, id))!, 0);
    // Close the upload slot atomically: from here no put of this session can reserve (it gets 401), and what
    // it reserved is counted as stored. Not the holder any more: either a racing commit already finished
    // (answer with its result) or another computer took the slot (this session is dead).
    if (!(await bk.closeUploadSlot(db, account, s.session.snapshot))) return (await committed()) ?? sessionInvalid();
    let inserted: boolean;
    try {
      inserted = await bk.insertSnapshot(db, {
        id: s.session.snapshot,
        accountId: account,
        seriesId: s.session.series,
        kind: s.session.kind,
        createdAt: now,
        keepUntil: s.session.kind === "before_restore" ? now + limits.beforeRestoreKeepMs : null,
        bytes,
        chunkIds: ids,
      });
    } catch (err) {
      // The slot is already closed: give it back to this session (if nobody took it) so the same token retries.
      await bk.reopenUploadSlot(db, account, s.session.snapshot, s.session.device, s.session.expires).catch(() => {});
      throw err;
    }
    if (!inserted) return (await committed()) ?? Response.json({ error: "already_committed" }, { status: 409 });
    await bk.settleCommit(db, account, total);
    return Response.json({ snapshot_id: s.session.snapshot, bytes, chunks: ids.length, bytes_stored: total, soft_cap_reached: total >= limits.softCapBytes });
  } catch (err) {
    return backendError("handleBackupCommit", err);
  }
}

/** POST /v1/backup/verify: the device's spot check (5 random chunks opened) passed. Only now does the
 * snapshot count as a backup: it sets `last_backup_at`, which the card and the warning emails read. */
export async function handleBackupVerify(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
): Promise<Response> {
  try {
    const s = await backupSession(request, env, db, now, ["upload"]);
    if (s instanceof Response) return s;
    const row = await bk.markVerified(db, s.session.account, s.session.snapshot, now);
    if (!row) return Response.json({ error: "snapshot_not_found" }, { status: 404 });
    return Response.json({ verified: true, snapshot_id: row.id, verified_at: row.verifiedAtUnixMs });
  } catch (err) {
    return backendError("handleBackupVerify", err);
  }
}

/** Stores the recovery blob (the group key locked under the account recovery key) and its Ed25519 verifier
 * public key. Free accounts too (spec section 16). The server cannot open the blob. */
export async function handleRecoveryPut(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
  fetcher: typeof fetch = fetch,
  waitUntil?: (p: Promise<unknown>) => void,
): Promise<Response> {
  const body = (await readBody(request)) as (AuthenticatedApprovedDeviceRequestBody & { blob?: unknown; verifierPublicKey?: unknown; version?: unknown }) | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  const blob = bk.fromB64(body.blob);
  const verifier = bk.fromB64(body.verifierPublicKey);
  const proof = body as { nonce?: unknown; signature?: unknown };
  const version = body.version;
  if (!blob || blob.length < 16 || blob.length > 512 || !verifier || verifier.length !== 32 || typeof version !== "number" || !Number.isInteger(version) || version < 1 || version > 255 || blob[0] !== version) {
    return Response.json({ error: "invalid_recovery_blob" }, { status: 400 });
  }
  try {
    // Computers only: not a phone, not the runner (backupCaller refuses the runner).
    const caller = await backupCaller(body, env, db, now, { requireRollout: true, computerOnly: true });
    if (caller instanceof Response) return caller;
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `recovery-put:${caller.account.id}`, 20, 60 * 60))) return rateLimited();
    const existing = await bk.getBackupAccount(db, caller.account.id);
    const newVerifier = bk.toB64(verifier);
    if (existing?.verifierPublicKey) {
      // Replacing a key needs a fresh proof from the CURRENT recovery key, so a device that is briefly
      // compromised, or was revoked since, cannot install a key of its own. First-time set needs none.
      if (await bk.recoveryLockedOut(db, caller.account.id, now, limits)) return rateLimited();
      const refuse = async (error: string): Promise<Response> => {
        await bk.recordRecoveryFailure(db, caller.account.id, now, limits);
        return Response.json({ error }, { status: 403 });
      };
      if (typeof proof.nonce !== "string") return Response.json({ error: "recovery_proof_required" }, { status: 403 });
      const challenge = await bk.consumeChallenge(db, proof.nonce, now);
      if (!challenge || challenge.accountId !== caller.account.id || challenge.devicePublicKey !== caller.device.publicKey) return await refuse("challenge_invalid");
      const ok = typeof proof.signature === "string" && (await bk.verifyRecoveryProof(existing.verifierPublicKey, bk.recoveryReplaceMessage(caller.account.id, proof.nonce as string, caller.device.publicKey, body.verifierPublicKey as string), proof.signature));
      if (!ok) return await refuse("recovery_proof_invalid");
      await bk.clearRecoveryFailures(db, caller.account.id);
    }
    await bk.putRecovery(db, caller.account.id, caller.device.id, bk.toB64(blob), newVerifier, version, now);
    // Only a real REPLACEMENT is mailed: not the first key (the owner's own setup) and not the same key saved again (a
    // confirm, issue 1383, or a retry). The verifier comes from the key; the blob is locked afresh each time, so it
    // differs even for the same key. Without RESEND_API_KEY nothing is sent. Resend never delays the answer.
    const replaced = !!existing?.verifierPublicKey && existing.verifierPublicKey !== newVerifier;
    if (replaced && env.RESEND_API_KEY) {
      const mail = sendEmail(
        env.RESEND_API_KEY,
        {
          from: EMAIL_FROM,
          to: caller.account.email,
          replyTo: EMAIL_REPLY_TO,
          subject: "Your Whimbrel recovery key was replaced",
          text: "The account recovery key for your Whimbrel backups was just replaced from one of your computers. If this was you, there is nothing to do. If it was not, reply to this email right away.",
        },
        fetcher,
      );
      if (waitUntil) waitUntil(mail);
      else await mail;
    }
    return Response.json({ status: "ok", account_id: caller.account.id });
  } catch (err) {
    return backendError("handleRecoveryPut", err);
  }
}

/** Step 1 of recovery on a new computer: Google sign-in is enough to get a one-shot nonce. The device is
 * not enrolled yet, so this uses the sign-in recipe, not the approved-device one. */
export async function handleRecoveryChallenge(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  const body = await readBody(request);
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const caller = await verifyCaller(body, env);
    if (caller instanceof Response) return caller;
    if (caller.devicePublicKey.length > 512) return Response.json({ error: "invalid_device_key" }, { status: 400 });
    const account = await liveAccount(db, caller.googleSub);
    if (!account || !bk.backupRolledOut(env, account.email)) return Response.json({ error: "recovery_unavailable" }, { status: 404 });
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `recovery-challenge:${caller.googleSub}`, limits.challengesPerWindow, limits.recoveryFailWindowMs / 1000))) return rateLimited();
    const row = await bk.getBackupAccount(db, account.id);
    if (!row?.recoveryBlob) return Response.json({ error: "recovery_unavailable" }, { status: 404 });
    if (await bk.recoveryLockedOut(db, account.id, now, limits)) return rateLimited();
    const challenge = await bk.issueChallenge(db, account.id, caller.devicePublicKey, now, limits);
    return Response.json({ account_id: account.id, nonce: challenge.nonce, expires_at: challenge.expiresAtUnixMs });
  } catch (err) {
    return backendError("handleRecoveryChallenge", err);
  }
}

/** Step 2: the new computer signs the challenge with the key derived from the recovery words. A good proof
 * approves THIS device without another device, signs out every earlier device, rotates the data database's
 * tokens once, and returns the locked blob for the device to open. Wrong proofs are counted per account. */
export async function handleRecoveryEnroll(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  fetcher: typeof fetch = fetch,
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  const body = (await readBody(request)) as (AuthenticatedApprovedDeviceRequestBody & { nonce?: unknown; signature?: unknown; platform?: unknown }) | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  try {
    const caller = await verifyCaller(body, env);
    if (caller instanceof Response) return caller;
    const account = await liveAccount(db, caller.googleSub);
    if (!account || !bk.backupRolledOut(env, account.email)) return Response.json({ error: "recovery_unavailable" }, { status: 404 });
    const row = await bk.getBackupAccount(db, account.id);
    if (!row?.recoveryBlob || !row.verifierPublicKey) return Response.json({ error: "recovery_unavailable" }, { status: 404 });
    if (await bk.recoveryLockedOut(db, account.id, now, limits)) return rateLimited();
    const wrong = async (error: string): Promise<Response> => {
      await bk.recordRecoveryFailure(db, account.id, now, limits);
      return Response.json({ error }, { status: 403 });
    };
    // Consumed first, in one statement: a replay finds nothing, whether or not the proof was good.
    const challenge = typeof body.nonce === "string" ? await bk.consumeChallenge(db, body.nonce, now) : null;
    if (!challenge || challenge.accountId !== account.id || challenge.devicePublicKey !== caller.devicePublicKey) return await wrong("challenge_invalid");
    const proofOk = typeof body.signature === "string" && (await bk.verifyRecoveryProof(row.verifierPublicKey, bk.recoveryMessage(account.id, body.nonce as string, caller.devicePublicKey), body.signature));
    if (!proofOk) return await wrong("recovery_proof_invalid");
    await bk.clearRecoveryFailures(db, account.id);

    let device = await findDeviceByPublicKey(db, account.id, caller.devicePublicKey);
    if (device?.status === "revoked") return Response.json({ error: "device revoked" }, { status: 403 });
    if (!device) device = await enrollDevice(db, account.id, caller.devicePublicKey, "approved", now, platformFor(body.platform, caller.phone));
    else if (device.status !== "approved" && !(await approveDevice(db, device.id))) {
      // Claimed for a reset or revoked since it was read: nothing is revoked on its behalf.
      return Response.json({ error: "device_unavailable" }, { status: 409 });
    }
    // Every earlier device is signed out before the device limit could matter, then the tokens rotate once.
    for (const other of await listDevicesForAccount(db, account.id)) {
      if (other.id !== device.id && other.status !== "revoked") await revokeDevice(db, other.id, now);
    }
    await rotateAllTokens({ platformApiToken: env.TURSO_PLATFORM_API_TOKEN, organizationSlug: env.TURSO_ORG_SLUG, databaseName: account.dataDbName });
    await touchLastSeen(db, account.id, device.id, now);
    // Start fresh (migration 0010) is only offered to a computer that joined this way recently. Before the
    // migration runs the column is missing: recovery still works, Start fresh just stays unavailable.
    await markRecoveryEnrolled(db, device.id, now);
    const tursoToken = await mintDeviceToken(
      { platformApiToken: env.TURSO_PLATFORM_API_TOKEN, organizationSlug: env.TURSO_ORG_SLUG, databaseName: account.dataDbName },
      DEVICE_TOKEN_EXPIRATION,
    );
    if (env.RESEND_API_KEY) {
      await sendEmail(
        env.RESEND_API_KEY,
        {
          from: EMAIL_FROM,
          to: account.email,
          replyTo: EMAIL_REPLY_TO,
          subject: "A computer joined your Whimbrel account with your recovery key",
          text: "A computer was added to your Whimbrel account using your account recovery key, and your other computers were signed out of sync. If this was you, there is nothing to do. If it was not, reply to this email.",
        },
        fetcher,
      );
    }
    return Response.json({
      status: "approved",
      account_id: account.id,
      recovery_blob: row.recoveryBlob,
      recovery_version: row.recoveryVersion,
      tursoToken,
      tursoDatabaseUrl: account.dataDbUrl,
    });
  } catch (err) {
    return backendError("handleRecoveryEnroll", err);
  }
}

/** POST /v1/backup/remove_all: "Remove from backups too" on a client delete. Deletes every live snapshot of
 * the account and its objects now; the computer then starts a fresh backup. A computer may do it while
 * backups are allowed or in the 30 day grace after a lapse. 409 `upload_in_progress` while an upload or
 * cleanup holds the slot. `done: false` means more is left: ask again. */
export async function handleBackupRemoveAll(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  now: number = Date.now(),
  limits: bk.BackupLimits = bk.BACKUP_LIMITS,
): Promise<Response> {
  const body = (await readBody(request)) as (AuthenticatedApprovedDeviceRequestBody & { confirm?: unknown }) | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  // Irreversible: the app must say so in the request, so a stray or replayed call cannot do it.
  if (body.confirm !== "remove_all") return Response.json({ error: "confirm_required" }, { status: 400 });
  if (!env.BACKUPS) return backupsUnavailable();
  try {
    const caller = await backupCaller(body, env, db, now, { computerOnly: true, requireRollout: true });
    if (caller instanceof Response) return caller;
    if (caller.access === "none") {
      return Response.json({ error: "backups_not_available", ...(await backupReason(db, caller.account, caller.access)) }, { status: 403 });
    }
    // A big account needs a few calls (done: false), so this is generous but bounded.
    if (!(await rateLimit(env.ENROLLMENT_HANDOFF, `backup-remove:${caller.account.id}`, 10, 60 * 60))) return rateLimited();
    const r = await bk.removeAllBackups(db, env.BACKUPS as unknown as bk.BackupBucket, caller.account.id, now, limits);
    if (!r) return Response.json({ error: "upload_in_progress" }, { status: 409 });
    return Response.json({ removed_snapshots: r.removedSnapshots, removed_objects: r.removedObjects, done: r.done });
  } catch (err) {
    return backendError("handleBackupRemoveAll", err);
  }
}

const START_FRESH_WINDOW_MS = 30 * 24 * 60 * 60 * 1000;
const START_FRESH_CLAIM_MS = 10 * 60 * 1000;
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

const isMissingStartFreshSchema = (err: unknown) =>
  /no such (column|table)|has no column named/i.test(String((err as Error)?.message ?? err)) &&
  /recovery_enrolled_at_unix_ms|start_fresh_claim/i.test(String((err as Error)?.message ?? err));

/** Stamps the device that joined by recovery enrol. A missing column (migration 0010 not run) is ignored. */
async function markRecoveryEnrolled(db: SqlExecutor, deviceId: string, now: number): Promise<void> {
  try {
    await db.execute("UPDATE device SET recovery_enrolled_at_unix_ms = ? WHERE id = ?", [now, deviceId]);
  } catch (err) {
    if (!isMissingStartFreshSchema(err)) throw err;
  }
}

interface StartFreshBody extends AuthenticatedApprovedDeviceRequestBody {
  confirm?: unknown;
  request_id?: unknown;
}

interface StartFreshClaim {
  requestId: string;
  claimedAt: number;
  databaseName: string | null;
  doneAt: number | null;
}

async function readStartFreshClaim(db: SqlExecutor, accountId: string): Promise<StartFreshClaim | null> {
  const rows = await db.execute(
    "SELECT request_id, claimed_at_unix_ms, database_name, done_at_unix_ms FROM start_fresh_claim WHERE account_id = ?",
    [accountId],
  );
  if (rows.length === 0) return null;
  const r = rows[0];
  return {
    requestId: r.request_id as string,
    claimedAt: Number(r.claimed_at_unix_ms),
    databaseName: (r.database_name as string | null) ?? null,
    doneAt: r.done_at_unix_ms == null ? null : Number(r.done_at_unix_ms),
  };
}

/** Takes the account-level claim. "won": this call may run. "busy": another request holds a live claim.
 * "replay": the same request_id already finished (carries its database name). */
async function takeStartFreshClaim(
  db: SqlExecutor,
  accountId: string,
  requestId: string,
  now: number,
): Promise<{ kind: "won" } | { kind: "busy" } | { kind: "replay"; databaseName: string }> {
  const first = await db.execute(
    "INSERT INTO start_fresh_claim (account_id, request_id, claimed_at_unix_ms) VALUES (?, ?, ?) ON CONFLICT(account_id) DO NOTHING RETURNING account_id",
    [accountId, requestId, now],
  );
  if (first.length === 1) return { kind: "won" };
  const claim = await readStartFreshClaim(db, accountId);
  if (!claim) return { kind: "busy" }; // vanished between the two statements: ask again
  if (claim.doneAt != null && claim.requestId === requestId && claim.databaseName) {
    return { kind: "replay", databaseName: claim.databaseName };
  }
  const live = claim.doneAt == null && now - claim.claimedAt < START_FRESH_CLAIM_MS;
  if (live) return { kind: "busy" };
  // Stale and unfinished, or finished for an earlier request: retake it, only if nobody changed it meanwhile.
  const retaken = await db.execute(
    "UPDATE start_fresh_claim SET request_id = ?, claimed_at_unix_ms = ?, database_name = NULL, done_at_unix_ms = NULL WHERE account_id = ? AND request_id = ? AND claimed_at_unix_ms = ? RETURNING account_id",
    [requestId, now, accountId, claim.requestId, claim.claimedAt],
  );
  return retaken.length === 1 ? { kind: "won" } : { kind: "busy" };
}

async function releaseStartFreshClaim(db: SqlExecutor, accountId: string, requestId: string): Promise<void> {
  await db.execute("DELETE FROM start_fresh_claim WHERE account_id = ? AND request_id = ? AND done_at_unix_ms IS NULL", [accountId, requestId]);
}

/** POST /v1/backup/start_fresh: "Start fresh with this library" on a computer that has just restored one.
 * The sync copy is replaced by an empty database (the restored library is then pushed into it), every other
 * device is signed out, and the old database is kept 30 days. Unlike /v1/account/reset the caller is
 * approved and STAYS approved, and the group key is kept, so backups and the recovery blob stay valid.
 * docs/superpowers/specs/2026-12-07-backups-c6-start-fresh-design.md sections 2 and 3. */
export async function handleBackupStartFresh(
  request: Request,
  env: Env,
  db: SqlExecutor = tursoSqlExecutor(env),
  fetcher: typeof fetch = fetch,
  now: number = Date.now(),
): Promise<Response> {
  const body = (await readBody(request)) as StartFreshBody | null;
  if (!body) return Response.json({ error: "invalid JSON body" }, { status: 400 });
  if (body.confirm !== true) return Response.json({ error: "reset_confirm_required" }, { status: 400 });
  if (typeof body.request_id !== "string" || !UUID_RE.test(body.request_id)) {
    return Response.json({ error: "invalid_request_id" }, { status: 400 });
  }
  const requestId = body.request_id;
  const notAvailable = (status: number) => Response.json({ error: "start_fresh_not_available" }, { status });

  try {
    const caller = await backupCaller(body, env, db, now, { computerOnly: true });
    if (caller instanceof Response) return caller;
    const { account, device } = caller;

    // Joined by recovery enrol in the last 30 days. Before migration 0010 the column is missing: 503.
    let enrolledAt: number | null;
    try {
      const rows = await db.execute("SELECT recovery_enrolled_at_unix_ms AS at FROM device WHERE id = ?", [device.id]);
      enrolledAt = rows[0]?.at == null ? null : Number(rows[0].at);
    } catch (err) {
      if (isMissingStartFreshSchema(err)) return notAvailable(503);
      throw err;
    }
    if (enrolledAt == null || now - enrolledAt > START_FRESH_WINDOW_MS) return notAvailable(403);

    let claim: Awaited<ReturnType<typeof takeStartFreshClaim>>;
    try {
      claim = await takeStartFreshClaim(db, account.id, requestId, now);
    } catch (err) {
      if (isMissingStartFreshSchema(err)) return notAvailable(503);
      throw err;
    }
    if (claim.kind === "busy") return Response.json({ error: "reset_in_progress" }, { status: 409 });

    const tokenFor = (databaseName: string) =>
      mintDeviceToken(
        { platformApiToken: env.TURSO_PLATFORM_API_TOKEN, organizationSlug: env.TURSO_ORG_SLUG, databaseName },
        DEVICE_TOKEN_EXPIRATION,
      );

    if (claim.kind === "replay") {
      // A retry after a lost reply: the database exists already; hand out a fresh token for it.
      if (account.dataDbName !== claim.databaseName) {
        return Response.json({ error: "start_fresh_superseded" }, { status: 409 });
      }
      return Response.json({ status: "approved", tursoToken: await tokenFor(claim.databaseName), tursoDatabaseUrl: account.dataDbUrl });
    }

    const dbConfig = {
      platformApiToken: env.TURSO_PLATFORM_API_TOKEN,
      organizationSlug: env.TURSO_ORG_SLUG,
      group: env.TURSO_DB_GROUP,
    };
    let created: { name: string; url: string } | undefined;
    let oldRetired = false;
    let switched = false;
    try {
      for (const other of await listDevicesForAccount(db, account.id)) {
        if (other.id !== device.id && other.status !== "revoked") await revokeDevice(db, other.id, now);
      }
      created = await createAccountDatabase(dbConfig, `kestrel-sync-${crypto.randomUUID()}`);
      // No token issued before now can write to the copy being retired.
      await rotateAllTokens({ ...dbConfig, databaseName: account.dataDbName });
      await retireDatabase(db, account.id, account.dataDbName, now);
      oldRetired = true;
      if (!(await setAccountDatabase(db, account.id, created.name, created.url, now))) throw new AccountDeletingError();
      switched = true;
      // The group key is kept: backups and the recovery blob stay valid, so bk.retireAccountBackups is NOT called.
      await db.execute(
        "UPDATE start_fresh_claim SET database_name = ?, done_at_unix_ms = ? WHERE account_id = ? AND request_id = ?",
        [created.name, now, account.id, requestId],
      );
    } catch (err) {
      try {
        if (!switched) {
          if (created) await retireDatabase(db, account.id, created.name, now);
          if (oldRetired) await unretireDatabase(db, account.id, account.dataDbName, now);
        }
      } finally {
        await releaseStartFreshClaim(db, account.id, requestId);
      }
      throw err;
    }

    const tursoToken = await tokenFor(created.name);
    if (env.RESEND_API_KEY && env.START_FRESH_EMAIL === "on") {
      // The sync copy is already replaced: a failed email must not fail the request.
      try {
        await sendEmail(
          env.RESEND_API_KEY,
          {
            from: EMAIL_FROM,
            to: account.email,
            replyTo: EMAIL_REPLY_TO,
            subject: "Your Whimbrel sync copy was replaced",
            text: `Your Whimbrel sync copy was replaced from a restored library on ${device.name || "a computer"}. Your other computers were signed out. If this was not you, reply to this email.`,
          },
          fetcher,
        );
      } catch (err) {
        console.error("handleBackupStartFresh: email failed", err);
      }
    }
    return Response.json({ status: "approved", tursoToken, tursoDatabaseUrl: created.url });
  } catch (err) {
    return backendError("handleBackupStartFresh", err);
  }
}

/** The backup and recovery routes, or null for a path that is not one. */
async function routeBackups(request: Request, env: Env, path: string, ctx?: ExecutionContext): Promise<Response | null> {
  const m = request.method;
  if (m === "POST") {
    switch (path) {
      case "/v1/backup/status": return handleBackupStatus(request, env);
      case "/v1/backup/begin": return handleBackupBegin(request, env);
      case "/v1/backup/snapshots": return handleBackupSnapshots(request, env);
      case "/v1/backup/missing": return handleBackupMissing(request, env);
      case "/v1/backup/commit": return handleBackupCommit(request, env);
      case "/v1/backup/verify": return handleBackupVerify(request, env);
      case "/v1/backup/remove_all": return handleBackupRemoveAll(request, env);
      case "/v1/recovery/put": return handleRecoveryPut(request, env, undefined, undefined, undefined, undefined, ctx ? (p) => ctx.waitUntil(p) : undefined);
      case "/v1/recovery/challenge": return handleRecoveryChallenge(request, env);
      case "/v1/recovery/enroll": return handleRecoveryEnroll(request, env);
      case "/v1/backup/start_fresh": return handleBackupStartFresh(request, env);
    }
    return null;
  }
  if (m === "PUT" && path === "/v1/backup/manifest") return handleBackupManifestPut(request, env);
  const chunk = path.match(/^\/v1\/backup\/chunk\/([^/]+)$/);
  if (chunk && m === "PUT") return handleBackupChunkPut(request, env, chunk[1]);
  if (chunk && m === "GET") return handleBackupChunkGet(request, env, chunk[1]);
  const manifest = path.match(/^\/v1\/backup\/manifest\/([^/]+)$/);
  if (manifest && m === "GET") return handleBackupManifestGet(request, env, manifest[1]);
  return null;
}

export default {
  /** Two triggers (wrangler.jsonc, values in ./schedules): the hourly one
   * runs only the yearly Plus grants; the daily one, and any other value (a
   * manual or test trigger), runs the daily jobs and never the grants, so a
   * stray trigger cannot run the grants twice. */
  async scheduled(controller: ScheduledController, env: Env, ctx: ExecutionContext): Promise<void> {
    if (controller?.cron === YEARLY_GRANTS_CRON) {
      ctx.waitUntil(grantDueYearlyMonths(tursoSqlExecutor(env), Date.now()).then((n) => console.log("plus yearly grants", n)));
      return;
    }
    ctx.waitUntil(
      runInactivity(tursoSqlExecutor(env), env, Date.now(), fetch).then((r) => console.log("inactivity", JSON.stringify(r))),
    );
    ctx.waitUntil(settleStaleHolds(tursoSqlExecutor(env), Date.now()).then((n) => console.log("ai stale holds settled", n)));
    ctx.waitUntil(
      bk
        .runBackupCron(tursoSqlExecutor(env), env, Date.now(), fetch)
        .then((r) => console.log("backups", JSON.stringify(r)))
        .catch((err) => console.error("backup cron failed", err)),
    );
  },

  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    try {
      const url = new URL(request.url);
      if (url.pathname === "/ai/v1/messages" && request.method === "POST") {
        return await handleAiMessages(request, env, ctx, tursoSqlExecutor(env));
      }
      if (url.pathname === "/v1/auth/google" && request.method === "POST") {
        return await handleGoogleAuth(request, env);
      }
      if (url.pathname === "/v1/devices" && request.method === "POST") {
        return await handleListDevices(request, env);
      }
      if (url.pathname === "/v1/devices/name" && request.method === "POST") {
        return await handleSetDeviceName(request, env);
      }
      if (url.pathname === "/v1/devices/swap" && request.method === "POST") {
        return await handleSwapDevice(request, env);
      }
      if (url.pathname === "/v1/waitlist" && request.method === "POST") {
        return await handleWaitlist(request, env);
      }
      if (url.pathname === "/v1/account/plan" && request.method === "POST") {
        return await handleAccountPlan(request, env);
      }
      if (url.pathname === "/v1/billing/checkout" && request.method === "POST") {
        return await handleBillingCheckout(request, env);
      }
      if (url.pathname === "/v1/billing/portal" && request.method === "POST") {
        return await handleBillingPortal(request, env);
      }
      if (url.pathname === "/v1/ai/checkout" && request.method === "POST") {
        return await handleAiCheckout(request, env);
      }
      if (url.pathname === "/v1/ai/balance" && request.method === "POST") {
        return await handleAiBalance(request, env);
      }
      if (url.pathname === "/v1/ai/models" && request.method === "POST") {
        return await handleAiModels(request, env);
      }
      if (url.pathname === "/v1/billing/webhook" && request.method === "POST") {
        return await handleBillingWebhook(request, env);
      }
      if (url.pathname === "/v1/account/reset" && request.method === "POST") {
        return await handleResetAccount(request, env);
      }
      if (url.pathname === "/v1/account/delete" && request.method === "POST") {
        return await handleDeleteAccount(request, env);
      }
      if (url.pathname === "/v1/devices/runner" && request.method === "POST") {
        return await handleRegisterRunner(request, env);
      }
      if (url.pathname.startsWith("/v1/mcp-relay/") && request.method === "POST") {
        switch (url.pathname) {
          case "/v1/mcp-relay/challenge": return await handleMcpRelayChallenge(request, env);
          case "/v1/mcp-relay/label": return await handleMcpRelayLabel(request, env);
          case "/v1/mcp-relay/ticket": return await handleMcpRelayTicket(request, env);
          case "/v1/mcp-relay/acme": return await handleMcpRelayAcme(request, env);
          case "/v1/mcp-relay/acme/clear": return await handleMcpRelayAcmeClear(request, env);
          case "/v1/mcp-relay/release": return await handleMcpRelayRelease(request, env);
        }
      }
      if (url.pathname === "/v1/runner/auth" && request.method === "POST") {
        return await handleRunnerAuth(request, env, tursoSqlExecutor(env));
      }
      if (url.pathname.startsWith("/v1/backup/") || url.pathname.startsWith("/v1/recovery/")) {
        const routed = await routeBackups(request, env, url.pathname, ctx);
        if (routed) return routed;
      }
      const approveMatch = url.pathname.match(/^\/v1\/devices\/([^/]+)\/approve$/);
      if (approveMatch && request.method === "POST") {
        return await handleApproveDevice(request, env, approveMatch[1]);
      }
      const revokeMatch = url.pathname.match(/^\/v1\/devices\/([^/]+)\/revoke$/);
      if (revokeMatch && request.method === "POST") {
        return await handleRevokeDevice(request, env, revokeMatch[1]);
      }
      return new Response("not found", { status: 404 });
    } catch (err) {
      console.error("fetch handler failed", err);
      return Response.json({ error: "sync backend unavailable" }, { status: 502 });
    }
  },
};
