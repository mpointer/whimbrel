import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as googleAuth from "../src/googleAuth";
import * as turso from "../src/turso";
import * as accounts from "../src/accounts";
import {
  handleBackupBegin,
  handleBackupChunkGet,
  handleBackupChunkPut,
  handleBackupCommit,
  handleBackupManifestGet,
  handleBackupManifestPut,
  handleBackupMissing,
  handleBackupRemoveAll,
  handleBackupSnapshots,
  handleBackupStatus,
  handleBackupVerify,
  handleRecoveryChallenge,
  handleRecoveryEnroll,
  handleRecoveryPut,
} from "../src/index";
import type { Env } from "../src/index";
import { deleteAccount } from "../src/inactivity";
import {
  BACKUP_LIMITS,
  accountPrefix,
  backupAccess,
  backupAccessFor,
  removedFromListAt,
  backupRolledOut,
  chunkKey,
  gcAccount,
  manifestKey,
  recoveryMessage,
  recoveryReplaceMessage,
  retireAccountBackups,
  runBackupCron,
  runGc,
  runLapseDeletion,
  runPurges,
  runWarnings,
  type BackupLimits,
} from "../src/backup";
import type { SqlExecutor } from "../src/accounts";
import { realSqlExecutor } from "./testHelpers/realSqlExecutor";
import { MemoryBucket, MemoryKV, chunkId, recoveryKeypair, sealedBytes } from "./testHelpers/backupHarness";

const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;
const NOW = Date.UTC(2026, 11, 1, 9, 0, 0);
const LIMITS: BackupLimits = { ...BACKUP_LIMITS };

let dbs: (SqlExecutor & { close(): void })[] = [];
beforeEach(() => {
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "g-1", audience: "test-client-id" });
  vi.spyOn(turso, "rotateAllTokens").mockResolvedValue(undefined);
  vi.spyOn(turso, "mintDeviceToken").mockResolvedValue("device-jwt");
  vi.spyOn(turso, "deleteAccountDatabase").mockResolvedValue(undefined);
});
afterEach(() => {
  for (const d of dbs) d.close();
  dbs = [];
  vi.restoreAllMocks();
});

interface World {
  db: SqlExecutor & { close(): void };
  kv: MemoryKV;
  bucket: MemoryBucket;
  env: Env;
  accountId: string;
  deviceId: string;
  now: number;
}

type Plan = "free" | "plus" | "cloud-null-tier" | "lapsed-1d" | "lapsed-31d" | "lapsed-free-row-1d";

/** A real-SQLite registry with one account, one approved Mac, a plan, an in-memory KV and bucket. */
async function world(plan: Plan = "plus", envOverrides: Partial<Env> = {}): Promise<World> {
  const db = realSqlExecutor();
  dbs.push(db);
  // deleteAccountRows deletes the account row before its devices; Turso does not enforce the foreign key.
  await db.execute("PRAGMA foreign_keys = OFF", []);
  const a = await accounts.getOrCreateAccount(db, "owner@example.com", "g-1", 1, "data-db", "https://data.test");
  const device = await accounts.enrollDevice(db, a.id, "mac-key", "approved", 2, "mac");
  const w = { now: NOW } as World;
  const set = (p: string, until: number | null, tier: string | null) =>
    db.execute("UPDATE account SET plan = ?, plan_until_unix_ms = ?, plan_tier = ? WHERE id = ?", [p, until, tier, a.id]);
  if (plan === "plus") await set("cloud", NOW + 20 * DAY, "plus");
  if (plan === "cloud-null-tier") await set("cloud", NOW + 20 * DAY, null);
  if (plan === "lapsed-1d") await set("cloud", NOW - DAY, "plus");
  if (plan === "lapsed-31d") await set("cloud", NOW - 31 * DAY, "plus");
  if (plan === "lapsed-free-row-1d") await set("free", NOW - DAY, null);
  const kv = new MemoryKV();
  const bucket = new MemoryBucket(() => w.now);
  Object.assign(w, {
    db,
    kv,
    bucket,
    accountId: a.id,
    deviceId: device.id,
    env: {
      GOOGLE_CLIENT_ID: "test-client-id",
      ALLOWED_GOOGLE_EMAILS: "owner@example.com",
      OPEN_SIGN_IN: "true", // the hosted relay: plans decide
      BACKUP_EMAILS: "owner@example.com", // the hosted rollout list fails closed when unset
      TURSO_PLATFORM_API_TOKEN: "t",
      TURSO_ORG_SLUG: "org",
      ENROLLMENT_HANDOFF: kv.asKv(),
      BACKUPS: bucket as never,
      ...envOverrides,
    } as Env,
  });
  return w;
}

const json = (body: unknown, path = "/x", method = "POST") => new Request(`https://example.com${path}`, { method, body: JSON.stringify(body) });
const authBody = (extra: object = {}, key = "mac-key") => ({ idToken: "t", devicePublicKey: key, ...extra });

async function begin(w: World, extra: object = {}, limits = LIMITS) {
  const res = await handleBackupBegin(json(authBody({ mode: "upload", ...extra })), w.env, w.db, w.now, limits);
  return { res, body: (await res.clone().json()) as Record<string, any> };
}

function bearer(path: string, token: string | null, method: string, bytes?: Uint8Array, headers: Record<string, string> = {}) {
  const h: Record<string, string> = { ...headers };
  if (token) h.authorization = `Bearer ${token}`;
  if (bytes) h["content-length"] = String(bytes.byteLength);
  return new Request(`https://example.com${path}`, { method, headers: h, body: (bytes as BodyInit | undefined) ?? null });
}
const bearerJson = (path: string, token: string, body: unknown) =>
  new Request(`https://example.com${path}`, { method: "POST", headers: { authorization: `Bearer ${token}` }, body: JSON.stringify(body) });

/** A whole successful upload through the real handlers; returns what a test needs next. */
async function uploadSnapshot(w: World, ids: number[], opts: { size?: number; limits?: BackupLimits; extra?: object; verify?: boolean } = {}) {
  const limits = opts.limits ?? LIMITS;
  const b = await begin(w, opts.extra ?? {}, limits);
  expect(b.res.status).toBe(200);
  const token = b.body.token as string;
  const chunkIds = ids.map(chunkId);
  const missing = await handleBackupMissing(bearerJson("/v1/backup/missing", token, { chunkIds }), w.env, w.db, w.now, limits);
  const need = ((await missing.json()) as { missing: string[] }).missing;
  for (const id of need) {
    const r = await handleBackupChunkPut(bearer(`/c`, token, "PUT", sealedBytes(opts.size ?? 100)), w.env, id, w.db, w.now, limits);
    expect(r.status).toBe(200);
  }
  const m = await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now, limits);
  expect(m.status).toBe(200);
  const c = await handleBackupCommit(bearerJson("/v1/backup/commit", token, { chunkIds }), w.env, w.db, w.now, limits);
  const commitBody = (await c.clone().json()) as Record<string, any>;
  if (opts.verify !== false && c.status === 200) {
    expect((await handleBackupVerify(bearerJson("/v1/backup/verify", token, {}), w.env, w.db, w.now)).status).toBe(200);
  }
  return { token, snapshot: b.body.snapshot_id as string, commit: c, commitBody, chunkIds };
}

// ---------------------------------------------------------------------------------------------
// Entitlement

it("backupAccess_matrix_free_plus_legacy_cloud_lapsed_1_day_lapsed_31_days", () => {
  const acct = (plan: "free" | "cloud", until: number | null) => ({ plan, planUntilUnixMs: until });
  expect(backupAccess(acct("free", null), NOW)).toBe("none"); // Free
  expect(backupAccess(acct("cloud", NOW + DAY), NOW)).toBe("full"); // Plus (tier is not read)
  expect(backupAccess(acct("cloud", NOW + DAY), NOW)).toBe("full"); // legacy Cloud, null tier: same answer
  expect(backupAccess(acct("cloud", NOW - DAY), NOW)).toBe("restore_only"); // lapsed 1 day
  expect(backupAccess(acct("free", NOW - DAY), NOW)).toBe("restore_only"); // the free row the webhook writes at the end
  expect(backupAccess(acct("cloud", NOW - 31 * DAY), NOW)).toBe("none"); // lapsed 31 days
  expect(backupAccess(acct("cloud", NOW - 30 * DAY + 1), NOW)).toBe("restore_only"); // the last millisecond of the grace
  expect(backupAccess(acct("cloud", NOW - 30 * DAY), NOW)).toBe("none");
  expect(backupAccess(acct("cloud", null), NOW)).toBe("none"); // a paid row with no period is not paid
});

it("begin_upload_per_plan_and_restore_grace", async () => {
  const cases: [Plan, number, number, string | undefined][] = [
    ["free", 403, 403, "free_plan"],
    ["plus", 200, 200, undefined],
    ["cloud-null-tier", 200, 200, undefined],
    ["lapsed-1d", 403, 200, "plan_ended"],
    ["lapsed-free-row-1d", 403, 200, "plan_ended"],
    ["lapsed-31d", 403, 403, "plan_ended"],
  ];
  for (const [plan, upload, restore, reason] of cases) {
    const w = await world(plan);
    const up = await begin(w);
    expect([plan, up.res.status]).toEqual([plan, upload]);
    if (upload === 403) expect(up.body).toMatchObject({ error: "backups_not_available", reason });
    const rs = await handleBackupBegin(json(authBody({ mode: "restore" })), w.env, w.db, w.now);
    expect([plan, rs.status]).toEqual([plan, restore]);
  }
});

it("a_revoked_device_a_runner_and_a_phone_are_refused", async () => {
  const w = await world("plus");
  await accounts.enrollDevice(w.db, w.accountId, "runner-key", "approved", 3, "cloud");
  await accounts.enrollDevice(w.db, w.accountId, "phone-key", "approved", 4, "ios");
  const gone = await accounts.enrollDevice(w.db, w.accountId, "old-key", "approved", 5, "mac");
  await accounts.revokeDevice(w.db, gone.id, 6);
  const as = async (key: string, path: (r: Request) => Promise<Response>) => path(json(authBody({ mode: "upload" }, key)));
  const begin_ = (r: Request) => handleBackupBegin(r, w.env, w.db, w.now);
  const revoked = await as("old-key", begin_);
  expect(revoked.status).toBe(403);
  expect(await revoked.json()).toEqual({ error: "device not approved" });
  const runner = await as("runner-key", begin_);
  expect([runner.status, await runner.json()]).toEqual([403, { error: "backups_not_for_runner" }]);
  const phone = await as("phone-key", begin_);
  expect([phone.status, await phone.json()]).toEqual([403, { error: "backups_computer_only" }]);
  // The runner is refused everywhere, a revoked device too; a phone may read status.
  expect((await as("runner-key", (r) => handleBackupStatus(r, w.env, w.db, w.now))).status).toBe(403);
  expect((await as("old-key", (r) => handleBackupStatus(r, w.env, w.db, w.now))).status).toBe(403);
  expect((await as("phone-key", (r) => handleBackupStatus(r, w.env, w.db, w.now))).status).toBe(200);
});

it("the_rollout_flag_empty_means_everyone_and_a_list_means_only_that_list", async () => {
  expect(backupRolledOut({}, "a@x.com")).toBe(true);
  expect(backupRolledOut({ BACKUP_EMAILS: "  " }, "a@x.com")).toBe(true);
  expect(backupRolledOut({ BACKUP_EMAILS: "b@x.com, A@X.com" }, "a@x.com")).toBe(true);
  expect(backupRolledOut({ BACKUP_EMAILS: "b@x.com" }, "a@x.com")).toBe(false);
  const w = await world("plus", { BACKUP_EMAILS: "someone@else.com" });
  const r = await begin(w);
  expect([r.res.status, r.body]).toEqual([403, { error: "backups_not_available", reason: "not_rolled_out" }]);
  const s = await handleBackupStatus(json(authBody()), w.env, w.db, w.now);
  expect(await s.json()).toMatchObject({ eligible: false, reason: "not_rolled_out" });
});

it("a_self_hosted_relay_has_no_plans_so_every_account_may_back_up_and_nothing_lapses", async () => {
  const w = await world("free", { OPEN_SIGN_IN: undefined });
  expect((await begin(w)).res.status).toBe(200);
  const s = (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, unknown>;
  expect(s).toMatchObject({ eligible: true, access: "full", reason: null });
  await uploadSnapshot(w, [1], { extra: { manual: true } });
  const r = await runBackupCron(w.db, { BACKUPS: w.bucket as never }, w.now + 400 * DAY, fetch, LIMITS);
  expect(r.lapsed).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
});

it("without_an_r2_binding_the_backup_routes_answer_503_and_status_says_unavailable", async () => {
  const w = await world("plus", { BACKUPS: undefined });
  const r = await begin(w);
  expect([r.res.status, r.body]).toEqual([503, { error: "backups_unavailable" }]);
  const s = (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, unknown>;
  expect(s).toMatchObject({ available: false, eligible: false });
});

// ---------------------------------------------------------------------------------------------
// Keys and sessions

it("keys_are_built_from_a_checked_account_and_can_never_leave_their_prefix", async () => {
  const good = chunkId(0xabc);
  expect(chunkKey("acct-1", good)).toBe(`a/acct-1/c/${good}`);
  expect(manifestKey("acct-1", "snap-1")).toBe("a/acct-1/m/snap-1");
  for (const bad of ["../acct-2", "acct-1/../acct-2", "a/b", "acct.1", "", "acct 1", "acct\u0000", "x".repeat(65), "..", "acct-1/"]) {
    expect(() => accountPrefix(bad), bad).toThrow();
    expect(() => chunkKey(bad, good), bad).toThrow();
    expect(() => manifestKey(bad, "s1"), bad).toThrow();
  }
  for (const bad of ["../x", "a/b", "short", good.toUpperCase(), `${good}/`, `${good}0`, "../../a/acct-2/c/" + good]) {
    expect(() => chunkKey("acct-1", bad), bad).toThrow();
  }
  for (const bad of ["../m", "a/b", "", "s.1"]) expect(() => manifestKey("acct-1", bad), bad).toThrow();

  // Through the handlers: a session for account A reaches only a/<A>/, whatever the path says.
  const w = await world("plus");
  const b = await begin(w);
  const token = b.body.token as string;
  const sneaky = `../../a/other-account/c/${chunkId(9)}`;
  const r = await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, sneaky, w.db, w.now);
  expect(r.status).toBe(400);
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(2), w.db, w.now)).status).toBe(200);
  expect(w.bucket.keys()).toEqual([`a/${w.accountId}/c/${chunkId(2)}`]);
  // Another account's object with the same chunk id is invisible to this session.
  w.bucket.seed(`a/other-account/c/${chunkId(3)}`);
  expect((await handleBackupChunkGet(bearer("/c", token, "GET"), w.env, chunkId(3), w.db, w.now)).status).toBe(404);
  for (const id of ["../other-account", "other/account"]) {
    expect((await handleBackupManifestGet(bearer("/m", token, "GET"), w.env, id, w.db, w.now)).status).toBe(400);
  }
});

it("a_missing_wrong_expired_or_wrong_mode_session_is_refused", async () => {
  const w = await world("plus");
  const up = (await begin(w)).body.token as string;
  const put = (token: string | null, now = w.now) => handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(1), w.db, now);
  expect((await put(null)).status).toBe(401);
  expect((await put("not-a-real-token-not-a-real-token")).status).toBe(401);
  expect((await put(`${up}x`)).status).toBe(401);
  expect((await put(up)).status).toBe(200);
  // Expired: the same token a little past the 6 hours.
  expect((await put(up, w.now + 6 * HOUR + 1)).status).toBe(401);
  // A restore session cannot upload, and an upload session cannot be used for a different mode's route.
  const restore = ((await (await handleBackupBegin(json(authBody({ mode: "restore" })), w.env, w.db, w.now)).json()) as { token: string }).token;
  const wrongMode = await put(restore);
  expect([wrongMode.status, await wrongMode.json()]).toEqual([403, { error: "session_mode" }]);
  // The session ends when its device is revoked or its account is claimed for deletion.
  await accounts.revokeDevice(w.db, w.deviceId, w.now);
  expect((await put(up)).status).toBe(401);
  const w2 = await world("plus");
  const t2 = (await begin(w2)).body.token as string;
  await accounts.claimForDeletion(w2.db, w2.accountId, w2.now);
  const gone = await handleBackupChunkPut(bearer("/c", t2, "PUT", sealedBytes(100)), w2.env, chunkId(1), w2.db, w2.now);
  expect(gone.status).toBe(401);
});

it("an_oversize_chunk_is_refused_before_it_is_read_and_a_wrong_length_is_refused_after", async () => {
  const w = await world("plus");
  const token = (await begin(w)).body.token as string;
  const id = chunkId(0xabc);
  const cap = BACKUP_LIMITS.maxObjectBytes;
  const big = await handleBackupChunkPut(bearer("/c", token, "PUT", new Uint8Array(cap + 1).fill(1)), w.env, id, w.db, w.now);
  expect([big.status, await big.json()]).toMatchObject([413, { error: "too_large" }]);
  // Exactly the limit is fine.
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(cap)), w.env, id, w.db, w.now)).status).toBe(200);
  w.bucket.objects.clear();
  // A declared length over the limit with no body read at all.
  const lie = bearer("/c", token, "PUT", undefined, { "content-length": String(cap + 1) });
  const arrayBuffer = vi.spyOn(lie, "arrayBuffer");
  expect((await handleBackupChunkPut(lie, w.env, id, w.db, w.now)).status).toBe(413);
  expect(arrayBuffer).not.toHaveBeenCalled();
  // No Content-Length: R2 needs a known length.
  const none = bearer("/c", token, "PUT", sealedBytes(100));
  none.headers.delete("content-length");
  expect((await handleBackupChunkPut(none, w.env, id, w.db, w.now)).status).toBe(411);
  // Declared 100 bytes but 200 arrive.
  const mismatch = bearer("/c", token, "PUT", sealedBytes(200), { "content-length": "100" });
  mismatch.headers.set("content-length", "100");
  expect((await handleBackupChunkPut(mismatch, w.env, id, w.db, w.now)).status).toBe(400);
  // Too short to be a sealed object, wrong format byte, malformed id.
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(10)), w.env, id, w.db, w.now)).status).toBe(400);
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100, 2)), w.env, id, w.db, w.now)).status).toBe(400);
  for (const bad of ["abc", id.toUpperCase(), id + "0"]) {
    expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, bad, w.db, w.now)).status).toBe(400);
  }
  expect(w.bucket.keys()).toEqual([]);
});

// ---------------------------------------------------------------------------------------------
// The upload path end to end

it("a_full_snapshot_round_trips_through_begin_put_commit_verify_list_and_restore", async () => {
  const w = await world("plus");
  const up = await uploadSnapshot(w, [1, 2, 3]);
  expect(up.commit.status).toBe(200);
  expect(up.commitBody).toMatchObject({ chunks: 3, bytes: 3 * 100 + 60, bytes_stored: 3 * 100 + 60 });

  const status = (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, any>;
  expect(status).toMatchObject({ eligible: true, access: "full", reason: null, last_backup_at: w.now, bytes_stored: 360, series: 1, account_id: w.accountId });

  const list = (await (await handleBackupSnapshots(json(authBody()), w.env, w.db, w.now)).json()) as { snapshots: { id: string }[] };
  expect(list.snapshots.map((s) => s.id)).toEqual([up.snapshot]);

  const restore = ((await (await handleBackupBegin(json(authBody({ mode: "restore" })), w.env, w.db, w.now)).json()) as { token: string }).token;
  const m = await handleBackupManifestGet(bearer("/m", restore, "GET"), w.env, up.snapshot, w.db, w.now);
  expect(new Uint8Array(await m.arrayBuffer())).toEqual(sealedBytes(60));
  const c = await handleBackupChunkGet(bearer("/c", restore, "GET"), w.env, chunkId(2), w.db, w.now);
  expect(new Uint8Array(await c.arrayBuffer())).toEqual(sealedBytes(100));
  // A restore session cannot write.
  expect((await handleBackupChunkPut(bearer("/c", restore, "PUT", sealedBytes(100)), w.env, chunkId(9), w.db, w.now)).status).toBe(403);
  // The uploads all landed under this account's prefix and nowhere else.
  expect(w.bucket.keys().every((k) => k.startsWith(accountPrefix(w.accountId)))).toBe(true);
});

it("a_second_begin_inside_20_hours_is_already_done_unless_manual", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  w.now += 3 * HOUR;
  const again = await begin(w);
  expect([again.res.status, again.body.error]).toEqual([409, "already_done"]);
  expect((await begin(w, { manual: true })).res.status).toBe(200);
  w.now += 18 * HOUR;
  expect((await begin(w)).res.status).toBe(200);
});

it("commit_fails_closed_on_a_missing_chunk_or_manifest_and_a_replay_is_refused", async () => {
  const w = await world("plus");
  const b = await begin(w);
  const token = b.body.token as string;
  const ids = [chunkId(1), chunkId(2)];
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, ids[0], w.db, w.now);
  const noManifest = await handleBackupCommit(bearerJson("/c", token, { chunkIds: [ids[0]] }), w.env, w.db, w.now);
  expect([noManifest.status, await noManifest.json()]).toEqual([409, { error: "manifest_missing" }]);
  // A failed commit leaves the session alive (it can retry); a new begin by the same computer takes over.
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(3), w.db, w.now)).status).toBe(200);
  const t2 = (await begin(w, { manual: true })).body.token as string;
  await handleBackupManifestPut(bearer("/m", t2, "PUT", sealedBytes(60)), w.env, w.db, w.now);
  const missing = await handleBackupCommit(bearerJson("/c", t2, { chunkIds: ids }), w.env, w.db, w.now);
  expect([missing.status, await missing.json()]).toEqual([409, { error: "missing_chunks", missing: [ids[1]] }]);
  expect((await w.db.execute("SELECT 1 FROM backup_snapshot", [])).length).toBe(0);
  const t3 = (await begin(w, { manual: true })).body.token as string;
  await handleBackupManifestPut(bearer("/m", t3, "PUT", sealedBytes(60)), w.env, w.db, w.now);
  await handleBackupChunkPut(bearer("/c", t3, "PUT", sealedBytes(100)), w.env, ids[1], w.db, w.now);
  expect((await handleBackupCommit(bearerJson("/c", t3, { chunkIds: ids }), w.env, w.db, w.now)).status).toBe(200);
  const replay = await handleBackupCommit(bearerJson("/c", t3, { chunkIds: ids }), w.env, w.db, w.now);
  // A repeated commit answers with the snapshot that already exists (it does not fail, and adds nothing).
  expect(replay.status).toBe(200);
  expect(await replay.json()).toMatchObject({ snapshot_id: (await w.db.execute("SELECT id FROM backup_snapshot", []))[0].id, already_committed: true });
  expect((await w.db.execute("SELECT COUNT(*) AS c FROM backup_snapshot", []))[0].c).toBe(1);
  // But the slot is closed, so a put on that session is refused.
  expect((await handleBackupChunkPut(bearer("/c", t3, "PUT", sealedBytes(100)), w.env, chunkId(9), w.db, w.now)).status).toBe(401);
  // Malformed ids never reach R2.
  for (const chunkIds of [["x"], "nope", [chunkId(0xabc).toUpperCase()], Array(BACKUP_LIMITS.maxChunksPerCall + 1).fill(chunkId(1))]) {
    expect((await handleBackupCommit(bearerJson("/c", t3, { chunkIds }), w.env, w.db, w.now)).status).toBe(400);
  }
});

it("only_a_verified_snapshot_counts_as_a_backup_and_is_listed", async () => {
  const w = await world("plus");
  const up = await uploadSnapshot(w, [1], { verify: false });
  expect(up.commit.status).toBe(200);
  const s = (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, unknown>;
  expect(s.last_backup_at).toBeNull();
  const list = (await (await handleBackupSnapshots(json(authBody()), w.env, w.db, w.now)).json()) as { snapshots: unknown[] };
  expect(list.snapshots).toEqual([]);
  w.now += HOUR;
  expect((await handleBackupVerify(bearerJson("/v", up.token, {}), w.env, w.db, w.now)).status).toBe(200);
  const s2 = (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, unknown>;
  expect(s2.last_backup_at).toBe(w.now);
});

it("a_fourth_computer_is_refused_until_one_series_has_been_idle_for_60_days", async () => {
  const w = await world("plus");
  for (const [i, key] of ["k2", "k3", "k4"].entries()) await accounts.enrollDevice(w.db, w.accountId, key, "approved", 10 + i, "mac");
  await w.db.execute("UPDATE account SET plan_until_unix_ms = ?", [NOW + 400 * DAY]);
  const beginAs = async (key: string) => (await handleBackupBegin(json(authBody({ mode: "upload" }, key)), w.env, w.db, w.now)).status;
  expect(await beginAs("mac-key")).toBe(200);
  w.now += DAY;
  expect(await beginAs("k2")).toBe(200);
  w.now += DAY;
  expect(await beginAs("k3")).toBe(200);
  w.now += DAY;
  expect(await beginAs("k4")).toBe(409);
  w.now += 60 * DAY;
  expect(await beginAs("k4")).toBe(200);
  expect((await w.db.execute("SELECT COUNT(*) AS c FROM backup_series", []))[0].c).toBe(3);
});

it("missing_reports_an_absent_chunk_and_an_old_unreferenced_one_the_collector_may_take", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2]); // chunks 1 and 2 are referenced
  w.bucket.seed(chunkKey(w.accountId, chunkId(3)), 40, w.now); // fresh, unreferenced
  w.bucket.seed(chunkKey(w.accountId, chunkId(4)), 40, w.now - 45 * HOUR); // old, unreferenced: GC-eligible soon
  w.now += 30 * DAY;
  await w.db.execute("UPDATE account SET plan_until_unix_ms = ?", [w.now + DAY]);
  const token = (await begin(w, { manual: true })).body.token as string;
  const r = await handleBackupMissing(bearerJson("/m", token, { chunkIds: [1, 2, 3, 4, 5].map(chunkId) }), w.env, w.db, w.now);
  // At 30 days everything unreferenced is old; referenced chunks stay "present" however old.
  expect(((await r.json()) as { missing: string[] }).missing).toEqual([3, 4, 5].map(chunkId));
});

// ---------------------------------------------------------------------------------------------
// Caps

it("the_hard_cap_stops_begin_chunk_puts_and_commit_and_the_soft_cap_is_reported", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, softCapBytes: 500, hardCapBytes: 1000 };
  // Begin refuses an account already at the cap.
  await accounts.getOrCreateAccount(w.db, "owner@example.com", "g-1", 1, "data-db", "https://data.test");
  await w.db.execute("INSERT INTO backup_account (account_id, bytes_stored) VALUES (?, ?)", [w.accountId, 1000]);
  const full = await begin(w, {}, limits);
  expect([full.res.status, full.body.error]).toEqual([403, "backup_cap_reached"]);
  // Just under: allowed, with a budget of what is left, and the soft cap is flagged.
  await w.db.execute("UPDATE backup_account SET bytes_stored = 700 WHERE account_id = ?", [w.accountId]);
  const near = await begin(w, {}, limits);
  expect(near.res.status).toBe(200);
  expect(near.body).toMatchObject({ budget_bytes: 300, soft_cap_reached: true });
  // A session cannot put past its budget (best effort: the running count is in the session).
  const token = near.body.token as string;
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(200)), w.env, chunkId(1), w.db, w.now, limits)).status).toBe(200);
  const over = await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(200)), w.env, chunkId(2), w.db, w.now, limits);
  expect([over.status, await over.json()]).toEqual([403, { error: "backup_cap_reached" }]);

  // Commit is the hard check: the real total in the bucket, not the running count.
  const w2 = await world("plus");
  w2.bucket.seed(chunkKey(w2.accountId, chunkId(7)), 900, w2.now - 100 * DAY); // stored by another route or a lost update
  const b = await begin(w2, {}, { ...limits, hardCapBytes: 2000 });
  const t2 = b.body.token as string;
  await handleBackupChunkPut(bearer("/c", t2, "PUT", sealedBytes(100)), w2.env, chunkId(1), w2.db, w2.now, limits);
  await handleBackupManifestPut(bearer("/m", t2, "PUT", sealedBytes(60)), w2.env, w2.db, w2.now, limits);
  const refused = await handleBackupCommit(bearerJson("/c", t2, { chunkIds: [chunkId(1)] }), w2.env, w2.db, w2.now, { ...limits, hardCapBytes: 1000 });
  expect(refused.status).toBe(403);
  expect(((await refused.json()) as Record<string, unknown>).error).toBe("backup_cap_reached");
  expect((await w2.db.execute("SELECT 1 FROM backup_snapshot", [])).length).toBe(0);
  const t3 = (await begin(w2, { manual: true }, { ...limits, hardCapBytes: 2000 })).body.token as string;
  await handleBackupChunkPut(bearer("/c", t3, "PUT", sealedBytes(100)), w2.env, chunkId(1), w2.db, w2.now, limits);
  await handleBackupManifestPut(bearer("/m", t3, "PUT", sealedBytes(60)), w2.env, w2.db, w2.now, limits);
  const ok = await handleBackupCommit(bearerJson("/c", t3, { chunkIds: [chunkId(1)] }), w2.env, w2.db, w2.now, { ...limits, hardCapBytes: 2000 });
  expect(ok.status).toBe(200);
  expect(((await ok.json()) as Record<string, unknown>).soft_cap_reached).toBe(true);
  expect((await w2.db.execute("SELECT bytes_stored FROM backup_account WHERE account_id = ?", [w2.accountId]))[0].bytes_stored).toBe(900 + 100 + 60 + 60);
});

// ---------------------------------------------------------------------------------------------
// Garbage collection and retention

const countRows = async (w: World, table: string) => (await w.db.execute(`SELECT COUNT(*) AS c FROM ${table}`, []))[0].c as number;

it("gc_never_deletes_a_referenced_chunk_or_one_newer_than_48_hours", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2]);
  const key = (i: number) => chunkKey(w.accountId, chunkId(i));
  w.now += 100 * DAY; // everything uploaded so far is very old; the snapshot is still within retention? no: one snapshot always keeps
  w.bucket.seed(key(10), 40, w.now - 49 * HOUR); // old and unreferenced: goes
  w.bucket.seed(key(11), 40, w.now - 47 * HOUR); // unreferenced but under 48 hours: stays
  w.bucket.seed(key(12), 40, w.now - 48 * HOUR + 1); // one millisecond under: stays
  w.bucket.seed(`${accountPrefix(w.accountId)}notes/readme`, 40, w.now - 99 * DAY); // not a key this module wrote: never touched
  w.bucket.seed(manifestKey(w.accountId, "orphan-snapshot"), 40, w.now - 3 * DAY); // a manifest with no snapshot row, old: goes
  w.bucket.seed(`a/other-account/c/${chunkId(1)}`, 40, w.now - 99 * DAY); // another account: never listed
  const deleted = await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS);
  expect(deleted).toBe(2);
  expect(w.bucket.keys()).toEqual(
    [key(1), key(2), key(11), key(12), `${accountPrefix(w.accountId)}notes/readme`, manifestKey(w.accountId, (await w.db.execute("SELECT id FROM backup_snapshot", []))[0].id as string), "a/other-account/c/" + chunkId(1)].sort(),
  );
  // bytes_stored is recomputed from what is really there.
  const stored = (await w.db.execute("SELECT bytes_stored FROM backup_account WHERE account_id = ?", [w.accountId]))[0].bytes_stored;
  expect(stored).toBe(100 + 100 + 60 + 40 + 40 + 40 - 0);
});

it("gc_keeps_a_chunk_that_a_snapshot_committed_while_the_listing_ran_references", async () => {
  const w = await world("plus");
  const id = chunkKey(w.accountId, chunkId(5));
  w.bucket.seed(id, 100, w.now - 10 * DAY); // old and, at listing time, unreferenced
  const b = await begin(w);
  const token = b.body.token as string;
  await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now);
  // The commit lands after GC has listed, before it deletes.
  w.bucket.afterList = async () => {
    const r = await handleBackupCommit(bearerJson("/c", token, { chunkIds: [chunkId(5)] }), w.env, w.db, w.now);
    expect(r.status).toBe(200);
  };
  expect(await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS)).toBe(0);
  expect(w.bucket.keys()).toContain(id);
});

it("gc_applies_retention_per_series_and_removes_the_manifests_it_drops_and_keeps_shared_chunks", async () => {
  const w = await world("plus");
  // 20 days of dailies, each with a shared chunk 1 and its own chunk.
  for (let d = 0; d < 20; d++) {
    w.now = NOW + d * DAY;
    await uploadSnapshot(w, [1, 100 + d], { extra: { manual: true } });
  }
  w.now = NOW + 19 * DAY + 10 * HOUR;
  // More than 14 daily + the weeklies/monthlies the window reaches; compute what retention should keep.
  const before = await countRows(w, "backup_snapshot");
  expect(before).toBe(20);
  await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS);
  const after = await countRows(w, "backup_snapshot");
  expect(after).toBeLessThan(20);
  // The 14 newest days survive; whatever was dropped has no manifest left, and its own chunk goes once old enough.
  const kept = (await w.db.execute("SELECT id, created_at_unix_ms FROM backup_snapshot ORDER BY created_at_unix_ms DESC", [])) as { id: string; created_at_unix_ms: number }[];
  expect(kept.slice(0, 14).map((k) => k.created_at_unix_ms)).toEqual(Array.from({ length: 14 }, (_, i) => NOW + (19 - i) * DAY));
  const manifests = w.bucket.keys().filter((k) => k.includes("/m/"));
  expect(manifests.length).toBe(after);
  expect(w.bucket.keys()).toContain(chunkKey(w.accountId, chunkId(1))); // shared chunk is still referenced
  // A dropped snapshot's private chunk is deleted by the same pass when it is old enough (all of them are).
  const referenced = new Set((await w.db.execute("SELECT chunk_ids FROM backup_snapshot", [])).flatMap((r) => (r.chunk_ids as string).match(/.{64}/g) ?? []));
  for (const k of w.bucket.keys().filter((k) => k.includes("/c/"))) expect(referenced.has(k.split("/c/")[1])).toBe(true);
});

it("gc_drops_abandoned_unverified_snapshots_and_expired_before_restore_ones_only", async () => {
  const w = await world("plus");
  const unverified = await uploadSnapshot(w, [1], { verify: false });
  w.now += HOUR;
  const before = await uploadSnapshot(w, [2], { extra: { kind: "before_restore", manual: true } });
  expect(before.commit.status).toBe(200);
  w.now += 10 * DAY;
  await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS);
  const ids = (await w.db.execute("SELECT id FROM backup_snapshot", [])).map((r) => r.id);
  expect(ids).toEqual([before.snapshot]); // unverified (older than 48h) gone; the before-restore one is kept 30 days
  expect(ids).not.toContain(unverified.snapshot);
  w.now += 25 * DAY;
  await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS);
  expect(await countRows(w, "backup_snapshot")).toBe(0);
  expect(w.bucket.keys()).toEqual([]);
});

it("gc_deletes_in_batches_of_1000_keys_per_call", async () => {
  const w = await world("plus");
  await w.db.execute("INSERT INTO backup_account (account_id, bytes_stored) VALUES (?, 1)", [w.accountId]);
  for (let i = 0; i < 2500; i++) w.bucket.seed(chunkKey(w.accountId, chunkId(1000 + i)), 30, w.now - 5 * DAY);
  const deleted = await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS);
  expect(deleted).toBe(2500);
  expect(w.bucket.deleteCalls).toEqual([1000, 1000, 500]);
  expect(w.bucket.keys()).toEqual([]);
});

it("the_cron_gc_step_visits_a_bounded_number_of_accounts_least_recently_collected_first", async () => {
  const w = await world("plus");
  for (const id of ["acct-a", "acct-b", "acct-c"]) {
    await w.db.execute("INSERT INTO backup_account (account_id, bytes_stored, last_gc_at_unix_ms) VALUES (?, 10, ?)", [id, id === "acct-a" ? 300 : id === "acct-b" ? 100 : 200]);
    w.bucket.seed(`a/${id}/c/${chunkId(1)}`, 10, 5);
  }
  const r = await runGc(w.db, w.bucket, w.now, { ...LIMITS, gcAccountsPerRun: 2 });
  expect(r).toEqual({ accounts: 2, deleted: 2 });
  expect(w.bucket.keys()).toEqual([`a/acct-a/c/${chunkId(1)}`]); // b then c went first; a waits for the next run
});

// ---------------------------------------------------------------------------------------------
// Purge queue, account delete, reset

it("a_purge_continues_across_runs_and_sweeps_twice", async () => {
  const w = await world("plus");
  await w.db.execute("INSERT INTO backup_account (account_id) VALUES (?)", ["gone-account"]);
  for (let i = 0; i < 2500; i++) w.bucket.seed(`a/gone-account/c/${chunkId(i)}`, 30);
  w.bucket.seed(`a/other-account/c/${chunkId(1)}`, 30);
  await w.db.execute("INSERT INTO backup_purge (account_id, kind, due_at_unix_ms, sweeps_left, created_at_unix_ms) VALUES ('gone-account', 'account', ?, 2, ?)", [w.now, w.now]);
  const small: BackupLimits = { ...LIMITS, purgeBatchesPerRun: 1 };
  const left = async () => w.bucket.keys().filter((k) => k.startsWith("a/gone-account/")).length;
  expect(await runPurges(w.db, w.bucket, w.now, small)).toBe(0);
  expect(await left()).toBe(1500);
  expect(await runPurges(w.db, w.bucket, w.now, small)).toBe(0);
  expect(await left()).toBe(500);
  expect(await runPurges(w.db, w.bucket, w.now, small)).toBe(0);
  expect(await left()).toBe(0);
  expect(await countRows(w, "backup_purge")).toBe(1); // still queued: the prefix has to be seen empty, once
  // The row is not due again until the sweep gap, and a session that was open at deletion can add objects.
  expect(await runPurges(w.db, w.bucket, w.now + 1, BACKUP_LIMITS)).toBe(0);
  expect(await countRows(w, "backup_purge")).toBe(1);
  w.bucket.seed(`a/gone-account/c/${chunkId(99)}`, 30, w.now + HOUR);
  const later = w.now + 8 * HOUR;
  expect(await left()).toBe(1);
  expect(await runPurges(w.db, w.bucket, later, BACKUP_LIMITS)).toBe(1); // the second sweep empties the straggler and finishes
  expect(await left()).toBe(0);
  expect(await countRows(w, "backup_purge")).toBe(0);
  expect(w.bucket.keys()).toEqual([`a/other-account/c/${chunkId(1)}`]); // another account is never touched
});

it("deleting_an_account_queues_the_right_purge_clears_its_backup_rows_and_the_cron_empties_the_prefix", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2]);
  await handleRecoveryPut(json(authBody({ blob: btoa(String.fromCharCode(1, ...new Array(60).fill(5))), verifierPublicKey: btoa(String.fromCharCode(...new Array(32).fill(9))), version: 1 })), w.env, w.db, w.now);
  w.bucket.seed(`a/someone-else/c/${chunkId(1)}`);
  expect(w.bucket.keys().filter((k) => k.startsWith(accountPrefix(w.accountId))).length).toBe(3);
  await accounts.claimForDeletion(w.db, w.accountId, w.now);
  const before = Date.now();
  await deleteAccount(w.db, w.env, { id: w.accountId }, fetch);
  const purges = await w.db.execute("SELECT account_id, kind, due_at_unix_ms, sweeps_left FROM backup_purge", []);
  expect(purges).toEqual([{ account_id: w.accountId, kind: "account", due_at_unix_ms: expect.any(Number), sweeps_left: 2 }]);
  expect(purges[0].due_at_unix_ms).toBeGreaterThanOrEqual(before);
  expect(purges[0].due_at_unix_ms).toBeLessThanOrEqual(Date.now());
  for (const t of ["backup_account", "backup_snapshot", "backup_series", "backup_challenge", "account", "device"]) expect(await countRows(w, t), t).toBe(0);
  // A second delete (a retried deletion) does not queue a second purge.
  await deleteAccount(w.db, w.env, { id: w.accountId }, fetch);
  expect(await countRows(w, "backup_purge")).toBe(1);
  await runPurges(w.db, w.bucket, Math.max(w.now, Date.now()), LIMITS); // the purge is due at the real clock
  expect(w.bucket.keys()).toEqual([`a/someone-else/c/${chunkId(1)}`]);
});

it("an_account_that_never_used_backups_queues_no_purge_on_delete", async () => {
  const w = await world("free");
  await accounts.claimForDeletion(w.db, w.accountId, w.now);
  await deleteAccount(w.db, w.env, { id: w.accountId }, fetch);
  expect(await countRows(w, "backup_purge")).toBe(0);
});

it("a_reset_retires_the_snapshots_and_the_recovery_blob_and_queues_a_30_day_purge_that_leaves_new_backups_alone", async () => {
  const w = await world("plus");
  const keys = await recoveryKeypair();
  const blob = btoa(String.fromCharCode(1, ...new Array(60).fill(5)));
  expect((await handleRecoveryPut(json(authBody({ blob, verifierPublicKey: keys.publicKey, version: 1 })), w.env, w.db, w.now)).status).toBe(200);
  const old = await uploadSnapshot(w, [1, 2]);
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  // Hidden from restore at once, recovery refused, new uploads start a new series.
  const list = (await (await handleBackupSnapshots(json(authBody()), w.env, w.db, w.now)).json()) as { snapshots: unknown[] };
  expect(list.snapshots).toEqual([]);
  const row = (await w.db.execute("SELECT recovery_blob, verifier_public_key FROM backup_account WHERE account_id = ?", [w.accountId]))[0];
  expect(row).toEqual({ recovery_blob: null, verifier_public_key: null });
  expect(await countRows(w, "backup_series")).toBe(0);
  expect((await handleRecoveryChallenge(json(authBody()), w.env, w.db, w.now)).status).toBe(404);
  const purges = await w.db.execute("SELECT account_id, kind, due_at_unix_ms, sweeps_left FROM backup_purge", []);
  expect(purges).toEqual([{ account_id: w.accountId, kind: "retired", due_at_unix_ms: w.now + 30 * DAY, sweeps_left: 1 }]);
  // Idempotent: a retried reset queues nothing more.
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  expect(await countRows(w, "backup_purge")).toBe(1);

  // Before the 30 days nothing is deleted. A new backup made under the new key meanwhile survives the purge.
  w.now += 5 * DAY;
  const fresh = await uploadSnapshot(w, [50], { extra: { manual: true } });
  expect(await runPurges(w.db, w.bucket, w.now, LIMITS)).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(2);
  w.now += 26 * DAY;
  expect(await runPurges(w.db, w.bucket, w.now, LIMITS)).toBe(1);
  const left = (await w.db.execute("SELECT id FROM backup_snapshot", [])).map((r) => r.id);
  expect(left).toEqual([fresh.snapshot]);
  expect(w.bucket.keys()).not.toContain(manifestKey(w.accountId, old.snapshot));
  expect(w.bucket.keys()).toContain(manifestKey(w.accountId, fresh.snapshot));
  // The old chunks are now unreferenced and old: the next GC pass takes them, never the new one.
  await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS);
  expect(w.bucket.keys().filter((k) => k.includes("/c/"))).toEqual([chunkKey(w.accountId, chunkId(50))]);
});

// ---------------------------------------------------------------------------------------------
// Lapse and warnings

it("a_plan_lapsed_over_30_days_loses_its_hosted_snapshots_but_keeps_the_recovery_blob_and_29_days_loses_nothing", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await handleRecoveryPut(json(authBody({ blob: btoa(String.fromCharCode(1, ...new Array(60).fill(5))), verifierPublicKey: btoa(String.fromCharCode(...new Array(32).fill(9))), version: 1 })), w.env, w.db, w.now);
  const until = NOW + 20 * DAY;
  expect(await runLapseDeletion(w.db, until + 29 * DAY, LIMITS)).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
  // Resubscribing within the window keeps everything: a paid row with a future period is untouched.
  expect(await runLapseDeletion(w.db, until - DAY, LIMITS)).toBe(0);
  const later = until + 31 * DAY;
  w.now = later;
  expect(await runLapseDeletion(w.db, later, LIMITS)).toBe(1);
  expect(await countRows(w, "backup_snapshot")).toBe(0);
  expect(await countRows(w, "backup_series")).toBe(0);
  expect((await w.db.execute("SELECT recovery_blob FROM backup_account", []))[0].recovery_blob).not.toBeNull();
  const r = await runBackupCron(w.db, { BACKUPS: w.bucket as never }, later, fetch, LIMITS);
  expect(r.gcDeleted).toBe(2); // the chunk and the manifest, now unreferenced and old
  expect(w.bucket.keys()).toEqual([]);
});

it("warning_emails_go_once_per_gap_and_once_per_lapse_through_the_injected_fetcher", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  const sent: string[] = [];
  const fetcher = (async (_url: string, init: RequestInit) => {
    sent.push((JSON.parse(String(init.body)) as { subject: string }).subject);
    return new Response("{}", { status: 200 });
  }) as unknown as typeof fetch;
  const run = (at: number) => runWarnings(w.db, "re_test", at, fetcher, LIMITS);
  await w.db.execute("UPDATE account SET plan_until_unix_ms = ?", [NOW + 400 * DAY]);
  expect(await run(w.now + 6 * DAY)).toBe(0);
  expect(await run(w.now + 7 * DAY)).toBe(1);
  expect(await run(w.now + 8 * DAY)).toBe(0); // once
  expect(await run(w.now + 30 * DAY)).toBe(1); // and once more at 30
  expect(await run(w.now + 31 * DAY)).toBe(0);
  expect(sent).toEqual(["Your Whimbrel backup is a week old", "Your Whimbrel backup is a month old"]);
  // A new verified backup resets the gap: a week later it warns again.
  w.now += 40 * DAY;
  const second = await uploadSnapshot(w, [2], { extra: { manual: true } });
  expect(second.commit.status).toBe(200);
  expect(await run(w.now + 6 * DAY)).toBe(0);
  expect(await run(w.now + 7 * DAY)).toBe(1);
  // A lapse: one mail at the start, one in the last 7 days, none again.
  await w.db.execute("UPDATE account SET plan = 'free', plan_until_unix_ms = ?, plan_tier = NULL WHERE id = ?", [NOW - DAY, w.accountId]);
  sent.length = 0;
  expect(await run(NOW)).toBe(1);
  expect(await run(NOW + DAY)).toBe(0);
  expect(await run(NOW - DAY + 24 * DAY)).toBe(1);
  expect(await run(NOW - DAY + 26 * DAY)).toBe(0);
  expect(sent[0]).toBe("Your Whimbrel backups are kept for 30 days");
  expect(sent[1]).toMatch(/^Your Whimbrel backups will be deleted on December 30, 2026$/);
  // Without a key nothing is sent and nothing is stamped (the cron simply does not run the step).
  const none = await runBackupCron(w.db, { BACKUPS: w.bucket as never }, NOW, fetcher, LIMITS);
  expect(none.warned).toBe(0);
});

it("a_free_account_with_an_end_date_still_ahead_is_a_trial_or_gift_with_full_backup_access", async () => {
  expect(backupAccess({ plan: "free", planUntilUnixMs: NOW + DAY }, NOW)).toBe("full");
  expect(backupAccess({ plan: "free", planUntilUnixMs: NOW }, NOW)).toBe("restore_only");
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await w.db.execute("UPDATE account SET plan = 'free', plan_tier = NULL, plan_until_unix_ms = ?", [NOW + 400 * DAY]);
  expect((await begin(w, { manual: true })).res.status).toBe(200);
  // Warned as a paying account is (a week without a backup), never as one whose plan ended.
  const sent: string[] = [];
  const fetcher = (async (_url: string, init: RequestInit) => {
    sent.push((JSON.parse(String(init.body)) as { subject: string }).subject);
    return new Response("{}", { status: 200 });
  }) as unknown as typeof fetch;
  expect(await runWarnings(w.db, "re_test", NOW + 8 * DAY, fetcher, LIMITS)).toBe(1);
  expect(sent).toEqual(["Your Whimbrel backup is a week old"]);
});

it("backups_are_said_to_be_deleted_only_once_the_nightly_job_has_removed_them", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  w.now = NOW + 60 * DAY; // 40 days after the plan ended
  const message = async () => ((await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as { message: string }).message;
  expect(await message()).toBe("Your plan ended more than 30 days ago, so your hosted backups are scheduled for deletion.");
  expect(await runLapseDeletion(w.db, w.now, LIMITS)).toBe(1);
  expect(await message()).toBe("Your plan ended more than 30 days ago, so your hosted backups were deleted.");
});

it("a_failed_send_is_not_stamped_so_it_is_retried", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  vi.spyOn(console, "error").mockImplementation(() => {});
  const refuse = (async () => new Response("no", { status: 500 })) as unknown as typeof fetch;
  expect(await runWarnings(w.db, "re_test", w.now + 8 * DAY, refuse, LIMITS)).toBe(0);
  const ok = (async () => new Response("{}", { status: 200 })) as unknown as typeof fetch;
  expect(await runWarnings(w.db, "re_test", w.now + 9 * DAY, ok, LIMITS)).toBe(1);
});

// ---------------------------------------------------------------------------------------------
// Accounts in UNLIMITED_EMAILS

// Spelled unlike the stored address, so case and spaces are matched the same way in code and in SQL.
const LISTED = " someone@else.test , Owner@Example.COM ";

const setUntil = (w: World, until: number | null) =>
  w.db.execute("UPDATE account SET plan = 'free', plan_tier = NULL, plan_until_unix_ms = ?", [until]);

function subjects() {
  const sent: string[] = [];
  const fetcher = (async (_url: string, init: RequestInit) => {
    sent.push((JSON.parse(String(init.body)) as { subject: string }).subject);
    return new Response("{}", { status: 200 });
  }) as unknown as typeof fetch;
  return { sent, fetcher };
}

it("a_listed_account_has_full_backup_access_whatever_its_end_date", async () => {
  const w = await world("plus", { UNLIMITED_EMAILS: LISTED });
  for (const until of [null, NOW - DAY, NOW - 31 * DAY]) {
    await setUntil(w, until);
    expect((await begin(w, { manual: true })).res.status).toBe(200);
    const res = await handleBackupStatus(json(authBody()), w.env, w.db, NOW, LIMITS);
    const body = (await res.json()) as Record<string, unknown>;
    expect(body.access).toBe("full");
    expect(body.restorable_until).toBeNull();
  }
});

it("lapse_deletion_never_picks_a_listed_account_and_listed_ones_do_not_use_up_the_run", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, NOW - 31 * DAY);
  expect(await runLapseDeletion(w.db, NOW, LIMITS, LISTED)).toBe(0);
  const viaCron = await runBackupCron(w.db, { BACKUPS: w.bucket as never, OPEN_SIGN_IN: "true", UNLIMITED_EMAILS: LISTED }, NOW, fetch, LIMITS);
  expect(viaCron.lapsed).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);

  // The listed account comes first by row and by id. With one account a run, the unlisted one behind it
  // still goes, which it would not if listed accounts were dropped after the LIMIT.
  await w.db.execute("INSERT INTO account (id, email, google_sub, created_at_unix_ms, data_db_name, data_db_url, plan, plan_until_unix_ms) SELECT 'zzzz-other', 'other@example.com', 'g-other', created_at_unix_ms, data_db_name, data_db_url, 'free', ? FROM account WHERE id = ?", [NOW - 31 * DAY, w.accountId]);
  await w.db.execute("INSERT INTO backup_account (account_id) VALUES ('zzzz-other')", []);
  await w.db.execute("INSERT INTO backup_series (account_id, id, created_at_unix_ms, last_upload_at_unix_ms) VALUES ('zzzz-other', 's-other', 1, 1)", []);
  expect(await runLapseDeletion(w.db, NOW, { ...LIMITS, lapseAccountsPerRun: 1 }, LISTED)).toBe(1);
  expect((await w.db.execute("SELECT COUNT(*) AS n FROM backup_series WHERE account_id = 'zzzz-other'", []))[0].n).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
});

it("a_listed_account_gets_the_week_and_month_mails_and_never_a_plan_ended_one", async () => {
  for (const until of [null, NOW - DAY]) {
    const w = await world("plus");
    await uploadSnapshot(w, [1]);
    await setUntil(w, until);
    const { sent, fetcher } = subjects();
    const run = (at: number) => runWarnings(w.db, "re_test", at, fetcher, LIMITS, LISTED);
    expect(await run(w.now)).toBe(0);
    expect(await run(w.now + 8 * DAY)).toBe(1);
    expect(await run(w.now + 31 * DAY)).toBe(1);
    expect(sent).toEqual(["Your Whimbrel backup is a week old", "Your Whimbrel backup is a month old"]);
  }
});

it("a_listed_free_account_with_no_end_date_completes_a_whole_upload", async () => {
  const w = await world("free", { UNLIMITED_EMAILS: LISTED });
  const up = await uploadSnapshot(w, [1]);
  expect(up.commit.status).toBe(200);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
});

it("a_listed_account_in_its_grace_days_does_not_take_the_warning_slot_from_the_next_one", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, NOW - DAY);
  await w.db.execute("INSERT INTO account (id, email, google_sub, created_at_unix_ms, data_db_name, data_db_url, plan, plan_until_unix_ms) SELECT 'zzzz-other', 'other@example.com', 'g-other', created_at_unix_ms, data_db_name, data_db_url, 'free', ? FROM account WHERE id = ?", [NOW - DAY, w.accountId]);
  await w.db.execute("INSERT INTO backup_account (account_id) VALUES ('zzzz-other')", []);
  const cols = (await w.db.execute("SELECT name FROM pragma_table_info('backup_snapshot')", [])).map((c) => c.name as string);
  const picked = cols.map((c) => (c === "id" ? "'snap-other'" : c === "account_id" ? "'zzzz-other'" : c)).join(", ");
  await w.db.execute(`INSERT INTO backup_snapshot (${cols.join(", ")}) SELECT ${picked} FROM backup_snapshot WHERE account_id = ?`, [w.accountId]);
  const { sent, fetcher } = subjects();
  // The listed account has nothing due (its backup is new), so the one mail of this run is the other account's.
  expect(await runWarnings(w.db, "re_test", NOW, fetcher, { ...LIMITS, warnAccountsPerRun: 1 }, LISTED)).toBe(1);
  expect(sent).toEqual(["Your Whimbrel backups are kept for 30 days"]);
});

it("a_listed_address_sqlite_cannot_normalize_keeps_its_backups", async () => {
  // SQLite's LOWER changes only A to Z and its TRIM removes only spaces; the code's matching does more.
  for (const [stored, listed] of [["JOS\u00c9@example.com", "jos\u00e9@example.com"], ["\towner@example.com\u00a0", "owner@example.com"]]) {
    const w = await world("plus");
    await uploadSnapshot(w, [1]);
    await setUntil(w, NOW - 31 * DAY);
    await w.db.execute("UPDATE account SET email = ?", [stored]);
    expect(await runLapseDeletion(w.db, NOW, LIMITS, listed)).toBe(0);
    expect(await countRows(w, "backup_snapshot")).toBe(1);
  }
});

it("an_empty_unlimited_list_matches_nobody", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, NOW - 31 * DAY);
  expect(backupAccessFor({ OPEN_SIGN_IN: "true", UNLIMITED_EMAILS: " , " }, { email: "owner@example.com", plan: "free", planUntilUnixMs: null }, NOW)).toBe("none");
  expect(await runLapseDeletion(w.db, NOW, LIMITS, "  ")).toBe(1);
});

// ---------------------------------------------------------------------------------------------
// Notice for accounts taken off UNLIMITED_EMAILS

const GRACE = BACKUP_LIMITS.lapseGraceMs;

const cron = (w: World, at: number, list: string, fetcher: typeof fetch = fetch) =>
  runBackupCron(w.db, { BACKUPS: w.bucket as never, OPEN_SIGN_IN: "true", UNLIMITED_EMAILS: list, RESEND_API_KEY: "re_test" }, at, fetcher, LIMITS);

const statusAt = async (w: World, at: number) =>
  (await (await handleBackupStatus(json(authBody()), w.env, w.db, at, LIMITS)).json()) as { access: string; restorable_until: number | null };

/** A listed account with a backup, its plan long ended, marked by one run and then taken off the list at NOW. */
async function removedWorld(until = NOW - 100 * DAY) {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, until);
  await cron(w, NOW - DAY, LISTED, subjects().fetcher);
  return w;
}

it("a_removed_account_keeps_restore_and_its_backups_for_exactly_30_days_and_is_mailed_twice", async () => {
  const w = await removedWorld();
  // Before any run has seen the removal: restore only, not "none".
  expect((await statusAt(w, NOW)).access).toBe("restore_only");
  const { sent, fetcher } = subjects();
  expect((await cron(w, NOW, "", fetcher)).lapsed).toBe(0);
  expect(await statusAt(w, NOW)).toMatchObject({ access: "restore_only", restorable_until: NOW + GRACE });
  await cron(w, NOW + DAY, "", fetcher);
  expect(sent).toEqual(["Your Whimbrel backups are kept for 30 days"]);
  await cron(w, NOW + GRACE - 6 * DAY, "", fetcher);
  await cron(w, NOW + GRACE - 5 * DAY, "", fetcher);
  expect(sent.length).toBe(2);
  expect(sent[1]).toMatch(/^Your Whimbrel backups will be deleted on /);
  expect((await statusAt(w, NOW + GRACE - 1)).access).toBe("restore_only");
  expect((await cron(w, NOW + GRACE - 1, "", fetcher)).lapsed).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
  expect((await statusAt(w, NOW + GRACE)).access).toBe("none");
  expect((await cron(w, NOW + GRACE, "", fetcher)).lapsed).toBe(1);
  expect(await countRows(w, "backup_snapshot")).toBe(0);
});

it("mail_stamps_from_before_the_removal_do_not_silence_the_new_mails", async () => {
  const w = await removedWorld();
  await w.db.execute("UPDATE backup_account SET lapse_notified_at_unix_ms = ?, lapse_final_notified_at_unix_ms = ?", [NOW - 99 * DAY, NOW - 75 * DAY]);
  const { sent, fetcher } = subjects();
  await cron(w, NOW, "", fetcher);
  await cron(w, NOW + GRACE - 6 * DAY, "", fetcher);
  expect(sent.length).toBe(2);
});

it("listing_again_or_renewing_cancels_the_removal", async () => {
  const w = await removedWorld();
  await cron(w, NOW, "", subjects().fetcher);
  await cron(w, NOW + 10 * DAY, LISTED, subjects().fetcher);
  expect((await cron(w, NOW + 100 * DAY, LISTED, subjects().fetcher)).lapsed).toBe(0);
  // Removed a second time: 30 days again, from the run that sees it.
  await cron(w, NOW + 101 * DAY, "", subjects().fetcher);
  expect((await cron(w, NOW + 101 * DAY + GRACE - 1, "", subjects().fetcher)).lapsed).toBe(0);
  // A renewal: the lapse counts from the new end date.
  await setUntil(w, NOW + 200 * DAY);
  expect((await statusAt(w, NOW + 150 * DAY)).access).toBe("full");
  expect((await cron(w, NOW + 200 * DAY + GRACE - 1, "", subjects().fetcher)).lapsed).toBe(0);
  expect((await cron(w, NOW + 200 * DAY + GRACE, "", subjects().fetcher)).lapsed).toBe(1);
});

it("a_removed_account_with_no_end_date_keeps_its_backups", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, null);
  await cron(w, NOW - DAY, LISTED);
  await cron(w, NOW, "");
  expect((await cron(w, NOW + 400 * DAY, "")).lapsed).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
});

it("nothing_is_deleted_when_the_list_cannot_be_recorded", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, NOW - 100 * DAY);
  await w.db.execute("DROP TABLE backup_listed", []);
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(console, "warn").mockImplementation(() => {});
  expect((await cron(w, NOW, "", subjects().fetcher)).lapsed).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
  expect(error).toHaveBeenCalledWith("backup cron: listed failed", expect.anything());
  // Before the migration the routes answer as they did.
  expect((await statusAt(w, NOW)).access).toBe("none");
});

it("a_run_that_cannot_write_the_marks_deletes_nothing_even_where_deletion_would_work", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, NOW - 100 * DAY);
  const real = w.db;
  const broken = { ...real, batch: real.batch.bind(real), execute: (sql: string, params: unknown[]) => (sql.startsWith("UPDATE backup_listed") ? Promise.reject(new Error("write refused")) : real.execute(sql, params)) };
  vi.spyOn(console, "error").mockImplementation(() => {});
  expect((await cron({ ...w, db: broken as World["db"] }, NOW, "", subjects().fetcher)).lapsed).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
  expect((await cron(w, NOW, "", subjects().fetcher)).lapsed).toBe(1);
});

it("deleting_an_account_removes_its_mark", async () => {
  const w = await removedWorld();
  await accounts.deleteAccountRows(w.db, w.accountId);
  expect(await countRows(w, "backup_listed")).toBe(0);
});

it("an_address_sqlite_cannot_normalize_is_marked_and_given_the_same_notice", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await setUntil(w, NOW - 100 * DAY);
  await w.db.execute("UPDATE account SET email = ?", ["JOS\u00c9@example.com"]);
  await cron(w, NOW - DAY, "jos\u00e9@example.com");
  expect(await countRows(w, "backup_listed")).toBe(1);
  expect((await cron(w, NOW, "", subjects().fetcher)).lapsed).toBe(0);
  expect((await cron(w, NOW + GRACE, "", subjects().fetcher)).lapsed).toBe(1);
});

it("lapse_deletion_only_ever_picks_an_account_whose_access_is_none", async () => {
  const w = await world("plus");
  const env = { OPEN_SIGN_IN: "true" };
  let picked = 0;
  for (const until of [NOW - GRACE - 1, NOW - GRACE, NOW - GRACE + 1, NOW, NOW + DAY, null]) {
    for (const mark of ["no row", null, NOW - GRACE - 1, NOW - GRACE, NOW - GRACE + 1, NOW]) {
      for (const list of ["", LISTED]) {
        await setUntil(w, until);
        await w.db.execute("DELETE FROM backup_listed", []);
        if (mark !== "no row") await w.db.execute("INSERT INTO backup_listed (account_id, removed_at_unix_ms) VALUES (?, ?)", [w.accountId, mark]);
        await w.db.execute("INSERT OR IGNORE INTO backup_account (account_id) VALUES (?)", [w.accountId]);
        await w.db.execute("INSERT INTO backup_series (account_id, id, created_at_unix_ms, last_upload_at_unix_ms) VALUES (?, 'grid', 1, 1)", [w.accountId]);
        const removedAt = await removedFromListAt(w.db, w.accountId, NOW);
        const access = backupAccessFor({ ...env, UNLIMITED_EMAILS: list }, { email: "owner@example.com", plan: "free", planUntilUnixMs: until }, NOW, BACKUP_LIMITS, removedAt);
        const deleted = await runLapseDeletion(w.db, NOW, LIMITS, list);
        if (deleted) expect({ until, mark, list, access }).toMatchObject({ access: "none" });
        picked += deleted;
        await w.db.execute("DELETE FROM backup_series", []);
      }
    }
  }
  expect(picked).toBeGreaterThan(0);
});

// ---------------------------------------------------------------------------------------------
// Recovery

const BLOB = btoa(String.fromCharCode(1, ...new Array(60).fill(5)));

async function recoveryWorld(plan: Plan = "free") {
  const w = await world(plan);
  const keys = await recoveryKeypair();
  const put = await handleRecoveryPut(json(authBody({ blob: BLOB, verifierPublicKey: keys.publicKey, version: 1 })), w.env, w.db, w.now);
  expect(put.status).toBe(200);
  return { w, keys };
}

async function challenge(w: World, key = "new-key") {
  const res = await handleRecoveryChallenge(json(authBody({}, key)), w.env, w.db, w.now);
  return { res, body: (await res.clone().json()) as Record<string, any> };
}

async function enroll(w: World, body: object, fetcher: typeof fetch = fetch, now = w.now) {
  return handleRecoveryEnroll(json(body), w.env, w.db, fetcher, now, LIMITS);
}

it("recovery_stores_a_blob_for_a_free_account_and_validates_its_shape", async () => {
  const { w } = await recoveryWorld("free");
  const row = (await w.db.execute("SELECT recovery_blob, recovery_version FROM backup_account WHERE account_id = ?", [w.accountId]))[0];
  expect(row).toEqual({ recovery_blob: BLOB, recovery_version: 1 });
  const keys = await recoveryKeypair();
  const bad = (extra: object) => handleRecoveryPut(json(authBody({ blob: BLOB, verifierPublicKey: keys.publicKey, version: 1, ...extra })), w.env, w.db, w.now);
  for (const extra of [{ blob: "!!!" }, { blob: "AAAA" }, { verifierPublicKey: btoa("short") }, { version: 0 }, { version: "1" }, { version: 2 }, { blob: undefined }]) {
    expect((await bad(extra)).status, JSON.stringify(extra)).toBe(400);
  }
  // Replacing it needs a proof from the current key (its own tests are below).
  const fresh = await recoveryKeypair();
  const refused = await handleRecoveryPut(json(authBody({ blob: BLOB, verifierPublicKey: fresh.publicKey, version: 1 })), w.env, w.db, w.now);
  expect([refused.status, await refused.json()]).toEqual([403, { error: "recovery_proof_required" }]);
});

it("recovery_enrols_the_new_device_signs_out_every_earlier_one_rotates_once_and_returns_the_blob", async () => {
  const { w, keys } = await recoveryWorld("free");
  await accounts.enrollDevice(w.db, w.accountId, "phone-key", "approved", 3, "ios");
  const c = await challenge(w);
  expect(c.res.status).toBe(200);
  const message = recoveryMessage(w.accountId, c.body.nonce, "new-key");
  const mails: Record<string, unknown>[] = [];
  const fetcher = (async (_u: string, init: RequestInit) => (mails.push(JSON.parse(String(init.body))), new Response("{}", { status: 200 }))) as unknown as typeof fetch;
  w.env.RESEND_API_KEY = "re_test";
  const res = await enroll(w, authBody({ nonce: c.body.nonce, signature: await keys.sign(message), platform: "windows" }, "new-key"), fetcher);
  expect(res.status).toBe(200);
  expect(await res.json()).toMatchObject({ status: "approved", account_id: w.accountId, recovery_blob: BLOB, recovery_version: 1, tursoToken: "device-jwt", tursoDatabaseUrl: "https://data.test" });
  const devices = await accounts.listDevicesForAccount(w.db, w.accountId);
  expect(devices.map((d) => [d.publicKey, d.status])).toEqual([["mac-key", "revoked"], ["phone-key", "revoked"], ["new-key", "approved"]]);
  expect(turso.rotateAllTokens).toHaveBeenCalledTimes(1);
  expect(mails).toHaveLength(1);
  expect(JSON.stringify(mails[0])).not.toContain(BLOB);
  // The proof binds the device key: the same proof from the revoked old device now fails.
  expect((await handleBackupBegin(json(authBody({ mode: "upload" })), w.env, w.db, w.now)).status).toBe(403);
});

it("a_wrong_recovery_proof_is_refused_counted_and_cannot_use_another_devices_signature", async () => {
  const { w, keys } = await recoveryWorld("free");
  const stranger = await recoveryKeypair();
  const c = await challenge(w);
  const msg = recoveryMessage(w.accountId, c.body.nonce, "new-key");
  const wrongKey = await enroll(w, authBody({ nonce: c.body.nonce, signature: await stranger.sign(msg) }, "new-key"));
  expect([wrongKey.status, await wrongKey.json()]).toEqual([403, { error: "recovery_proof_invalid" }]);
  // The challenge is spent by the failed attempt: even the right proof on it is now refused.
  const spent = await enroll(w, authBody({ nonce: c.body.nonce, signature: await keys.sign(msg) }, "new-key"));
  expect([spent.status, await spent.json()]).toEqual([403, { error: "challenge_invalid" }]);
  // A proof for another device key, another account or another nonce is not a proof.
  const c2 = await challenge(w);
  const sig = await keys.sign(recoveryMessage(w.accountId, c2.body.nonce, "other-key"));
  const mismatch = await enroll(w, authBody({ nonce: c2.body.nonce, signature: sig }, "new-key"));
  expect(mismatch.status).toBe(403);
  expect((await w.db.execute("SELECT recovery_fail_count AS c FROM backup_account", []))[0].c).toBe(3);
  expect((await accounts.listDevicesForAccount(w.db, w.accountId)).map((d) => d.status)).toEqual(["approved"]);
  expect(turso.rotateAllTokens).not.toHaveBeenCalled();
  // Garbage fields are refused without a crash (a fresh account, so the count above does not lock it).
  const g = await recoveryWorld("free");
  const gc = await challenge(g.w);
  for (const extra of [{}, { nonce: 5, signature: "x" }, { nonce: "zz", signature: "x" }, { nonce: gc.body.nonce }]) {
    expect((await enroll(g.w, authBody(extra, "new-key"))).status).toBe(403);
  }
});

it("a_recovery_challenge_is_one_shot_and_expires_and_a_replayed_proof_enrols_nothing_twice", async () => {
  const { w, keys } = await recoveryWorld("free");
  const c = await challenge(w);
  const msg = recoveryMessage(w.accountId, c.body.nonce, "new-key");
  const sig = await keys.sign(msg);
  const good = authBody({ nonce: c.body.nonce, signature: sig }, "new-key");
  expect((await enroll(w, good)).status).toBe(200);
  const replay = await enroll(w, good);
  expect([replay.status, await replay.json()]).toEqual([403, { error: "challenge_invalid" }]);
  expect(turso.rotateAllTokens).toHaveBeenCalledTimes(1);
  expect((await accounts.listDevicesForAccount(w.db, w.accountId)).filter((d) => d.status === "approved")).toHaveLength(1);

  // Expired: the same good proof five minutes and a millisecond later.
  const w2 = (await recoveryWorld("free"));
  const c2 = await challenge(w2.w);
  const sig2 = await w2.keys.sign(recoveryMessage(w2.w.accountId, c2.body.nonce, "new-key"));
  const late = await enroll(w2.w, authBody({ nonce: c2.body.nonce, signature: sig2 }, "new-key"), fetch, w2.w.now + 5 * 60 * 1000 + 1);
  expect([late.status, await late.json()]).toEqual([403, { error: "challenge_invalid" }]);
  // Concurrent use of one nonce: the single DELETE ... RETURNING gives it to exactly one request.
  const w3 = await recoveryWorld("free");
  const c3 = await challenge(w3.w);
  const sig3 = await w3.keys.sign(recoveryMessage(w3.w.accountId, c3.body.nonce, "new-key"));
  const results = await Promise.all([1, 2, 3].map(() => enroll(w3.w, authBody({ nonce: c3.body.nonce, signature: sig3 }, "new-key"))));
  expect(results.map((r) => r.status).sort()).toEqual([200, 403, 403]);
});

it("recovery_proofs_are_rate_limited_per_account_after_five_wrong_ones_and_recover_after_the_pause", async () => {
  const { w, keys } = await recoveryWorld("free");
  const stranger = await recoveryKeypair();
  for (let i = 0; i < 5; i++) {
    const c = await challenge(w);
    const r = await enroll(w, authBody({ nonce: c.body.nonce, signature: await stranger.sign(recoveryMessage(w.accountId, c.body.nonce, "new-key")) }, "new-key"));
    expect(r.status).toBe(403);
  }
  // Now locked: no new challenge, and even a correct proof on an existing nonce is refused with 429.
  const c = await challenge(w);
  expect(c.res.status).toBe(429);
  const w2ok = await handleRecoveryChallenge(json(authBody({}, "new-key")), w.env, w.db, w.now + 11 * 60 * 1000, LIMITS);
  expect(w2ok.status).toBe(200); // after the 10 minute window
  const nonce = ((await w2ok.json()) as { nonce: string }).nonce;
  const sig = await keys.sign(recoveryMessage(w.accountId, nonce, "new-key"));
  expect((await enroll(w, authBody({ nonce, signature: sig }, "new-key"), fetch, w.now + 11 * 60 * 1000)).status).toBe(200);

  // The lock holds against a correct proof while it lasts.
  const l = await recoveryWorld("free");
  for (let i = 0; i < 5; i++) {
    const ch = await challenge(l.w);
    await enroll(l.w, authBody({ nonce: ch.body.nonce, signature: await stranger.sign("x") }, "new-key"));
  }
  const open = await l.w.db.execute("SELECT recovery_fail_count FROM backup_account", []);
  expect(open[0].recovery_fail_count).toBe(5);
  const locked = await enroll(l.w, authBody({ nonce: "0".repeat(48), signature: "x" }, "new-key"));
  expect(locked.status).toBe(429);
});

it("challenges_are_rate_limited_per_google_account_and_need_a_stored_blob", async () => {
  const w = await world("free");
  expect((await challenge(w)).res.status).toBe(404); // no blob yet
  const { w: w2 } = await recoveryWorld("free");
  const codes: number[] = [];
  for (let i = 0; i < 12; i++) codes.push((await challenge(w2)).res.status);
  expect(codes.slice(0, 10)).toEqual(Array(10).fill(200));
  expect(codes.slice(10)).toEqual([429, 429]);
});

it("a_revoked_device_key_cannot_come_back_through_recovery", async () => {
  const { w, keys } = await recoveryWorld("free");
  const gone = await accounts.enrollDevice(w.db, w.accountId, "lost-key", "approved", 3, "mac");
  await accounts.revokeDevice(w.db, gone.id, 4);
  const c = await challenge(w, "lost-key");
  const sig = await keys.sign(recoveryMessage(w.accountId, c.body.nonce, "lost-key"));
  const r = await enroll(w, authBody({ nonce: c.body.nonce, signature: sig }, "lost-key"));
  expect(r.status).toBe(403);
  expect(await r.json()).toEqual({ error: "device revoked" });
});

it("status_reports_the_card_fields_and_the_recovery_state_for_a_free_account", async () => {
  const { w } = await recoveryWorld("free");
  const s = (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, any>;
  expect(s).toMatchObject({ eligible: false, access: "none", reason: "free_plan", message: "Hosted backups are included in Plus.", recovery_key: { exists: true, version: 1 }, restorable_until: null });
  const lapsed = await world("lapsed-1d");
  const l = (await (await handleBackupStatus(json(authBody()), lapsed.env, lapsed.db, lapsed.now)).json()) as Record<string, any>;
  expect(l).toMatchObject({ eligible: false, access: "restore_only", reason: "plan_ended", restorable_until: NOW - DAY + 30 * DAY });
});


// ---------------------------------------------------------------------------------------------
// The storage cap holds under parallel sessions and parallel puts

it("parallel_puts_in_one_session_cannot_pass_the_hard_cap", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, hardCapBytes: 1000 };
  const token = (await begin(w, {}, limits)).body.token as string;
  const results = await Promise.all(Array.from({ length: 10 }, (_, i) => handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(200)), w.env, chunkId(i), w.db, w.now, limits)));
  expect(results.filter((r) => r.status === 200)).toHaveLength(5);
  expect(results.filter((r) => r.status === 403)).toHaveLength(5);
  expect(w.bucket.keys()).toHaveLength(5);
  expect((await w.db.execute("SELECT bytes_pending, bytes_stored FROM backup_account", []))[0]).toEqual({ bytes_pending: 1000, bytes_stored: 0 });
});

it("a_second_computer_cannot_open_an_upload_session_while_one_is_live_so_sessions_cannot_add_up_past_the_cap", async () => {
  const w = await world("plus");
  await accounts.enrollDevice(w.db, w.accountId, "k2", "approved", 9, "mac");
  const limits: BackupLimits = { ...LIMITS, hardCapBytes: 1000 };
  const a = await begin(w, {}, limits);
  expect(a.res.status).toBe(200);
  const other = await handleBackupBegin(json(authBody({ mode: "upload" }, "k2")), w.env, w.db, w.now + HOUR, limits);
  expect([other.status, await other.json()]).toEqual([409, { error: "upload_in_progress" }]);
  // The same computer may restart (a crashed run): its old session is superseded and its reservation counted as stored.
  await handleBackupChunkPut(bearer("/c", a.body.token, "PUT", sealedBytes(400)), w.env, chunkId(1), w.db, w.now, limits);
  const again = await begin(w, { manual: true }, limits);
  expect(again.res.status).toBe(200);
  expect(again.body.budget_bytes).toBe(600);
  expect((await handleBackupChunkPut(bearer("/c", a.body.token, "PUT", sealedBytes(100)), w.env, chunkId(2), w.db, w.now, limits)).status).toBe(401);
  // After the 6 hours another computer takes the slot; the dead session still cannot reserve.
  const later = w.now + 6 * HOUR + 1;
  const k2 = await handleBackupBegin(json(authBody({ mode: "upload" }, "k2")), w.env, w.db, later, limits);
  expect(k2.status).toBe(200);
  const stale = await handleBackupChunkPut(bearer("/c", again.body.token, "PUT", sealedBytes(100)), w.env, chunkId(3), w.db, w.now + 1, limits);
  expect(stale.status).toBe(401);
  // Everything any session reserved counts: 400 from the first run, so only 600 remain for the new one.
  const k2Token = ((await k2.json()) as { token: string }).token;
  const big = await handleBackupChunkPut(bearer("/c", k2Token, "PUT", sealedBytes(700)), w.env, chunkId(4), w.db, later, limits);
  expect(big.status).toBe(403);
  expect((await handleBackupChunkPut(bearer("/c", k2Token, "PUT", sealedBytes(600)), w.env, chunkId(5), w.db, later, limits)).status).toBe(200);
});

it("a_put_that_reserves_while_the_commit_lists_is_still_counted_after_the_close_and_nothing_reserved_is_lost", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, hardCapBytes: 1000 };
  const token = (await begin(w, {}, limits)).body.token as string;
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(300)), w.env, chunkId(1), w.db, w.now, limits);
  await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now, limits);
  let late: Response | null = null;
  // A put arrives while the commit is listing.
  w.bucket.afterList = async () => {
    late = await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(600)), w.env, chunkId(2), w.db, w.now, limits);
  };
  const c = await handleBackupCommit(bearerJson("/c", token, { chunkIds: [chunkId(1)] }), w.env, w.db, w.now, limits);
  expect(c.status).toBe(200);
  // The slot is still held while the commit lists (it closes only after the checks pass), so this put is
  // admitted and reserved: the close counts it as stored even though its object landed after the listing.
  expect((late as unknown as Response).status).toBe(200);
  const row = (await w.db.execute("SELECT bytes_stored, bytes_pending FROM backup_account", []))[0];
  expect(row).toEqual({ bytes_stored: 960, bytes_pending: 0 });
  // After the close the session can put nothing more.
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(3), w.db, w.now, limits)).status).toBe(401);
  // A reservation made before the close is counted, never wiped.
  const w2 = await world("plus");
  const t2 = (await begin(w2, {}, limits)).body.token as string;
  await handleBackupChunkPut(bearer("/c", t2, "PUT", sealedBytes(300)), w2.env, chunkId(1), w2.db, w2.now, limits);
  await handleBackupManifestPut(bearer("/m", t2, "PUT", sealedBytes(60)), w2.env, w2.db, w2.now, limits);
  await w2.db.execute("UPDATE backup_account SET bytes_pending = bytes_pending + 500", []); // reserved, write not yet landed
  await handleBackupCommit(bearerJson("/c", t2, { chunkIds: [chunkId(1)] }), w2.env, w2.db, w2.now, limits);
  expect((await w2.db.execute("SELECT bytes_stored FROM backup_account", []))[0].bytes_stored).toBe(360 + 500);
});

it("commit_moves_the_reservation_into_stored_and_frees_the_slot_and_a_failed_r2_write_releases_it", async () => {
  const w = await world("plus");
  await accounts.enrollDevice(w.db, w.accountId, "k2", "approved", 9, "mac");
  const up = await uploadSnapshot(w, [1, 2]);
  expect(up.commit.status).toBe(200);
  expect((await w.db.execute("SELECT bytes_pending, bytes_stored, upload_session_id FROM backup_account", []))[0]).toEqual({ bytes_pending: 0, bytes_stored: 260, upload_session_id: null });
  const next = await handleBackupBegin(json(authBody({ mode: "upload" }, "k2")), w.env, w.db, w.now, LIMITS);
  expect(next.status).toBe(200);
  const token = ((await next.json()) as { token: string }).token;
  vi.spyOn(w.bucket, "put").mockRejectedValueOnce(new Error("r2 down"));
  vi.spyOn(console, "error").mockImplementation(() => {});
  expect((await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(8), w.db, w.now)).status).toBe(502);
  expect((await w.db.execute("SELECT bytes_pending FROM backup_account", []))[0].bytes_pending).toBe(0);
});

// ---------------------------------------------------------------------------------------------
// Replacing the recovery key needs a proof from the current one

const RBLOB2 = btoa(String.fromCharCode(1, ...new Array(60).fill(8)));

async function replaceProof(w: World, keys: { sign(m: string): Promise<string> }, newVerifier: string, deviceKey = "mac-key") {
  const c = await challenge(w, deviceKey);
  expect(c.res.status).toBe(200);
  return { nonce: c.body.nonce as string, signature: await keys.sign(recoveryReplaceMessage(w.accountId, c.body.nonce, deviceKey, newVerifier)) };
}
const putKey = (w: World, extra: object, key = "mac-key", now = w.now) => handleRecoveryPut(json(authBody(extra, key)), w.env, w.db, now);

it("replacing_the_recovery_key_without_a_proof_is_refused_and_with_a_valid_proof_accepted", async () => {
  const { w, keys } = await recoveryWorld("free");
  const fresh = await recoveryKeypair();
  const body = { blob: RBLOB2, verifierPublicKey: fresh.publicKey, version: 1 };
  expect((await putKey(w, body)).status).toBe(403);
  const proof = await replaceProof(w, keys, fresh.publicKey);
  expect((await putKey(w, { ...body, ...proof })).status).toBe(200);
  const row = (await w.db.execute("SELECT verifier_public_key, recovery_blob, recovery_set_by_device FROM backup_account", []))[0];
  expect(row).toEqual({ verifier_public_key: fresh.publicKey, recovery_blob: RBLOB2, recovery_set_by_device: w.deviceId });
  // The old key no longer enrols.
  const c = await challenge(w);
  expect((await enroll(w, authBody({ nonce: c.body.nonce, signature: await keys.sign(recoveryMessage(w.accountId, c.body.nonce, "new-key")) }, "new-key"))).status).toBe(403);
});

it("a_replayed_stale_wrong_or_misbound_replacement_proof_is_refused", async () => {
  const { w, keys } = await recoveryWorld("free");
  const fresh = await recoveryKeypair();
  const attacker = await recoveryKeypair();
  const body = { blob: RBLOB2, verifierPublicKey: fresh.publicKey, version: 1 };
  // Signed by someone else's key.
  const forged = await replaceProof(w, attacker, fresh.publicKey);
  expect((await putKey(w, { ...body, ...forged })).status).toBe(403);
  // A proof for one new key cannot install another.
  const bound = await replaceProof(w, keys, fresh.publicKey);
  const swap = await putKey(w, { blob: RBLOB2, verifierPublicKey: attacker.publicKey, version: 1, ...bound });
  expect([swap.status, await swap.json()]).toEqual([403, { error: "recovery_proof_invalid" }]);
  // An enrolment proof is not a replacement proof.
  const c = await challenge(w);
  const wrongKind = await keys.sign(recoveryMessage(w.accountId, c.body.nonce, "mac-key"));
  expect((await putKey(w, { ...body, nonce: c.body.nonce, signature: wrongKind })).status).toBe(403);
  // Stale: an expired challenge.
  const stale = await replaceProof(w, keys, fresh.publicKey);
  expect((await putKey(w, { ...body, ...stale }, "mac-key", w.now + 5 * 60 * 1000 + 1)).status).toBe(403);
  // Replayed: the same good proof twice.
  const good = await replaceProof(w, keys, fresh.publicKey);
  expect((await putKey(w, { ...body, ...good })).status).toBe(200);
  const replay = await putKey(w, { ...body, ...good });
  expect([replay.status, await replay.json()]).toEqual([403, { error: "challenge_invalid" }]);
  expect((await w.db.execute("SELECT verifier_public_key FROM backup_account", []))[0].verifier_public_key).toBe(fresh.publicKey);
});

it("only_a_computer_may_set_the_recovery_key_not_a_phone_or_the_runner", async () => {
  const w = await world("plus");
  await accounts.enrollDevice(w.db, w.accountId, "phone-key", "approved", 3, "ios");
  await accounts.enrollDevice(w.db, w.accountId, "runner-key", "approved", 4, "cloud");
  const keys = await recoveryKeypair();
  const body = { blob: BLOB, verifierPublicKey: keys.publicKey, version: 1 };
  const phone = await putKey(w, body, "phone-key");
  expect([phone.status, await phone.json()]).toEqual([403, { error: "backups_computer_only" }]);
  const runner = await putKey(w, body, "runner-key");
  expect([runner.status, await runner.json()]).toEqual([403, { error: "backups_not_for_runner" }]);
  expect(await countRows(w, "backup_account")).toBe(0);
  expect((await putKey(w, body)).status).toBe(200);
});

it("status_flags_a_recovery_key_set_by_a_device_that_has_since_been_revoked", async () => {
  const { w } = await recoveryWorld("free");
  await accounts.enrollDevice(w.db, w.accountId, "k2", "approved", 9, "mac");
  const status = async () => ((await (await handleBackupStatus(json(authBody({}, "k2")), w.env, w.db, w.now)).json()) as { recovery_key: Record<string, unknown> }).recovery_key;
  expect(await status()).toMatchObject({ exists: true, reconfirm_needed: false });
  await accounts.revokeDevice(w.db, w.deviceId, w.now);
  expect(await status()).toMatchObject({ exists: true, reconfirm_needed: true });
});

it("confirming_the_same_key_from_another_computer_clears_the_reconfirm_flag_and_a_wrong_key_does_not", async () => {
  // Issue 1383: after the computer that set the key is signed out, the owner proves the key on file is theirs by
  // saving the same key again with a proof from it. That records the new computer as the setter.
  const { w, keys } = await recoveryWorld("free");
  await accounts.enrollDevice(w.db, w.accountId, "k2", "approved", 9, "mac");
  const status = async () => ((await (await handleBackupStatus(json(authBody({}, "k2")), w.env, w.db, w.now)).json()) as { recovery_key: Record<string, unknown> }).recovery_key;
  await accounts.revokeDevice(w.db, w.deviceId, w.now);
  expect(await status()).toMatchObject({ reconfirm_needed: true });
  const same = { blob: BLOB, verifierPublicKey: keys.publicKey, version: 1 };
  // Someone who does not hold the key cannot confirm it.
  const stranger = await recoveryKeypair();
  expect((await putKey(w, { ...same, ...(await replaceProof(w, stranger, keys.publicKey, "k2")) }, "k2")).status).toBe(403);
  expect(await status()).toMatchObject({ reconfirm_needed: true });
  // The owner can, and the key itself is unchanged: it still enrols a new computer.
  expect((await putKey(w, { ...same, ...(await replaceProof(w, keys, keys.publicKey, "k2")) }, "k2")).status).toBe(200);
  expect(await status()).toMatchObject({ exists: true, reconfirm_needed: false });
  const row = (await w.db.execute("SELECT verifier_public_key, recovery_blob FROM backup_account", []))[0];
  expect(row).toEqual({ verifier_public_key: keys.publicKey, recovery_blob: BLOB });
  const c = await challenge(w);
  expect((await enroll(w, authBody({ nonce: c.body.nonce, signature: await keys.sign(recoveryMessage(w.accountId, c.body.nonce, "new-key")) }, "new-key"))).status).toBe(200);
});

it("recovery_enrol_refuses_a_device_that_cannot_be_approved_and_revokes_nobody", async () => {
  const { w, keys } = await recoveryWorld("free");
  const d = await accounts.enrollDevice(w.db, w.accountId, "new-key", "pending", 9, "mac");
  await w.db.execute("UPDATE device SET status = 'resetting' WHERE id = ?", [d.id]);
  const c = await challenge(w);
  const res = await enroll(w, authBody({ nonce: c.body.nonce, signature: await keys.sign(recoveryMessage(w.accountId, c.body.nonce, "new-key")) }, "new-key"));
  expect([res.status, await res.json()]).toEqual([409, { error: "device_unavailable" }]);
  expect((await accounts.findDeviceById(w.db, w.deviceId))?.status).toBe("approved");
  expect(turso.rotateAllTokens).not.toHaveBeenCalled();
});

// ---------------------------------------------------------------------------------------------
// Warnings reach every account, a bounded number a run; a reset keeps the old blob with the retired snapshots

it("warnings_reach_accounts_past_the_per_run_limit_over_successive_runs", async () => {
  const w = await world("plus");
  for (let i = 0; i < 5; i++) {
    const id = `acct-${i}`;
    await w.db.execute("INSERT INTO account (id, email, google_sub, data_db_name, data_db_url, created_at_unix_ms, plan, plan_until_unix_ms) VALUES (?, ?, ?, 'd', 'u', 1, 'cloud', ?)", [id, `u${i}@example.com`, `sub-${i}`, NOW + 400 * DAY]);
    await w.db.execute("INSERT INTO backup_account (account_id, last_backup_at_unix_ms) VALUES (?, ?)", [id, NOW - 10 * DAY]);
    await w.db.execute("INSERT INTO backup_snapshot (id, account_id, series_id, created_at_unix_ms, verified_at_unix_ms) VALUES (?, ?, 's', ?, ?)", [`snap-${i}`, id, NOW - 10 * DAY, NOW - 10 * DAY]);
  }
  const fetcher = (async () => new Response("{}", { status: 200 })) as unknown as typeof fetch;
  const small: BackupLimits = { ...LIMITS, warnAccountsPerRun: 2 };
  const counts = [];
  for (let run = 0; run < 4; run++) counts.push(await runWarnings(w.db, "re_test", NOW, fetcher, small));
  expect(counts).toEqual([2, 2, 1, 0]);
});

it("a_reset_keeps_the_old_recovery_blob_on_the_retired_purge_row_until_the_purge_deletes_it", async () => {
  const { w, keys } = await recoveryWorld("plus");
  await uploadSnapshot(w, [1]);
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  const row = (await w.db.execute("SELECT kind, old_recovery_blob, old_verifier_public_key, old_recovery_version FROM backup_purge", []))[0];
  expect(row).toEqual({ kind: "retired", old_recovery_blob: BLOB, old_verifier_public_key: keys.publicKey, old_recovery_version: 1 });
  expect((await w.db.execute("SELECT recovery_blob FROM backup_account", []))[0].recovery_blob).toBeNull();
  await runPurges(w.db, w.bucket, w.now + 30 * DAY, LIMITS);
  expect(await countRows(w, "backup_purge")).toBe(0);
});

// ---------------------------------------------------------------------------------------------
// Code-review fixes (PR 1167)

const slotOf = async (w: World) => (await w.db.execute("SELECT upload_session_id AS s, upload_device_id AS d FROM backup_account WHERE account_id = ?", [w.accountId]))[0];

it("a_retried_reset_queues_the_purge_when_the_first_run_failed_after_retiring_the_snapshots", async () => {
  const { w, keys } = await recoveryWorld("plus");
  await uploadSnapshot(w, [1]);
  // The first attempt got as far as the snapshot UPDATE and died: retired, no purge row, blob still live.
  await w.db.execute("UPDATE backup_snapshot SET retired_at_unix_ms = ?", [w.now]);
  expect(await countRows(w, "backup_purge")).toBe(0);
  await retireAccountBackups(w.db, w.accountId, w.now + 5 * 60 * 1000, LIMITS);
  const rows = await w.db.execute("SELECT kind, due_at_unix_ms, old_recovery_blob, old_verifier_public_key FROM backup_purge", []);
  expect(rows).toEqual([{ kind: "retired", due_at_unix_ms: w.now + 30 * DAY, old_recovery_blob: BLOB, old_verifier_public_key: keys.publicKey }]);
  // And a further retry adds nothing.
  await retireAccountBackups(w.db, w.accountId, w.now + 10 * 60 * 1000, LIMITS);
  expect(await countRows(w, "backup_purge")).toBe(1);
  // The queued purge really removes the retired snapshot.
  expect(await runPurges(w.db, w.bucket, w.now + 31 * DAY, LIMITS)).toBe(1);
  expect(await countRows(w, "backup_snapshot")).toBe(0);
});

it("a_second_reset_after_the_first_purge_row_was_queued_still_gets_its_own_purge", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  w.now += 10 * DAY;
  await uploadSnapshot(w, [2], { extra: { manual: true } });
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  const due = (await w.db.execute("SELECT due_at_unix_ms AS d FROM backup_purge ORDER BY due_at_unix_ms", [])).map((r) => r.d);
  expect(due).toEqual([NOW + 30 * DAY, NOW + 40 * DAY]);
});

it("a_computer_refused_because_another_holds_the_slot_gets_no_series", async () => {
  const w = await world("plus");
  await accounts.enrollDevice(w.db, w.accountId, "b-key", "approved", 3, "mac");
  expect((await begin(w)).res.status).toBe(200);
  const refused = await handleBackupBegin(json(authBody({ mode: "upload" }, "b-key")), w.env, w.db, w.now);
  expect([refused.status, ((await refused.json()) as Record<string, unknown>).error]).toEqual([409, "upload_in_progress"]);
  expect(await countRows(w, "backup_series")).toBe(1);
});

it("a_begin_refused_at_the_cap_after_the_claim_releases_the_slot_and_makes_no_series", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, hardCapBytes: 1000 };
  // An expired session left 600 reserved: the takeover counts it as stored, which passes the cap.
  await w.db.execute(
    "INSERT INTO backup_account (account_id, bytes_stored, bytes_pending, upload_session_id, upload_device_id, upload_session_expires_unix_ms) VALUES (?, 500, 600, 'old', 'gone', ?)",
    [w.accountId, w.now - 1],
  );
  const refused = await begin(w, {}, limits);
  expect([refused.res.status, refused.body.error]).toEqual([403, "backup_cap_reached"]);
  expect(await slotOf(w)).toEqual({ s: null, d: null });
  expect(await countRows(w, "backup_series")).toBe(0);
  // Another computer is not blocked behind it (it is refused by the cap, not by the slot).
  await accounts.enrollDevice(w.db, w.accountId, "b-key", "approved", 3, "mac");
  const other = await handleBackupBegin(json(authBody({ mode: "upload" }, "b-key")), w.env, w.db, w.now, limits);
  expect(((await other.json()) as Record<string, unknown>).error).toBe("backup_cap_reached");
});

it("a_begin_refused_for_too_many_series_does_not_keep_the_slot", async () => {
  const w = await world("plus");
  for (const [i, key] of ["k2", "k3", "k4"].entries()) await accounts.enrollDevice(w.db, w.accountId, key, "approved", 10 + i, "mac");
  const beginAs = async (key: string) => (await handleBackupBegin(json(authBody({ mode: "upload" }, key)), w.env, w.db, w.now)).status;
  for (const key of ["mac-key", "k2", "k3"]) {
    expect(await beginAs(key)).toBe(200);
    w.now += 7 * HOUR; // the session of the one before has expired
  }
  expect(await beginAs("k4")).toBe(409);
  expect(await slotOf(w)).toEqual({ s: null, d: null });
  expect(await countRows(w, "backup_series")).toBe(3);
});

it("a_re_put_of_an_existing_object_reserves_only_its_growth_and_commit_counts_the_real_total", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, softCapBytes: 500, hardCapBytes: 1000 };
  const b = await begin(w, {}, limits);
  const token = b.body.token as string;
  const put = (i: number, size: number) => handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(size)), w.env, chunkId(i), w.db, w.now, limits);
  for (let i = 0; i < 3; i++) expect((await put(1, 400)).status).toBe(200); // the same id, three times
  expect((await put(2, 400)).status).toBe(200); // 800 of 1000 really stored: must not be refused
  expect((await w.db.execute("SELECT bytes_pending FROM backup_account", []))[0].bytes_pending).toBe(800);
  expect((await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now, limits)).status).toBe(200);
  const done = await handleBackupCommit(bearerJson("/c", token, { chunkIds: [chunkId(1), chunkId(2)] }), w.env, w.db, w.now, limits);
  expect(done.status).toBe(200);
  expect((await w.db.execute("SELECT bytes_stored, bytes_pending FROM backup_account", []))[0]).toEqual({ bytes_stored: 860, bytes_pending: 0 });
});

it("a_put_that_grows_an_existing_id_reserves_the_difference_and_the_cap_still_holds", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, hardCapBytes: 1000 };
  const token = (await begin(w, {}, limits)).body.token as string;
  const put = (i: number, size: number) => handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(size)), w.env, chunkId(i), w.db, w.now, limits);
  expect((await put(1, 600)).status).toBe(200);
  expect((await put(1, 700)).status).toBe(200); // grew by 100
  expect((await w.db.execute("SELECT bytes_pending FROM backup_account", []))[0].bytes_pending).toBe(700);
  expect((await put(2, 301)).status).toBe(403); // 700 + 301 > 1000
  expect((await put(2, 300)).status).toBe(200);
});

it("a_revoked_device_does_not_keep_the_upload_slot_and_neither_does_one_signed_out_by_recovery", async () => {
  const w = await world("plus");
  await accounts.enrollDevice(w.db, w.accountId, "b-key", "approved", 3, "mac");
  expect((await begin(w)).res.status).toBe(200); // the Mac holds the slot
  const blocked = await handleBackupBegin(json(authBody({ mode: "upload" }, "b-key")), w.env, w.db, w.now);
  expect(blocked.status).toBe(409);
  await accounts.revokeDevice(w.db, w.deviceId, w.now);
  const ok = await handleBackupBegin(json(authBody({ mode: "upload" }, "b-key")), w.env, w.db, w.now);
  expect(ok.status).toBe(200);
  expect((await slotOf(w)).d).not.toBe(w.deviceId);

  // The same through a recovery enrol, which revokes every earlier device.
  const r = await recoveryWorld("plus");
  expect((await begin(r.w)).res.status).toBe(200);
  const c = await challenge(r.w);
  const res = await enroll(r.w, authBody({ nonce: c.body.nonce, signature: await r.keys.sign(recoveryMessage(r.w.accountId, c.body.nonce, "new-key")) }, "new-key"));
  expect(res.status).toBe(200);
  const fresh = await handleBackupBegin(json(authBody({ mode: "upload", manual: true }, "new-key")), r.w.env, r.w.db, r.w.now);
  expect(fresh.status).toBe(200);
});

async function commitReady(limits = LIMITS) {
  const w = await world("plus");
  const b = await begin(w, {}, limits);
  const token = b.body.token as string;
  const ids = [chunkId(1), chunkId(2)];
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, ids[0], w.db, w.now, limits);
  const commit = () => handleBackupCommit(bearerJson("/c", token, { chunkIds: ids }), w.env, w.db, w.now, limits);
  return { w, token, ids, commit, b };
}

it("a_commit_that_fails_its_checks_leaves_the_session_alive_so_the_same_token_can_retry", async () => {
  const { w, token, ids, commit } = await commitReady();
  const noManifest = await commit();
  expect([noManifest.status, await noManifest.json()]).toEqual([409, { error: "manifest_missing" }]);
  expect((await slotOf(w)).s).not.toBeNull();
  await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now);
  const missing = await commit();
  expect([missing.status, ((await missing.json()) as Record<string, unknown>).error]).toEqual([409, "missing_chunks"]);
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, ids[1], w.db, w.now);
  expect((await commit()).status).toBe(200);
  expect((await slotOf(w)).s).toBeNull();
});

it("a_commit_whose_listing_fails_can_be_retried_with_the_same_token", async () => {
  const { w, token, commit } = await commitReady();
  await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now);
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(2), w.db, w.now);
  vi.spyOn(console, "error").mockImplementation(() => {});
  const real = w.bucket.list.bind(w.bucket);
  w.bucket.list = async () => {
    throw new Error("r2 down");
  };
  expect((await commit()).status).toBe(502);
  w.bucket.list = real;
  expect((await commit()).status).toBe(200);
});

it("a_repeated_commit_of_a_committed_snapshot_returns_the_existing_result", async () => {
  const { w, token, commit } = await commitReady();
  await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now);
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(2), w.db, w.now);
  const first = await commit();
  const firstBody = (await first.json()) as Record<string, unknown>;
  expect(first.status).toBe(200);
  const again = await commit();
  const againBody = (await again.json()) as Record<string, unknown>;
  expect(again.status).toBe(200);
  expect(againBody).toMatchObject({ snapshot_id: firstBody.snapshot_id, bytes: firstBody.bytes, chunks: 2, already_committed: true });
  expect(await countRows(w, "backup_snapshot")).toBe(1);
  // It still verifies.
  expect((await handleBackupVerify(bearerJson("/v", token, {}), w.env, w.db, w.now)).status).toBe(200);
});

it("the_replace_proof_is_signed_over_the_verifier_string_exactly_as_the_client_sent_it", async () => {
  const { w, keys } = await recoveryWorld("free");
  const fresh = await recoveryKeypair();
  const unpadded = fresh.publicKey.replace(/=+$/, "");
  expect(unpadded).not.toBe(fresh.publicKey);
  const proof = await replaceProof(w, keys, unpadded);
  const res = await putKey(w, { blob: RBLOB2, verifierPublicKey: unpadded, version: 1, ...proof });
  expect(res.status).toBe(200);
  expect((await w.db.execute("SELECT verifier_public_key FROM backup_account", []))[0].verifier_public_key).toBe(fresh.publicKey);
  // The new key enrols.
  const c = await challenge(w);
  expect((await enroll(w, authBody({ nonce: c.body.nonce, signature: await fresh.sign(recoveryMessage(w.accountId, c.body.nonce, "new-key")) }, "new-key"))).status).toBe(200);
});

it("a_malformed_new_verifier_is_refused_up_front_without_touching_the_lockout", async () => {
  const { w, keys } = await recoveryWorld("free");
  for (let i = 0; i < 8; i++) {
    for (const bad of ["not base64!", "AAAA", "a\nb", btoa("short")]) {
      const res = await putKey(w, { blob: RBLOB2, verifierPublicKey: bad, version: 1 });
      expect([res.status, ((await res.json()) as Record<string, unknown>).error]).toEqual([400, "invalid_recovery_blob"]);
    }
  }
  expect((await w.db.execute("SELECT recovery_fail_count FROM backup_account", []))[0].recovery_fail_count).toBe(0);
  const fresh = await recoveryKeypair();
  const proof = await replaceProof(w, keys, fresh.publicKey);
  expect((await putKey(w, { blob: RBLOB2, verifierPublicKey: fresh.publicKey, version: 1, ...proof })).status).toBe(200);
});

it("deleting_an_account_clears_the_old_recovery_material_from_its_retired_purge_rows", async () => {
  const { w } = await recoveryWorld("plus");
  await uploadSnapshot(w, [1]);
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  expect((await w.db.execute("SELECT old_recovery_blob FROM backup_purge", []))[0].old_recovery_blob).toBe(BLOB);
  await accounts.claimForDeletion(w.db, w.accountId, w.now);
  await deleteAccount(w.db, w.env, { id: w.accountId }, fetch);
  const rows = await w.db.execute("SELECT kind, old_recovery_blob, old_verifier_public_key, old_recovery_version FROM backup_purge ORDER BY kind", []);
  expect(rows.length).toBeGreaterThan(0);
  for (const r of rows) expect(r).toMatchObject({ old_recovery_blob: null, old_verifier_public_key: null, old_recovery_version: null });
});

it("a_backup_past_30_days_gets_the_month_mail_only_never_a_week_mail_after_it", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  const sent: string[] = [];
  const fetcher = (async (_url: string, init: RequestInit) => {
    sent.push((JSON.parse(String(init.body)) as { subject: string }).subject);
    return new Response("{}", { status: 200 });
  }) as unknown as typeof fetch;
  await w.db.execute("UPDATE account SET plan_until_unix_ms = ?", [NOW + 400 * DAY]);
  const run = (at: number) => runWarnings(w.db, "re_test", at, fetcher, LIMITS);
  expect(await run(w.now + 31 * DAY)).toBe(1);
  expect(await run(w.now + 32 * DAY)).toBe(0);
  expect(await run(w.now + 33 * DAY)).toBe(0);
  expect(sent).toEqual(["Your Whimbrel backup is a month old"]);
});

it("an_account_whose_month_mail_is_sent_does_not_fill_the_warning_batch_forever", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  await w.db.execute("UPDATE account SET plan_until_unix_ms = ?", [NOW + 400 * DAY]);
  const fetcher = (async () => new Response("{}", { status: 200 })) as unknown as typeof fetch;
  const one: BackupLimits = { ...LIMITS, warnAccountsPerRun: 1 };
  expect(await runWarnings(w.db, "re_test", w.now + 31 * DAY, fetcher, one)).toBe(1);
  // Nothing more is due, so the query selects no one (it would still select this account if the week mail were pending).
  const stale = await w.db.execute("SELECT 1 FROM backup_account WHERE stale30_notified_at_unix_ms IS NOT NULL", []);
  expect(stale.length).toBe(1);
  expect(await runWarnings(w.db, "re_test", w.now + 32 * DAY, fetcher, one)).toBe(0);
});

// ---------------------------------------------------------------------------------------------
// Code-review fixes, round 2

it("series_of_revoked_computers_do_not_count_toward_the_limit_and_stay_restorable", async () => {
  const { w, keys } = await recoveryWorld("plus");
  for (const [i, key] of ["k2", "k3"].entries()) await accounts.enrollDevice(w.db, w.accountId, key, "approved", 10 + i, "mac");
  const beginAs = async (key: string, manual = true) => (await handleBackupBegin(json(authBody({ mode: "upload", manual }, key)), w.env, w.db, w.now)).status;
  for (const key of ["mac-key", "k2", "k3"]) {
    expect(await beginAs(key)).toBe(200);
    w.now += 7 * HOUR;
  }
  expect(await countRows(w, "backup_series")).toBe(3);
  // A recovery enrol signs every earlier computer out.
  const c = await challenge(w);
  const res = await enroll(w, authBody({ nonce: c.body.nonce, signature: await keys.sign(recoveryMessage(w.accountId, c.body.nonce, "new-key")) }, "new-key"));
  expect(res.status).toBe(200);
  expect(await beginAs("new-key")).toBe(200);
  // The old computers' series are kept (their backups stay restorable) and the new one is added.
  expect(await countRows(w, "backup_series")).toBe(4);
});

it("the_number_of_series_kept_for_revoked_computers_is_bounded_oldest_first", async () => {
  const w = await world("plus");
  let key = 0;
  for (let round = 0; round < 8; round++) {
    const name = `k${key++}`;
    await accounts.enrollDevice(w.db, w.accountId, name, "approved", 10 + round, "mac");
    const r = await handleBackupBegin(json(authBody({ mode: "upload", manual: true }, name)), w.env, w.db, w.now);
    expect(r.status).toBe(200);
    w.now += 7 * HOUR;
    const dev = (await accounts.listDevicesForAccount(w.db, w.accountId)).find((d) => d.publicKey === name)!;
    await accounts.revokeDevice(w.db, dev.id, w.now);
  }
  expect(await countRows(w, "backup_series")).toBeLessThanOrEqual(2 * LIMITS.maxSeries);
});

it("gc_skips_an_account_whose_upload_slot_is_held_and_holds_the_slot_itself_while_it_runs", async () => {
  const w = await world("plus");
  const id = chunkKey(w.accountId, chunkId(5));
  w.bucket.seed(id, 100, w.now - 10 * DAY);
  const b = await begin(w);
  expect(b.res.status).toBe(200);
  expect(await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS)).toBe(0);
  expect(w.bucket.keys()).toContain(id); // not collected while a session may be about to reference it
  // Once the session is gone GC runs, and a begin that arrives during the run waits instead of racing it.
  await w.db.execute("UPDATE backup_account SET upload_session_id = NULL, upload_device_id = NULL, upload_session_expires_unix_ms = NULL", []);
  let during: Record<string, any> | null = null;
  w.bucket.afterList = async () => {
    during = (await begin(w, { manual: true })).body;
  };
  expect(await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS)).toBe(1);
  expect(during).toMatchObject({ error: "upload_in_progress" });
  expect(w.bucket.keys()).not.toContain(id);
  expect(await slotOf(w)).toEqual({ s: null, d: null }); // released again
  expect((await begin(w, { manual: true })).res.status).toBe(200);
});

it("account_delete_and_reset_still_work_before_the_backup_migration_has_run", async () => {
  const w = await world("plus");
  for (const t of ["backup_purge", "backup_challenge", "backup_snapshot", "backup_series", "backup_account"]) await w.db.execute(`DROP TABLE ${t}`, []);
  vi.spyOn(console, "warn").mockImplementation(() => {});
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  await accounts.claimForDeletion(w.db, w.accountId, w.now);
  await deleteAccount(w.db, w.env, { id: w.accountId }, fetch);
  expect(await countRows(w, "account")).toBe(0);
  expect(await countRows(w, "device")).toBe(0);
});

it("a_failed_snapshot_insert_leaves_the_commit_retryable_with_the_same_token", async () => {
  const { w, token, commit } = await commitReady();
  await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now);
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(100)), w.env, chunkId(2), w.db, w.now);
  vi.spyOn(console, "error").mockImplementation(() => {});
  const real = w.db.execute.bind(w.db);
  let failed = false;
  w.db.execute = async (sql: string, params: unknown[]) => {
    if (!failed && sql.startsWith("INSERT INTO backup_snapshot")) {
      failed = true;
      throw new Error("db blip");
    }
    return real(sql, params);
  };
  expect((await commit()).status).toBe(502);
  const retry = await commit();
  expect(retry.status).toBe(200);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
});

it("lapse_deletion_never_touches_an_account_with_no_plan_end_but_does_delete_a_lapsed_one", async () => {
  // A self-hosted relay that turns OPEN_SIGN_IN on later: free rows with no plan_until hold backups.
  const w = await world("free", { OPEN_SIGN_IN: undefined });
  await uploadSnapshot(w, [1], { extra: { manual: true } });
  expect(await runLapseDeletion(w.db, w.now + 400 * DAY, LIMITS)).toBe(0);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
  // A real lapse (plan ended more than 30 days ago) is still deleted.
  await w.db.execute("UPDATE account SET plan = 'cloud', plan_until_unix_ms = ?", [w.now - 31 * DAY]);
  expect(await runLapseDeletion(w.db, w.now, LIMITS)).toBe(1);
  expect(await countRows(w, "backup_snapshot")).toBe(0);
});

it("lapse_deletion_keeps_the_backups_of_an_account_renewed_after_it_was_picked", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  const later = NOW + 60 * DAY; // 40 days after the plan ended, so the job picks it
  let renewed = false;
  const db: SqlExecutor = {
    execute: async (sql, params) => {
      const rows = await w.db.execute(sql, params);
      if (!renewed && sql.startsWith("SELECT ba.account_id")) {
        renewed = true;
        await w.db.execute("UPDATE account SET plan = 'cloud', plan_until_unix_ms = ?", [later + 30 * DAY]);
      }
      return rows;
    },
    batch: (stmts) => w.db.batch(stmts),
  };
  expect(await runLapseDeletion(db, later, LIMITS)).toBe(0);
  expect(renewed).toBe(true);
  expect(await countRows(w, "backup_snapshot")).toBe(1);
  expect(await countRows(w, "backup_series")).toBe(1);
});

// ---------------------------------------------------------------------------------------------
// Code-review fixes, round 3

it("the_rollout_gate_fails_closed_on_the_hosted_relay_and_open_on_a_self_hosted_one", () => {
  const hosted = { OPEN_SIGN_IN: "true" };
  const self = {};
  expect(backupRolledOut({ ...hosted }, "a@example.com")).toBe(false); // unset
  expect(backupRolledOut({ ...hosted, BACKUP_EMAILS: "" }, "a@example.com")).toBe(false);
  expect(backupRolledOut({ ...hosted, BACKUP_EMAILS: "  " }, "a@example.com")).toBe(false);
  expect(backupRolledOut({ ...hosted, BACKUP_EMAILS: "a@example.com, b@example.com" }, "a@example.com")).toBe(true);
  expect(backupRolledOut({ ...hosted, BACKUP_EMAILS: "b@example.com" }, "a@example.com")).toBe(false);
  expect(backupRolledOut({ ...hosted, BACKUP_EMAILS: "*" }, "a@example.com")).toBe(true); // explicit opt-in for everyone
  expect(backupRolledOut({ ...self }, "a@example.com")).toBe(true);
  expect(backupRolledOut({ ...self, BACKUP_EMAILS: "" }, "a@example.com")).toBe(true);
  expect(backupRolledOut({ ...self, BACKUP_EMAILS: "b@example.com" }, "a@example.com")).toBe(false);
});

it("on_the_hosted_relay_an_unset_rollout_list_refuses_begin_and_recovery", async () => {
  const w = await world("plus", { BACKUP_EMAILS: undefined });
  const res = await begin(w);
  expect(res.res.status).toBe(403);
  const s = (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, unknown>;
  expect(s).toMatchObject({ eligible: false, access: "none", reason: "not_rolled_out" });
  w.env.BACKUP_EMAILS = "owner@example.com";
  expect((await begin(w)).res.status).toBe(200);
});

it("a_gc_claim_is_short_lived_and_extended_while_it_runs_and_an_expired_one_is_taken_over", async () => {
  const w = await world("plus");
  w.bucket.seed(chunkKey(w.accountId, chunkId(5)), 100, w.now - 10 * DAY);
  let expiry = 0;
  w.bucket.afterList = async () => {
    expiry = (await w.db.execute("SELECT upload_session_expires_unix_ms AS e FROM backup_account", []))[0].e as number;
  };
  await gcAccount(w.db, w.bucket, w.accountId, w.now, LIMITS);
  expect(expiry).toBeGreaterThan(w.now);
  expect(expiry).toBeLessThanOrEqual(w.now + 15 * 60 * 1000 + 60 * 1000);
  // A live gc claim blocks a begin; an expired one (a crashed pass) does not.
  const claim = (expires: number) => w.db.execute("UPDATE backup_account SET upload_session_id = 'gc:x', upload_device_id = 'gc', upload_session_expires_unix_ms = ?", [expires]);
  await claim(w.now + 60 * 1000);
  expect(((await begin(w)).body as Record<string, unknown>).error).toBe("upload_in_progress");
  await claim(w.now - 1);
  expect((await begin(w)).res.status).toBe(200);
});

it("retired_snapshots_after_a_reset_do_not_count_toward_the_cap_of_the_new_library", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, softCapBytes: 700, hardCapBytes: 1000 };
  const first = await uploadSnapshot(w, [1], { size: 550, limits });
  expect(first.commit.status).toBe(200); // 550 + manifest 60 = 610 of 1000
  await retireAccountBackups(w.db, w.accountId, w.now, limits);
  const status = async () => (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now, limits)).json()) as Record<string, any>;
  expect(await status()).toMatchObject({ bytes_stored: 0, soft_cap_reached: false, hard_cap_reached: false });
  expect((await status()).retired_bytes).toBeGreaterThan(0);
  // A first backup of the new library as big as the old one goes through.
  w.now += HOUR;
  const second = await uploadSnapshot(w, [101], { size: 550, limits, extra: { manual: true } });
  expect(second.commit.status).toBe(200);
  expect((await w.db.execute("SELECT bytes_stored FROM backup_account", []))[0].bytes_stored).toBe(610);
  // The retired objects are still there for their 30 days; GC keeps them and keeps the count live-only.
  w.now += DAY;
  await gcAccount(w.db, w.bucket, w.accountId, w.now, limits);
  expect(w.bucket.keys()).toContain(chunkKey(w.accountId, chunkId(1)));
  expect((await w.db.execute("SELECT bytes_stored FROM backup_account", []))[0].bytes_stored).toBe(610);
  // New puts are still held to the cap by the live total.
  const b = await begin(w, { manual: true }, limits);
  const t = b.body.token as string;
  expect((await handleBackupChunkPut(bearer("/c", t, "PUT", sealedBytes(450)), w.env, chunkId(102), w.db, w.now, limits)).status).toBe(403);
});

// ---------------------------------------------------------------------------------------------
// Round 4: retired bytes are bounded so reset loops cannot buy unlimited storage

it("a_second_reset_while_a_cap_of_retired_bytes_is_held_refuses_uploads_until_the_purge_runs", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, softCapBytes: 700, hardCapBytes: 1000 };
  expect((await uploadSnapshot(w, [1], { size: 550, limits })).commit.status).toBe(200); // 610
  await retireAccountBackups(w.db, w.accountId, w.now, limits); // retired 610 <= cap: a normal reset
  w.now += HOUR;
  expect((await uploadSnapshot(w, [101], { size: 550, limits, extra: { manual: true } })).commit.status).toBe(200);
  await retireAccountBackups(w.db, w.accountId, w.now, limits); // retired about 1220 > cap
  w.now += HOUR;
  const refused = await begin(w, { manual: true }, limits);
  expect([refused.res.status, refused.body.error]).toEqual([403, "backup_cap_reached"]);
  expect(refused.body.retired_bytes).toBeGreaterThan(limits.hardCapBytes);
  expect(await slotOf(w)).toEqual({ s: null, d: null });
  // The first retirement is purged after 30 days, the second a little later; uploads work again.
  w.now += 31 * DAY;
  expect(await runPurges(w.db, w.bucket, w.now, limits)).toBe(2);
  await w.db.execute("UPDATE account SET plan_until_unix_ms = ?", [w.now + 20 * DAY]); // the plan is still running
  expect((await begin(w, { manual: true }, limits)).res.status).toBe(200);
});

it("commit_refuses_when_live_plus_retired_bytes_pass_twice_the_cap", async () => {
  const w = await world("plus");
  const limits: BackupLimits = { ...LIMITS, hardCapBytes: 1000 };
  const b = await begin(w, {}, limits);
  const token = b.body.token as string;
  await handleBackupChunkPut(bearer("/c", token, "PUT", sealedBytes(500)), w.env, chunkId(1), w.db, w.now, limits);
  await handleBackupManifestPut(bearer("/m", token, "PUT", sealedBytes(60)), w.env, w.db, w.now, limits);
  // Retired rows appear after begin (a reset elsewhere) and hold 1,500 bytes: 560 + 1,500 > 2,000.
  await w.db.execute("INSERT INTO backup_snapshot (id, account_id, series_id, kind, created_at_unix_ms, retired_at_unix_ms, bytes, chunk_count, chunk_ids) VALUES ('old', ?, 's', 'daily', 1, 2, 1500, 0, '')", [w.accountId]);
  const c = await handleBackupCommit(bearerJson("/c", token, { chunkIds: [chunkId(1)] }), w.env, w.db, w.now, limits);
  expect([c.status, ((await c.json()) as Record<string, unknown>).error]).toEqual([403, "backup_cap_reached"]);
});

// ---------------------------------------------------------------------------------------------
// "Remove from backups too", the status device fields, and the key-replaced email (phase 3, PR b)

const removeAll = (w: World, key = "mac-key", limits = LIMITS, now = w.now, extra: object = { confirm: "remove_all" }) => handleBackupRemoveAll(json(authBody(extra, key)), w.env, w.db, now, limits);
const statusOf = async (w: World) => (await (await handleBackupStatus(json(authBody()), w.env, w.db, w.now)).json()) as Record<string, any>;
const objectsOf = (w: World) => [...w.bucket.objects.keys()].filter((k) => k.startsWith(accountPrefix(w.accountId)));

it("remove_all_deletes_every_snapshot_and_chunk_of_the_account_only", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2, 3]);
  await uploadSnapshot(w, [3, 4], { extra: { manual: true } });
  // Another account's objects sit beside ours and must survive.
  const other = chunkKey("other-account", chunkId(9));
  await w.bucket.put(other, new Uint8Array(100).buffer as ArrayBuffer);
  expect(objectsOf(w).length).toBeGreaterThanOrEqual(6);
  const res = await removeAll(w);
  expect(res.status).toBe(200);
  expect(await res.json()).toMatchObject({ removed_snapshots: 2, done: true });
  expect(objectsOf(w)).toEqual([]);
  expect(w.bucket.objects.has(other)).toBe(true);
  expect(await w.db.execute("SELECT id FROM backup_snapshot WHERE account_id = ?", [w.accountId])).toEqual([]);
  const s = await statusOf(w);
  expect(s.bytes_stored).toBe(0);
  expect(s.last_backup_at).toBeNull();
  expect(s.last_backup_device_id).toBeNull();
});

it("remove_all_leaves_retired_backups_to_their_own_30_day_rule", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2]);
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  await uploadSnapshot(w, [5, 6], { extra: { manual: true } });
  const retiredBefore = await w.db.execute("SELECT id FROM backup_snapshot WHERE account_id = ? AND retired_at_unix_ms IS NOT NULL", [w.accountId]);
  expect(retiredBefore.length).toBe(1);
  const res = await removeAll(w);
  expect(await res.json()).toMatchObject({ removed_snapshots: 1, done: true });
  expect((await w.db.execute("SELECT id FROM backup_snapshot WHERE account_id = ? AND retired_at_unix_ms IS NOT NULL", [w.accountId])).length).toBe(1);
  const keys = objectsOf(w);
  expect(keys.some((k) => k.endsWith(chunkId(1)))).toBe(true); // the retired snapshot's chunks stay
  expect(keys.some((k) => k.endsWith(chunkId(5)))).toBe(false);
});

it("remove_all_is_refused_for_a_phone_free_and_long_lapsed_accounts_but_allowed_in_the_grace", async () => {
  const w = await world("plus");
  await accounts.enrollDevice(w.db, w.accountId, "phone-key", "approved", 4, "ios");
  expect((await removeAll(w, "phone-key")).status).toBe(403);
  await uploadSnapshot(w, [1]);
  await w.db.execute("UPDATE account SET plan_until_unix_ms = ? WHERE id = ?", [NOW - DAY, w.accountId]);
  expect((await removeAll(w)).status).toBe(200); // restore_only: allowed
  expect((await removeAll(await world("free"))).status).toBe(403);
  expect((await removeAll(await world("lapsed-31d"))).status).toBe(403);
  const unlisted = await world("plus", { BACKUP_EMAILS: "someone-else@example.com" });
  expect(await (await removeAll(unlisted)).json()).toMatchObject({ error: "backups_not_available", reason: "not_rolled_out" });
});

it("remove_all_answers_409_while_an_upload_holds_the_slot_and_deletes_nothing", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  const b = await begin(w, { manual: true }); // a live upload session
  expect(b.res.status).toBe(200);
  const before = objectsOf(w).length;
  const res = await removeAll(w);
  expect([res.status, await res.json()]).toEqual([409, { error: "upload_in_progress" }]);
  expect(objectsOf(w).length).toBe(before);
  expect((await w.db.execute("SELECT id FROM backup_snapshot WHERE account_id = ?", [w.accountId])).length).toBe(1);
});

it("remove_all_resumes_when_a_pass_is_cut_short_and_frees_the_slot_each_time", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2, 3]);
  const first = await removeAll(w, "mac-key", { ...LIMITS, gcDeleteCallsPerAccount: 0 });
  expect(await first.json()).toMatchObject({ removed_snapshots: 1, removed_objects: 0, done: false });
  expect(objectsOf(w).length).toBeGreaterThan(0);
  const second = await removeAll(w);
  expect(await second.json()).toMatchObject({ done: true });
  expect(objectsOf(w)).toEqual([]);
  expect((await w.db.execute("SELECT upload_session_id FROM backup_account WHERE account_id = ?", [w.accountId]))[0].upload_session_id).toBeNull();
});

it("after_remove_all_the_next_backup_is_not_already_done", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  expect((await begin(w)).res.status).toBe(409); // already_done today
  await removeAll(w);
  const again = await begin(w);
  expect(again.res.status).toBe(200);
});

it("status_names_the_computer_that_made_the_newest_verified_backup", async () => {
  const w = await world("plus");
  let s = await statusOf(w);
  expect(s.series_devices).toEqual([]);
  expect(s.last_backup_device_id).toBeNull();
  await uploadSnapshot(w, [1]);
  s = await statusOf(w);
  expect(s.last_backup_device_id).toBe(w.deviceId);
  expect(s.series_devices).toEqual([{ device_id: w.deviceId, last_backup_at: expect.any(Number) }]);
  // A second computer that began but never verified has a series with no backup yet.
  const second = await accounts.enrollDevice(w.db, w.accountId, "mac2-key", "approved", 7, "mac");
  const b2 = await handleBackupBegin(json(authBody({ mode: "upload" }, "mac2-key")), w.env, w.db, w.now);
  expect(b2.status).toBe(200);
  s = await statusOf(w);
  expect(s.last_backup_device_id).toBe(w.deviceId);
  // A series with no live verified backup is not listed (it has nothing to name).
  expect(s.series_devices).toEqual([{ device_id: w.deviceId, last_backup_at: expect.any(Number) }]);
  expect(s.series_devices.some((d: { device_id: string }) => d.device_id === second.id)).toBe(false);
});

it("replacing_the_recovery_key_emails_the_owner_but_the_first_key_does_not", async () => {
  const sent: { to: string[]; subject: string; text: string }[] = [];
  const fetcher = (async (_url: unknown, init: { body: string }) => {
    sent.push(JSON.parse(init.body));
    return new Response("{}", { status: 200 });
  }) as unknown as typeof fetch;
  const w = await world("free", { RESEND_API_KEY: "re_test" });
  const keys = await recoveryKeypair();
  const first = await handleRecoveryPut(json(authBody({ blob: BLOB, verifierPublicKey: keys.publicKey, version: 1 })), w.env, w.db, w.now, LIMITS, fetcher);
  expect(first.status).toBe(200);
  expect(sent).toEqual([]);
  const fresh = await recoveryKeypair();
  const proof = await replaceProof(w, keys, fresh.publicKey);
  const second = await handleRecoveryPut(json(authBody({ blob: RBLOB2, verifierPublicKey: fresh.publicKey, version: 1, ...proof })), w.env, w.db, w.now, LIMITS, fetcher);
  expect(second.status).toBe(200);
  expect(sent.length).toBe(1);
  expect(sent[0].to).toEqual(["owner@example.com"]);
  expect(sent[0].subject).toBe("Your Whimbrel recovery key was replaced");
  expect(JSON.stringify(sent[0])).not.toContain(RBLOB2);
  expect(JSON.stringify(sent[0])).not.toContain(fresh.publicKey);
  // A refused replacement sends nothing.
  const refused = await handleRecoveryPut(json(authBody({ blob: BLOB, verifierPublicKey: keys.publicKey, version: 1 })), w.env, w.db, w.now, LIMITS, fetcher);
  expect(refused.status).toBe(403);
  expect(sent.length).toBe(1);
});

it("replacing_the_recovery_key_sends_nothing_without_a_resend_key", async () => {
  let calls = 0;
  const fetcher = (async () => {
    calls++;
    return new Response("{}");
  }) as unknown as typeof fetch;
  const { w, keys } = await recoveryWorld("free");
  const fresh = await recoveryKeypair();
  const proof = await replaceProof(w, keys, fresh.publicKey);
  const res = await handleRecoveryPut(json(authBody({ blob: RBLOB2, verifierPublicKey: fresh.publicKey, version: 1, ...proof })), w.env, w.db, w.now, LIMITS, fetcher);
  expect(res.status).toBe(200);
  expect(calls).toBe(0);
});

// ---- review fixes for PR (b) ----

it("a_before_restore_snapshot_moves_neither_the_time_nor_the_name", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1], { extra: { kind: "before_restore" } });
  const s = await statusOf(w);
  // `last_backup_at` is for daily backups only, so the phone never sees a time without a name.
  expect(s.last_backup_at).toBeNull();
  expect(s.last_backup_device_id).toBeNull();
  expect(s.series_devices).toEqual([]);
});

it("a_manual_only_series_is_named_too", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1], { extra: { manual: true } }); // "Back up now" is a daily snapshot with the manual flag
  const s = await statusOf(w);
  expect(s.last_backup_at).toEqual(expect.any(Number));
  expect(s.last_backup_device_id).toBe(w.deviceId);
  expect(s.series_devices).toEqual([{ device_id: w.deviceId, last_backup_at: s.last_backup_at }]);
});

it("after_remove_all_stored_bytes_are_zero_while_retired_objects_stay_and_are_reported_separately", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2]);
  await retireAccountBackups(w.db, w.accountId, w.now, LIMITS);
  await uploadSnapshot(w, [5, 6], { extra: { manual: true } });
  const res = await removeAll(w);
  expect(await res.json()).toMatchObject({ done: true });
  const retiredObjectBytes = [...w.bucket.objects.entries()].filter(([k]) => k.startsWith(accountPrefix(w.accountId))).reduce((n, [, o]) => n + o.bytes.byteLength, 0);
  expect(retiredObjectBytes).toBeGreaterThan(0); // chunks 1 and 2 and the retired manifest remain
  const row = (await w.db.execute("SELECT bytes_stored FROM backup_account WHERE account_id = ?", [w.accountId]))[0];
  expect(row.bytes_stored).toBe(0); // retired bytes never count against the cap (they are in retired_bytes)
  const s = await statusOf(w);
  expect(s.retired_bytes).toBeGreaterThan(0);
  expect(s.series_devices).toEqual([]);
});

it("a_failed_delete_midway_still_clears_the_last_backup_time", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1, 2]);
  expect((await statusOf(w)).last_backup_at).not.toBeNull();
  w.bucket.delete = async () => {
    throw new Error("r2 down");
  };
  vi.spyOn(console, "error").mockImplementation(() => {});
  const res = await removeAll(w);
  expect(res.status).toBe(502); // backendError
  const s = await statusOf(w);
  expect(s.last_backup_at).toBeNull(); // the rows are gone, so no backup is claimed
  expect(s.last_backup_device_id).toBeNull();
});

it("an_identical_recovery_put_does_not_email_and_a_real_replacement_does_not_wait_for_resend", async () => {
  const sent: string[] = [];
  let release: () => void = () => {};
  const gate = new Promise<void>((r) => (release = r));
  const fetcher = (async (_u: unknown, init: { body: string }) => {
    await gate;
    sent.push(JSON.parse(init.body).subject);
    return new Response("{}", { status: 200 });
  }) as unknown as typeof fetch;
  const pending: Promise<unknown>[] = [];
  const waitUntil = (p: Promise<unknown>) => void pending.push(p);
  const w = await world("free", { RESEND_API_KEY: "re_test" });
  const keys = await recoveryKeypair();
  await handleRecoveryPut(json(authBody({ blob: BLOB, verifierPublicKey: keys.publicKey, version: 1 })), w.env, w.db, w.now, LIMITS, fetcher, waitUntil);
  // The same key and blob again (a lost response retried), with a valid proof: stored, no mail.
  const same = await replaceProof(w, keys, keys.publicKey);
  const again = await handleRecoveryPut(json(authBody({ blob: BLOB, verifierPublicKey: keys.publicKey, version: 1, ...same })), w.env, w.db, w.now, LIMITS, fetcher, waitUntil);
  expect(again.status).toBe(200);
  expect(pending.length).toBe(0);
  // Confirming (issue 1383): the same key, locked afresh, so the blob differs. Not a replacement: no mail.
  const confirm = await replaceProof(w, keys, keys.publicKey);
  const confirmed = await handleRecoveryPut(json(authBody({ blob: RBLOB2, verifierPublicKey: keys.publicKey, version: 1, ...confirm })), w.env, w.db, w.now, LIMITS, fetcher, waitUntil);
  expect(confirmed.status).toBe(200);
  expect(pending.length).toBe(0);
  // A real replacement answers at once (Resend is still blocked) and mails through waitUntil.
  const fresh = await recoveryKeypair();
  const proof = await replaceProof(w, keys, fresh.publicKey);
  const res = await handleRecoveryPut(json(authBody({ blob: RBLOB2, verifierPublicKey: fresh.publicKey, version: 1, ...proof })), w.env, w.db, w.now, LIMITS, fetcher, waitUntil);
  expect(res.status).toBe(200);
  expect(pending.length).toBe(1);
  expect(sent).toEqual([]);
  release();
  await Promise.all(pending);
  expect(sent).toEqual(["Your Whimbrel recovery key was replaced"]);
});

it("remove_all_needs_an_explicit_confirm_and_is_rate_limited_per_account", async () => {
  const w = await world("plus");
  await uploadSnapshot(w, [1]);
  for (const extra of [{}, { confirm: "yes" }, { confirm: true }]) {
    const r = await removeAll(w, "mac-key", LIMITS, w.now, extra);
    expect([r.status, await r.json()]).toEqual([400, { error: "confirm_required" }]);
  }
  expect((await w.db.execute("SELECT id FROM backup_snapshot WHERE account_id = ?", [w.accountId])).length).toBe(1);
  for (let i = 0; i < 10; i++) expect((await removeAll(w)).status).toBe(200);
  expect((await removeAll(w)).status).toBe(429);
});
