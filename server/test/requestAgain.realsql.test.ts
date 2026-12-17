import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as googleAuth from "../src/googleAuth";
import * as turso from "../src/turso";
import * as accounts from "../src/accounts";
import * as backup from "../src/backup";
import { handleGoogleAuth } from "../src/index";
import type { Env } from "../src/index";
import { realSqlExecutor } from "./testHelpers/realSqlExecutor";

// #1339: a device removed from sync can ask to join again, by hand, and waits for another device's approval.

const env = {
  GOOGLE_CLIENT_ID: "desktop-client",
  OPEN_SIGN_IN: "true",
  UNLIMITED_EMAILS: "owner@example.com",
  ENROLLMENT_HANDOFF: { get: async () => null, put: async () => {}, delete: async () => {} },
} as unknown as Env;

const post = (body: unknown) => new Request("https://example.com/v1/auth/google", { method: "POST", body: JSON.stringify(body) });

let db: ReturnType<typeof realSqlExecutor>;
const auth = (key: string, extra: object = {}) => handleGoogleAuth(post({ idToken: "t", devicePublicKey: key, ...extra }), env, db);
const rowsFor = async (key: string) => db.execute("SELECT id, status, public_key FROM device WHERE public_key = ?", [key]);
const accountId = async () => (await accounts.findAccountByGoogleSub(db, "sub-1"))!.id;

beforeEach(async () => {
  vi.restoreAllMocks();
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "sub-1", audience: "desktop-client" });
  vi.spyOn(turso, "createAccountDatabase").mockResolvedValue({ name: "db-1", url: "https://db-1" });
  vi.spyOn(turso, "mintDeviceToken").mockResolvedValue("jwt");
  db = realSqlExecutor();
  // The first device is approved at once; the second waits, then is approved and removed.
  expect((await auth("pc")).status).toBe(200);
  expect(await (await auth("mac")).json()).toEqual({ status: "pending" });
  const [mac] = await rowsFor("mac");
  await db.execute("UPDATE device SET status = 'approved' WHERE id = ?", [mac.id]);
  await accounts.revokeDevice(db, mac.id as string, 2000);
});
afterEach(() => db.close());

it("still refuses a removed device that did not ask", async () => {
  const res = await auth("mac");
  expect(res.status).toBe(403);
  expect(await res.json()).toEqual({ error: "device revoked" });
  expect(await auth("mac", { startFresh: true }).then((r) => r.status)).toBe(403);
});

it("lets a removed device ask again: a new pending device with the same key, the revoked row kept", async () => {
  const [old] = await rowsFor("mac");
  const res = await auth("mac", { startFresh: true, requestAgain: true });
  expect(await res.json()).toEqual({ status: "pending" });
  const [now] = await rowsFor("mac");
  expect(now.status).toBe("pending");
  expect(now.id).not.toBe(old.id);
  const kept = await db.execute("SELECT status, public_key FROM device WHERE id = ?", [old.id]);
  expect(kept).toEqual([{ status: "revoked", public_key: `mac${accounts.RETIRED_KEY_MARK}${old.id}` }]);
  // Its later renewals poll as pending, and never get a token before approval.
  expect(await (await auth("mac")).json()).toEqual({ status: "pending" });
});

it("marks a retired key once, whatever the order of two requests", async () => {
  const [old] = await rowsFor("mac");
  expect(await accounts.retireRevokedDeviceKey(db, old.id as string, "mac")).toBe(true);
  expect(await accounts.retireRevokedDeviceKey(db, old.id as string, "mac")).toBe(false);
  const kept = await db.execute("SELECT public_key FROM device WHERE id = ?", [old.id]);
  expect(kept).toEqual([{ public_key: `mac${accounts.RETIRED_KEY_MARK}${old.id}` }]);
});

it("approves at once only when no other device is active, as for any new device", async () => {
  const [pc] = await rowsFor("pc");
  await accounts.revokeDevice(db, pc.id as string, 3000);
  const res = await auth("mac", { requestAgain: true });
  expect(res.status).toBe(200);
  expect(((await res.json()) as { status: string }).status).toBe("approved");
});

it("keeps the recovery-key warning for a removed device that set the key", async () => {
  const [old] = await rowsFor("mac");
  const id = await accountId();
  await backup.ensureBackupAccount(db, id);
  await db.execute("UPDATE backup_account SET recovery_blob = 'b', recovery_set_by_device = ? WHERE account_id = ?", [old.id, id]);
  expect(await backup.recoveryNeedsReconfirm(db, id)).toBe(true);
  await auth("mac", { requestAgain: true });
  expect(await backup.recoveryNeedsReconfirm(db, id)).toBe(true);
});

it("puts the key back when the new enrolment is refused, so nothing enrols it later without asking", async () => {
  const [old] = await rowsFor("mac");
  vi.spyOn(accounts, "enrollDevice").mockRejectedValueOnce(new Error("boom"));
  expect((await auth("mac", { requestAgain: true })).status).toBeGreaterThanOrEqual(500);
  const back = await db.execute("SELECT status, public_key FROM device WHERE id = ?", [old.id]);
  expect(back).toEqual([{ status: "revoked", public_key: "mac" }]);
  expect(await auth("mac").then((r) => r.status)).toBe(403);
});
