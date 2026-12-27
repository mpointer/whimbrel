import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as turso from "../src/turso";
import * as accounts from "../src/accounts";
import { recordListed } from "../src/backup";
import { runInactivity } from "../src/inactivity";
import type { Env } from "../src/index";
import { realSqlExecutor } from "./testHelpers/realSqlExecutor";

// The inactive-account cleanup and the 30 days' notice for accounts taken off UNLIMITED_EMAILS.

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.UTC(2026, 11, 1, 9, 0, 0);
const EMAIL = "a@example.com";

const env = (overrides: Partial<Env> = {}): Env =>
  ({ TURSO_PLATFORM_API_TOKEN: "p", TURSO_ORG_SLUG: "org", RESEND_API_KEY: "re_test", ...overrides }) as Env;

let mails: { to: string[]; subject: string }[] = [];
const fetcher = (async (_url: unknown, init?: RequestInit) => {
  mails.push(JSON.parse(String(init?.body)));
  return new Response("{}", { status: 200 });
}) as unknown as typeof fetch;

beforeEach(() => {
  mails = [];
  vi.restoreAllMocks();
  vi.spyOn(turso, "deleteAccountDatabase").mockResolvedValue(undefined);
  vi.spyOn(console, "error").mockImplementation(() => {});
});

let dbs: ReturnType<typeof realSqlExecutor>[] = [];
afterEach(() => {
  for (const db of dbs) db.close();
  dbs = [];
});

/** One account: last contact and plan end both 400 days ago, no AI credit. */
async function world() {
  const db = realSqlExecutor();
  dbs.push(db);
  await db.execute("PRAGMA foreign_keys = OFF", []); // as the other deletion tests do
  const account = await accounts.getOrCreateAccount(db, EMAIL, "sub-a", 1, "db-a", "https://db-a");
  const device = await accounts.enrollDevice(db, account.id, "key-a", "approved", 1, "mac");
  await accounts.touchLastSeen(db, account.id, device.id, NOW - 400 * DAY);
  await db.execute("UPDATE account SET plan_until_unix_ms = ? WHERE id = ?", [NOW - 400 * DAY, account.id]);
  const exists = async () => (await accounts.findAccountById(db, account.id)) !== null;
  const warnedAt = async () => (await db.execute("SELECT warned_at_unix_ms AS w FROM account WHERE id = ?", [account.id]))[0]?.w ?? null;
  const run = (at: number, unlimited = "") => runInactivity(db, env({ UNLIMITED_EMAILS: unlimited }), at, fetcher);
  return { db, account, device, exists, warnedAt, run };
}

/** Listed at NOW - DAY, gone at NOW: what two nightly runs record. */
async function removed() {
  const w = await world();
  await recordListed(w.db, EMAIL, NOW - DAY);
  await recordListed(w.db, "", NOW);
  return w;
}

it("a removed account is warned 14 days before its 30 days end and deleted only after them", async () => {
  const w = await removed();
  expect((await w.run(NOW)).warned).toBe(0);
  expect((await w.run(NOW + 16 * DAY - 1)).warned).toBe(0);
  expect(mails).toEqual([]);
  expect((await w.run(NOW + 16 * DAY)).warned).toBe(1);
  // The date it names is the end of the 30 days, never earlier.
  expect(mails.map((m) => m.subject)).toEqual(["Your Whimbrel sync data will be deleted on December 31, 2026"]);
  expect((await w.run(NOW + 30 * DAY - 1)).deleted).toBe(0);
  expect((await w.run(NOW + 30 * DAY)).deleted).toBe(0); // the warning is exactly 14 days old, not more
  expect(await w.exists()).toBe(true);
  expect((await w.run(NOW + 30 * DAY + 1)).deleted).toBe(1);
  expect(await w.exists()).toBe(false);
});

it("an old warning does not shorten the 30 days: the delete filter and the claim both refuse", async () => {
  const w = await removed();
  await w.db.execute("UPDATE account SET warned_at_unix_ms = ? WHERE id = ?", [NOW - 100 * DAY, w.account.id]);
  expect((await w.run(NOW + 30 * DAY - 1)).deleted).toBe(0);
  // The claim on its own, without the code filter in front of it.
  const claim = (at: number) => accounts.claimInactiveForDeletion(w.db, w.account.id, at, at - 14 * DAY, at - 30 * DAY);
  expect(await claim(NOW + 30 * DAY - 1)).toBe(false);
  expect(await claim(NOW + 30 * DAY)).toBe(true);
});

it("a warning sent before the listing is dropped, so removal needs a new one", async () => {
  const w = await world();
  expect((await w.run(NOW - 100 * DAY)).warned).toBe(1);
  await recordListed(w.db, EMAIL, NOW - DAY);
  expect(await w.warnedAt()).toBeNull();
  await recordListed(w.db, "", NOW);
  mails = [];
  expect((await w.run(NOW)).deleted).toBe(0);
  expect((await w.run(NOW + 16 * DAY)).warned).toBe(1);
  expect(mails).toHaveLength(1);
});

it("an account still marked listed is held when no run has recorded the removal yet", async () => {
  const w = await world();
  await recordListed(w.db, EMAIL, NOW - DAY);
  await w.db.execute("UPDATE account SET warned_at_unix_ms = ? WHERE id = ?", [NOW - 100 * DAY, w.account.id]);
  expect(await w.run(NOW + 365 * DAY)).toMatchObject({ warned: 0, deleted: 0 });
  expect(await accounts.claimInactiveForDeletion(w.db, w.account.id, NOW, NOW - 14 * DAY, NOW - 30 * DAY)).toBe(false);
  await w.db.execute("UPDATE account SET warned_at_unix_ms = NULL WHERE id = ?", [w.account.id]);
  expect((await w.run(NOW + 365 * DAY)).warned).toBe(0);
  expect(await w.exists()).toBe(true);
});

it("contact during the 30 days cancels the deletion", async () => {
  const w = await removed();
  expect((await w.run(NOW + 16 * DAY)).warned).toBe(1);
  await accounts.touchLastSeen(w.db, w.account.id, w.device.id, NOW + 20 * DAY);
  expect((await w.run(NOW + 40 * DAY)).deleted).toBe(0);
  expect(await w.exists()).toBe(true);
});

it("an account never on the list is warned at once and deleted 14 days later, as before", async () => {
  const w = await world();
  expect((await w.run(NOW)).warned).toBe(1);
  expect((await w.run(NOW + 14 * DAY + 1)).deleted).toBe(1);
  expect(await w.exists()).toBe(false);
});

it("without migration 0012 no inactive account is warned or deleted, and the rest of the run still happens", async () => {
  const w = await world();
  await w.db.execute("UPDATE account SET warned_at_unix_ms = ? WHERE id = ?", [NOW - 100 * DAY, w.account.id]);
  await accounts.getOrCreateAccount(w.db, "b@example.com", "sub-b", 1, "db-b", "https://db-b");
  await w.db.execute("UPDATE account SET last_seen_unix_ms = ? WHERE google_sub = 'sub-b'", [NOW - 400 * DAY]);
  await w.db.execute("DROP TABLE backup_listed", []);
  // A swap nobody finished: expiring it is the step after the deletion one.
  const swap = await accounts.enrollDevice(w.db, w.account.id, "key-swap", "pending", 1, "mac");
  await w.db.execute("UPDATE device SET replaces_device_id = ? WHERE id = ?", [w.device.id, swap.id]);
  expect(await w.run(NOW)).toEqual({ warned: 0, deleted: 0, expiredSwaps: 1 });
  expect(mails).toEqual([]);
  expect(await w.exists()).toBe(true);
});
