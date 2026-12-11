import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as googleAuth from "../src/googleAuth";
import * as turso from "../src/turso";
import * as accounts from "../src/accounts";
import { handleDeleteAccount, handleGoogleAuth } from "../src/index";
import type { Env } from "../src/index";
import { realSqlExecutor } from "./testHelpers/realSqlExecutor";

// "Delete my sync account" must stick: the account's other devices can't recreate it silently.

const env = {
  GOOGLE_CLIENT_ID: "desktop-client",
  GOOGLE_IOS_CLIENT_ID: "ios-client",
  OPEN_SIGN_IN: "true",
  UNLIMITED_EMAILS: "owner@example.com",
  ENROLLMENT_HANDOFF: { get: async () => null, put: async () => {}, delete: async () => {} },
} as unknown as Env;

const post = (path: string, body: unknown) => new Request(`https://example.com${path}`, { method: "POST", body: JSON.stringify(body) });

let db: ReturnType<typeof realSqlExecutor>;
let createDb: ReturnType<typeof vi.spyOn>;
const auth = (key: string, extra: object = {}) => handleGoogleAuth(post("/v1/auth/google", { idToken: "t", devicePublicKey: key, ...extra }), env, db);
const remove = (key: string) => handleDeleteAccount(post("/v1/account/delete", { idToken: "t", devicePublicKey: key, confirm: true }), env, db);
const recorded = async () => (await db.execute("SELECT key_hash FROM deleted_device", [])).length;

beforeEach(async () => {
  vi.restoreAllMocks();
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "sub-1", audience: "desktop-client" });
  createDb = vi.spyOn(turso, "createAccountDatabase").mockResolvedValue({ name: "db-1", url: "https://db-1" });
  vi.spyOn(turso, "deleteAccountDatabase").mockResolvedValue(undefined);
  vi.spyOn(turso, "mintDeviceToken").mockResolvedValue("jwt");
  db = realSqlExecutor();
  // deleteAccountRows deletes the account row before its devices; Turso does not enforce the foreign key.
  await db.execute("PRAGMA foreign_keys = OFF", []);
  expect((await auth("mac")).status).toBe(200);
  expect((await auth("pc")).status).toBe(200);
});
afterEach(() => db.close());

it("refuses to recreate the account for another device of a deleted account", async () => {
  expect((await remove("mac")).status).toBe(200);
  createDb.mockClear();
  const res = await auth("pc");
  expect(res.status).toBe(403);
  expect(await res.json()).toEqual({ error: "account_deleted" });
  expect(createDb).not.toHaveBeenCalled();
  expect(await accounts.findAccountByGoogleSub(db, "sub-1")).toBeNull();
});

it("records a hash only, and not the device that asked", async () => {
  await remove("mac");
  const rows = await db.execute("SELECT * FROM deleted_device", []);
  expect(rows).toHaveLength(1);
  expect(rows[0].key_hash).toMatch(/^[0-9a-f]{64}$/);
  expect((await auth("mac")).status).toBe(200);
});

it("lets a recorded device start again when asked by hand, and forgets it", async () => {
  await remove("mac");
  expect((await auth("pc", { startFresh: true })).status).toBe(200);
  expect(await recorded()).toBe(0);
});

it("lets a recorded device join an account made again elsewhere", async () => {
  await remove("mac");
  await auth("mac");
  const res = await auth("pc");
  expect(await res.json()).toEqual({ status: "pending" });
  expect(await recorded()).toBe(0);
});

it("works as before while migration 0009 is not applied", async () => {
  await db.execute("DROP TABLE deleted_device", []);
  expect((await remove("mac")).status).toBe(200);
  expect((await auth("pc")).status).toBe(200);
});

it("forgets records after 12 months", async () => {
  await remove("mac");
  await accounts.pruneDeletedDevices(db, Date.now() + 300 * 86_400_000);
  expect(await recorded()).toBe(1);
  await accounts.pruneDeletedDevices(db, Date.now() + 366 * 86_400_000);
  expect(await recorded()).toBe(0);
});

it("tells a recorded phone that the account was deleted", async () => {
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "sub-1", audience: "ios-client" });
  expect((await auth("phone")).status).toBe(200);
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "sub-1", audience: "desktop-client" });
  await remove("mac");
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "sub-1", audience: "ios-client" });
  const res = await auth("phone");
  expect(res.status).toBe(403);
  expect(await res.json()).toEqual({ error: "account_deleted" });
});
