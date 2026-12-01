import { beforeEach, expect, it, vi } from "vitest";
import { env } from "cloudflare:test";
import type { R2Bucket } from "@cloudflare/workers-types";
import * as googleAuth from "../src/googleAuth";
import type { SqlExecutor } from "../src/accounts";
import {
  BACKUP_LIMITS,
  accountPrefix,
  chunkKey,
  createSession,
  fromB64,
  listAll,
  manifestKey,
  packIds,
  readSession,
  recoveryMessage,
  selectKeep,
  toB64,
  unpackIds,
  verifyRecoveryProof,
  type BackupBucket,
  type SnapRef,
} from "../src/backup";
import { handleBackupChunkGet, handleBackupChunkPut, handleBackupManifestPut } from "../src/index";
import type { Env } from "../src/index";
import { chunkId, recoveryKeypair, sealedBytes } from "./testHelpers/backupHarness";

// What only the Workers runtime can show: a real R2 binding (a known-length body, 1,000-key deletes,
// listing pages), the real KV for sessions, and Ed25519 in workerd. The SQL-backed behaviour is in
// backup.realsql.test.ts.

const DAY = 86_400_000;
const NOW = Date.UTC(2026, 11, 1, 9, 0, 0);

// The session holder check is the only SQL the object routes run: this registry says "yes, live".
const live: SqlExecutor = { execute: async () => [{ ok: 1 }], batch: async (s) => s.map(() => []) };
const bucket = () => env.BACKUPS as unknown as BackupBucket & R2Bucket;
const testEnv = (): Env => ({ ...(env as unknown as Env), GOOGLE_CLIENT_ID: "test-client-id" });

beforeEach(() => {
  vi.restoreAllMocks();
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "g-1", audience: "test-client-id" });
});

it("the wrangler config binds an R2 bucket for backups", () => {
  expect(env.BACKUPS).toBeDefined();
  expect(typeof env.BACKUPS.put).toBe("function");
});

// ---- retention (a port of core/backup/src/retention.rs, with its four tests) ----

const T0 = Date.UTC(2026, 0, 1);
const snap = (id: string, day: number, hour: number): SnapRef => ({ id, createdAtUnixMs: T0 + day * DAY + hour * 3_600_000 });

it("retention keeps the last snapshot of each of the newest 14 days", () => {
  const s: SnapRef[] = [];
  for (let d = 0; d < 20; d++) s.push(snap(`d${d}a`, d, 3), snap(`d${d}b`, d, 20));
  const keep = selectKeep(s, { daily: 14, weekly: 0, monthly: 0 });
  expect(keep.size).toBe(14);
  expect(keep.has("d19b") && keep.has("d6b")).toBe(true);
  expect(keep.has("d19a") || keep.has("d5b")).toBe(false);
});

it("retention weeklies and monthlies reach back about a year, not two", () => {
  const s = Array.from({ length: 400 }, (_, d) => snap(`s${d}`, d, 12));
  const keep = selectKeep(s);
  expect(keep.has("s399") && keep.has("s386")).toBe(true);
  expect(keep.size).toBeGreaterThanOrEqual(14 + 6);
  expect(keep.size).toBeLessThanOrEqual(14 + 8 + 12);
  const oldest = Math.min(...[...keep].map((id) => Number(id.slice(1))));
  expect(oldest).toBeGreaterThanOrEqual(400 - 14 - 7 * 8 - 31 * 12);
  expect(oldest).toBeLessThan(400 - 200);
});

it("retention: a week is an ISO week and a month is a calendar month", () => {
  // 2026-01-01 is a Thursday: ISO week 1. Sunday 2026-01-04 is the last day of that week.
  const s = [snap("thu", 0, 5), snap("sun", 3, 5), snap("mon", 4, 5), snap("jan31", 30, 5), snap("feb1", 31, 5)];
  const weekly = selectKeep(s, { daily: 0, weekly: 100, monthly: 0 });
  expect(weekly.has("sun") && !weekly.has("thu")).toBe(true);
  const monthly = selectKeep(s, { daily: 0, weekly: 0, monthly: 100 });
  expect(monthly.has("jan31") && monthly.has("feb1") && !monthly.has("sun")).toBe(true);
});

it("retention: nothing in, nothing out; and the year boundary belongs to the ISO year", () => {
  expect(selectKeep([]).size).toBe(0);
  // 2025-12-29 (Monday) to 2026-01-04 (Sunday) is ISO week 1 of 2026: Dec 31 and Jan 2 share a week.
  const s = [{ id: "dec31", createdAtUnixMs: Date.UTC(2025, 11, 31, 12) }, { id: "jan2", createdAtUnixMs: Date.UTC(2026, 0, 2, 12) }];
  const keep = selectKeep(s, { daily: 0, weekly: 10, monthly: 0 });
  expect([...keep]).toEqual(["jan2"]);
});

// ---- small pieces ----

it("base64 accepts standard and url-safe, padded or not, and rejects the rest", () => {
  const bytes = Uint8Array.from([251, 255, 190, 1, 2, 3, 4]);
  const std = toB64(bytes);
  expect(Array.from(fromB64(std)!)).toEqual(Array.from(bytes));
  expect(Array.from(fromB64(std.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, ""))!)).toEqual(Array.from(bytes));
  for (const bad of ["", "!!!", "a b", 5, null, "x".repeat(5000)]) expect(fromB64(bad)).toBeNull();
});

it("chunk ids pack and unpack losslessly", () => {
  const ids = [chunkId(1), chunkId(0xabc), chunkId(7)];
  expect(unpackIds(packIds(ids))).toEqual(ids);
  expect(unpackIds("")).toEqual([]);
});

// ---- Ed25519 in the Workers runtime ----

it("the recovery proof verifies in workerd and rejects a wrong key, message or signature", async () => {
  const k = await recoveryKeypair();
  const other = await recoveryKeypair();
  const msg = recoveryMessage("acct-1", "ab".repeat(24), "device-public-key");
  expect(msg).toBe(`whimbrel recovery v1\nacct-1\n${"ab".repeat(24)}\ndevice-public-key`);
  const sig = await k.sign(msg);
  expect(await verifyRecoveryProof(k.publicKey, msg, sig)).toBe(true);
  expect(await verifyRecoveryProof(other.publicKey, msg, sig)).toBe(false);
  expect(await verifyRecoveryProof(k.publicKey, msg + "x", sig)).toBe(false);
  expect(await verifyRecoveryProof(k.publicKey, msg, await other.sign(msg))).toBe(false);
  // Malformed inputs are a plain false, never a throw.
  for (const [pub, s] of [["", sig], [k.publicKey, ""], [toB64(new Uint8Array(31)), sig], [k.publicKey, toB64(new Uint8Array(63))], ["!!", "!!"]]) {
    expect(await verifyRecoveryProof(pub, msg, s)).toBe(false);
  }
});

// ---- sessions in real KV ----

it("a session round-trips through real KV and ends at its expiry", async () => {
  const { token } = await createSession(env.ENROLLMENT_HANDOFF, { account: "acct-1", device: "dev-1", snapshot: "snap-1", mode: "upload", kind: "daily", series: "dev-1", budget: 100 }, NOW, 6 * 3_600_000);
  const s = await readSession(env.ENROLLMENT_HANDOFF, token, NOW + 1000);
  expect(s).toMatchObject({ account: "acct-1", snapshot: "snap-1", mode: "upload", budget: 100, expires: NOW + 6 * 3_600_000 });
  expect(await readSession(env.ENROLLMENT_HANDOFF, token, NOW + 6 * 3_600_000)).toBeNull();
  expect(await readSession(env.ENROLLMENT_HANDOFF, `${token}x`, NOW)).toBeNull();
  expect(await readSession(env.ENROLLMENT_HANDOFF, null, NOW)).toBeNull();
  // The token is never stored: only its hash is a key.
  const keys = (await env.ENROLLMENT_HANDOFF.list({ prefix: "bk:" })).keys.map((k) => k.name);
  expect(keys.some((k) => k.includes(token))).toBe(false);
});

// ---- the real R2 binding ----

async function session(account: string) {
  return (await createSession(env.ENROLLMENT_HANDOFF, { account, device: "dev-1", snapshot: `snap-${account}`, mode: "upload", kind: "daily", series: "dev-1", budget: 1e9 }, Date.now(), 6 * 3_600_000)).token;
}
const put = (path: string, token: string, body: Uint8Array | ReadableStream, length: number | null) => {
  const headers = new Headers({ authorization: `Bearer ${token}` });
  if (length !== null) headers.set("content-length", String(length));
  return new Request(`https://example.com${path}`, { method: "PUT", headers, body: body as BodyInit });
};

it("a chunk with a known length is written to real R2 under the session account and read back", async () => {
  const token = await session("acct-r2");
  const bytes = sealedBytes(5 * 1024 * 1024);
  bytes.set([9, 8, 7], 100);
  const res = await handleBackupChunkPut(put("/c", token, bytes, bytes.byteLength), testEnv(), chunkId(0xabc), live, Date.now());
  expect([res.status, await res.json()]).toEqual([200, { stored: true, bytes: bytes.byteLength }]);
  const obj = await bucket().head(chunkKey("acct-r2", chunkId(0xabc)));
  expect(obj?.size).toBe(bytes.byteLength);
  const got = await handleBackupChunkGet(new Request("https://example.com/c", { headers: { authorization: `Bearer ${token}` } }), testEnv(), chunkId(0xabc), live, Date.now());
  expect(got.status).toBe(200);
  const back = new Uint8Array(await got.arrayBuffer());
  expect(back.byteLength).toBe(bytes.byteLength);
  expect(Array.from(back.slice(98, 104))).toEqual(Array.from(bytes.slice(98, 104)));
});

it("a body streamed without a Content-Length is refused with 411 and nothing reaches R2", async () => {
  const token = await session("acct-stream");
  const body = new ReadableStream({ start(c) { c.enqueue(sealedBytes(100)); c.close(); } });
  const res = await handleBackupChunkPut(put("/c", token, body, null), testEnv(), chunkId(1), live, Date.now());
  expect(res.status).toBe(411);
  expect((await bucket().list({ prefix: accountPrefix("acct-stream") })).objects).toEqual([]);
});

it("an oversize declared length is 413 against the real runtime too, and the manifest key comes from the session", async () => {
  const token = await session("acct-big");
  const res = await handleBackupChunkPut(put("/c", token, sealedBytes(100), BACKUP_LIMITS.maxObjectBytes + 1), testEnv(), chunkId(2), live, Date.now());
  expect(res.status).toBe(413);
  const m = await handleBackupManifestPut(put("/m", token, sealedBytes(80), 80), testEnv(), live, Date.now());
  expect(m.status).toBe(200);
  expect((await bucket().list({ prefix: accountPrefix("acct-big") })).objects.map((o) => o.key)).toEqual([manifestKey("acct-big", "snap-acct-big")]);
});

it("listAll pages through real R2 and a 1000-key delete clears them", async () => {
  const account = "acct-list";
  await Promise.all(Array.from({ length: 1001 }, (_, i) => bucket().put(chunkKey(account, chunkId(i)), new Uint8Array([1, 2, 3]))));
  const all = await listAll(bucket(), accountPrefix(account), 10);
  expect(all.complete).toBe(true);
  expect(all.objects).toHaveLength(1001);
  expect((await listAll(bucket(), accountPrefix(account), 1)).complete).toBe(false);
  expect(all.objects.every((o) => o.uploaded instanceof Date && o.size === 3)).toBe(true);
  await bucket().delete(all.objects.slice(0, 1000).map((o) => o.key));
  expect((await listAll(bucket(), accountPrefix(account), 10)).objects).toHaveLength(1);
});
