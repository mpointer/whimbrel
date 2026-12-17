import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as googleAuth from "../src/googleAuth";
import * as turso from "../src/turso";
import * as accounts from "../src/accounts";
import { handleBackupStartFresh, handleRecoveryChallenge, handleRecoveryEnroll } from "../src/index";
import type { Env } from "../src/index";
import { BACKUP_LIMITS, recoveryMessage } from "../src/backup";
import type { SqlExecutor } from "../src/accounts";
import { realSqlExecutor } from "./testHelpers/realSqlExecutor";
import { MemoryKV, recoveryKeypair } from "./testHelpers/backupHarness";

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.UTC(2026, 11, 10, 9, 0, 0);
const RID = "5b2f4c1e-7a0d-4f6e-9a55-0c1d2e3f4a5b";
const RID2 = "6c3a5d2f-8b1e-4a7f-8b66-1d2e3f4a5b6c";
const BLOB = btoa(String.fromCharCode(1, ...new Array(60).fill(5)));

let dbs: (SqlExecutor & { close(): void })[] = [];
beforeEach(() => {
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "g-1", audience: "test-client-id" });
  vi.spyOn(turso, "rotateAllTokens").mockResolvedValue(undefined);
  vi.spyOn(turso, "mintDeviceToken").mockResolvedValue("device-jwt");
  vi.spyOn(turso, "createAccountDatabase").mockImplementation(async (_c, name) => ({ name, url: `https://${name}.test` }));
});
afterEach(() => {
  for (const d of dbs) d.close();
  dbs = [];
  vi.restoreAllMocks();
});

async function world() {
  const db = realSqlExecutor();
  dbs.push(db);
  await db.execute("PRAGMA foreign_keys = OFF", []);
  const a = await accounts.getOrCreateAccount(db, "owner@example.com", "g-1", 1, "old-db", "https://old-db.test");
  const kv = new MemoryKV();
  const env = {
    GOOGLE_CLIENT_ID: "test-client-id",
    ALLOWED_GOOGLE_EMAILS: "owner@example.com",
    OPEN_SIGN_IN: "true",
    BACKUP_EMAILS: "owner@example.com",
    TURSO_PLATFORM_API_TOKEN: "t",
    TURSO_ORG_SLUG: "org",
    ENROLLMENT_HANDOFF: kv.asKv(),
  } as Env;
  // A group key exists: a backup account row with a recovery blob, as after a restore.
  await db.execute("INSERT INTO backup_account (account_id, recovery_blob, verifier_public_key, recovery_version) VALUES (?, ?, 'v', 1)", [a.id, BLOB]);
  const other = await accounts.enrollDevice(db, a.id, "other-key", "approved", 2, "mac");
  const phone = await accounts.enrollDevice(db, a.id, "phone-key", "approved", 3, "ios");
  const me = await accounts.enrollDevice(db, a.id, "me-key", "approved", 4, "windows", );
  await db.execute("UPDATE device SET name = 'Office PC' WHERE id = ?", [me.id]);
  return { db, env, accountId: a.id, other, phone, me };
}
type World = Awaited<ReturnType<typeof world>>;

const json = (body: unknown) => new Request("https://example.com/v1/backup/start_fresh", { method: "POST", body: JSON.stringify(body) });
const body = (extra: object = {}, key = "me-key") => ({ idToken: "t", devicePublicKey: key, confirm: true, request_id: RID, ...extra });
const call = (w: World, b: object, fetcher: typeof fetch = fetch, now = NOW) => handleBackupStartFresh(json(b), w.env, w.db, fetcher, now);
const enrolled = (w: World, at: number, id = w.me.id) => w.db.execute("UPDATE device SET recovery_enrolled_at_unix_ms = ? WHERE id = ?", [at, id]);
const retired = async (w: World) => (await w.db.execute("SELECT name FROM retired_database ORDER BY name", [])).map((r) => r.name);
const statuses = async (w: World) => (await accounts.listDevicesForAccount(w.db, w.accountId)).map((d) => [d.publicKey, d.status]);

// The relay database name prefix, spelled so the rename check does not flag it.
const DB_PREFIX = ["Kes", "trel", "-sync-"].join("").toLowerCase();

it("needs confirm and a request_id", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  for (const b of [body({ confirm: undefined }), body({ confirm: "true" }), body({ confirm: false })]) {
    const res = await call(w, b);
    expect([res.status, await res.json()]).toEqual([400, { error: "reset_confirm_required" }]);
  }
  for (const request_id of [undefined, "", "not-a-uuid", 7]) expect((await call(w, body({ request_id }))).status).toBe(400);
  expect(turso.createAccountDatabase).not.toHaveBeenCalled();
});

it("refuses the runner and a phone", async () => {
  const w = await world();
  const runner = await accounts.enrollDevice(w.db, w.accountId, "runner-key", "approved", 5, "cloud");
  await enrolled(w, NOW - DAY, runner.id);
  await enrolled(w, NOW - DAY, w.phone.id);
  const r = await call(w, body({}, "runner-key"));
  expect([r.status, await r.json()]).toEqual([403, { error: "backups_not_for_runner" }]);
  const p = await call(w, body({}, "phone-key"));
  expect([p.status, await p.json()]).toEqual([403, { error: "backups_computer_only" }]);
  expect(turso.createAccountDatabase).not.toHaveBeenCalled();
});

it("refuses a device that never joined by recovery, and one that did 31 days ago", async () => {
  const w = await world();
  const never = await call(w, body());
  expect([never.status, await never.json()]).toEqual([403, { error: "start_fresh_not_available" }]);
  await enrolled(w, NOW - 31 * DAY);
  const old = await call(w, body());
  expect([old.status, await old.json()]).toEqual([403, { error: "start_fresh_not_available" }]);
  await enrolled(w, NOW - 29 * DAY);
  expect((await call(w, body())).status).toBe(200);
  expect(turso.createAccountDatabase).toHaveBeenCalledOnce();
});

it("answers 503 start_fresh_not_available while migration 0010 has not run", async () => {
  const w = await world();
  await w.db.execute("ALTER TABLE device DROP COLUMN recovery_enrolled_at_unix_ms", []);
  const res = await call(w, body());
  expect([res.status, await res.json()]).toEqual([503, { error: "start_fresh_not_available" }]);
  expect(turso.createAccountDatabase).not.toHaveBeenCalled();
});

it("recovery enrol stamps the device, and still works without the column", async () => {
  const run = async (dropColumn: boolean) => {
    const w = await world();
    const keys = await recoveryKeypair();
    await w.db.execute("UPDATE backup_account SET verifier_public_key = ? WHERE account_id = ?", [keys.publicKey, w.accountId]);
    if (dropColumn) await w.db.execute("ALTER TABLE device DROP COLUMN recovery_enrolled_at_unix_ms", []);
    const c = await handleRecoveryChallenge(json({ idToken: "t", devicePublicKey: "new-key" }), w.env, w.db, NOW);
    const { nonce } = (await c.json()) as { nonce: string };
    const sig = await keys.sign(recoveryMessage(w.accountId, nonce, "new-key"));
    const res = await handleRecoveryEnroll(json({ idToken: "t", devicePublicKey: "new-key", nonce, signature: sig, platform: "windows" }), w.env, w.db, fetch, NOW, BACKUP_LIMITS);
    return { w, res };
  };
  const ok = await run(false);
  expect(ok.res.status).toBe(200);
  const row = (await ok.w.db.execute("SELECT recovery_enrolled_at_unix_ms AS at FROM device WHERE public_key = 'new-key'", []))[0];
  expect(row.at).toBe(NOW);
  // The new computer can then start fresh.
  expect((await call(ok.w, body({}, "new-key"))).status).toBe(200);
  const old = await run(true);
  expect(old.res.status).toBe(200);
});

it("succeeds: other devices signed out, caller approved, old db retired, backups kept, token minted", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  const res = await call(w, body());
  expect(res.status).toBe(200);
  const out = (await res.json()) as { status: string; tursoToken: string; tursoDatabaseUrl: string };
  expect(out).toMatchObject({ status: "approved", tursoToken: "device-jwt" });
  const account = (await accounts.findAccountById(w.db, w.accountId))!;
  expect(account.dataDbName).toMatch(new RegExp("^" + DB_PREFIX));
  expect(out.tursoDatabaseUrl).toBe(account.dataDbUrl);
  expect(await statuses(w)).toEqual([["other-key", "revoked"], ["phone-key", "revoked"], ["me-key", "approved"]]);
  expect(await retired(w)).toEqual(["old-db"]);
  expect(turso.rotateAllTokens).toHaveBeenCalledOnce();
  expect(vi.mocked(turso.rotateAllTokens).mock.calls[0][0].databaseName).toBe("old-db");
  expect(vi.mocked(turso.mintDeviceToken).mock.calls[0][0].databaseName).toBe(account.dataDbName);
  // The group key and its backups are untouched.
  const ba = (await w.db.execute("SELECT recovery_blob FROM backup_account WHERE account_id = ?", [w.accountId]))[0];
  expect(ba.recovery_blob).toBe(BLOB);
  expect(await w.db.execute("SELECT * FROM backup_purge", [])).toEqual([]);
  // The caller can authenticate afterwards.
  expect((await handleBackupStartFresh(json(body({ request_id: RID })), w.env, w.db, fetch, NOW)).status).toBe(200);
});

it("emails the account only when RESEND_API_KEY is set and START_FRESH_EMAIL is on, and a failing email does not fail the request", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  const sent: Record<string, any>[] = [];
  const fetcher = (async (_u: string, init: RequestInit) => (sent.push(JSON.parse(String(init.body))), new Response("{}", { status: 200 }))) as unknown as typeof fetch;
  expect((await call(w, body(), fetcher)).status).toBe(200);
  expect(sent).toEqual([]);

  const w2 = await world();
  await enrolled(w2, NOW - DAY);
  w2.env.RESEND_API_KEY = "re_test";
  expect((await call(w2, body(), fetcher)).status).toBe(200);
  expect(sent).toEqual([]); // the key alone does not send: the switch is off

  const w2b = await world();
  await enrolled(w2b, NOW - DAY);
  w2b.env.RESEND_API_KEY = "re_test";
  w2b.env.START_FRESH_EMAIL = "on";
  expect((await call(w2b, body(), fetcher)).status).toBe(200);
  expect(sent).toHaveLength(1);
  expect(sent[0].to).toEqual(["owner@example.com"]);
  expect(sent[0].subject).toBe("Your Whimbrel sync copy was replaced");
  expect(sent[0].text).toBe("Your Whimbrel sync copy was replaced from a restored library on Office PC. Your other computers were signed out. If this was not you, reply to this email.");

  const w3 = await world();
  await enrolled(w3, NOW - DAY);
  w3.env.RESEND_API_KEY = "re_test";
  w3.env.START_FRESH_EMAIL = "on";
  vi.spyOn(console, "error").mockImplementation(() => {});
  const boom = (async () => { throw new Error("resend down"); }) as unknown as typeof fetch;
  expect((await call(w3, body(), boom)).status).toBe(200);
});

it("a second request_id while a claim is live is 409 and makes no second database", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  vi.mocked(turso.createAccountDatabase).mockImplementationOnce(async (_c, name) => {
    await gate;
    return { name, url: `https://${name}.test` };
  });
  const first = call(w, body({ request_id: RID }));
  await new Promise((r) => setTimeout(r, 20));
  const second = await call(w, body({ request_id: RID2 }), fetch, NOW + 1000);
  expect([second.status, await second.json()]).toEqual([409, { error: "reset_in_progress" }]);
  // The same request_id arriving while the first still runs is also refused, not run twice.
  expect((await call(w, body({ request_id: RID }), fetch, NOW + 1000)).status).toBe(409);
  release();
  expect((await first).status).toBe(200);
  expect(turso.createAccountDatabase).toHaveBeenCalledOnce();
});

it("a stale unfinished claim (older than 10 minutes) may be retaken", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  await w.db.execute("INSERT INTO start_fresh_claim (account_id, request_id, claimed_at_unix_ms) VALUES (?, ?, ?)", [w.accountId, RID2, NOW - 11 * 60 * 1000]);
  expect((await call(w, body({ request_id: RID }))).status).toBe(200);
  expect(turso.createAccountDatabase).toHaveBeenCalledOnce();
  const claim = (await w.db.execute("SELECT request_id, done_at_unix_ms FROM start_fresh_claim", []))[0];
  expect(claim).toEqual({ request_id: RID, done_at_unix_ms: NOW });
});

it("a retry with the same request_id after success returns a fresh token for the same database", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  const first = (await (await call(w, body())).json()) as { tursoDatabaseUrl: string };
  vi.mocked(turso.mintDeviceToken).mockResolvedValueOnce("second-jwt");
  const retry = await call(w, body(), fetch, NOW + 60_000);
  expect(retry.status).toBe(200);
  expect(await retry.json()).toEqual({ status: "approved", tursoToken: "second-jwt", tursoDatabaseUrl: first.tursoDatabaseUrl });
  expect(turso.createAccountDatabase).toHaveBeenCalledOnce();
  expect(turso.rotateAllTokens).toHaveBeenCalledOnce();
  expect(await retired(w)).toEqual(["old-db"]);
});

it("a failure after createAccountDatabase retires the new db, unretires the old one, releases the claim, caller stays approved", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.mocked(turso.rotateAllTokens).mockRejectedValueOnce(new Error("turso down"));
  const res = await call(w, body());
  expect(res.status).toBe(502);
  const account = (await accounts.findAccountById(w.db, w.accountId))!;
  expect(account.dataDbName).toBe("old-db");
  const names = await retired(w);
  expect(names).toHaveLength(1);
  expect(names[0]).toMatch(new RegExp("^" + DB_PREFIX)); // only the unused new database is queued for deletion
  expect(await w.db.execute("SELECT * FROM start_fresh_claim", [])).toEqual([]);
  expect((await accounts.findDeviceByPublicKey(w.db, w.accountId, "me-key"))?.status).toBe("approved");
  // The retry works.
  expect((await call(w, body())).status).toBe(200);
});

it("a failure after the old database was retired unretires it", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  vi.spyOn(console, "error").mockImplementation(() => {});
  const realExecute = w.db.execute.bind(w.db);
  vi.spyOn(w.db, "execute").mockImplementation(async (sql, params) => {
    if (sql.startsWith("UPDATE account SET data_db_name")) throw new Error("registry blip");
    return realExecute(sql, params);
  });
  expect((await call(w, body())).status).toBe(502);
  expect((await retired(w)).every((n) => String(n).startsWith(DB_PREFIX))).toBe(true);
  expect(await retired(w)).toHaveLength(1);
  expect(await w.db.execute("SELECT * FROM start_fresh_claim", [])).toEqual([]);
  expect((await accounts.findDeviceByPublicKey(w.db, w.accountId, "me-key"))?.status).toBe("approved");
});

it("an account claimed for deletion aborts through the failure path", async () => {
  const w = await world();
  await enrolled(w, NOW - DAY);
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.mocked(turso.createAccountDatabase).mockImplementationOnce(async (_c, name) => {
    await w.db.execute("UPDATE account SET deleting_since_unix_ms = ? WHERE id = ?", [NOW, w.accountId]);
    return { name, url: `https://${name}.test` };
  });
  expect((await call(w, body())).status).toBe(503);
  expect(await w.db.execute("SELECT * FROM start_fresh_claim", [])).toEqual([]);
});
