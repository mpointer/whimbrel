import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as googleAuth from "../src/googleAuth";
import * as turso from "../src/turso";
import * as accounts from "../src/accounts";
import {
  handleApproveDevice,
  handleResetAccount,
  handleMcpRelayAcme,
  handleMcpRelayAcmeClear,
  handleMcpRelayChallenge,
  handleMcpRelayLabel,
  handleMcpRelayRelease,
  handleMcpRelayTicket,
  handleListDevices,
} from "../src/index";
import type { Env } from "../src/index";
import { CHALLENGE_LIFETIME_S, CHALLENGE_SEAL_INFO, RELAY_LABEL_RETURN_MS, encodeProofValue, proofValue, sealToDevice, signTicket, type RelayDns } from "../src/mcpRelay";
import { readFileSync } from "node:fs";
import type { SqlExecutor } from "../src/accounts";
import { realSqlExecutor } from "./testHelpers/realSqlExecutor";
import { MemoryKV } from "./testHelpers/backupHarness";
import { deleteAccountRows } from "../src/accounts";

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.UTC(2026, 11, 15, 9, 0, 0);
const b64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes));
const b64urlDecode = (s: string) => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));

let dbs: (SqlExecutor & { close(): void })[] = [];
beforeEach(() => {
  vi.spyOn(googleAuth, "verifyGoogleIdToken").mockResolvedValue({ email: "owner@example.com", googleSub: "g-1", audience: "test-client-id" });
  vi.spyOn(turso, "rotateAllTokens").mockResolvedValue(undefined);
});
afterEach(() => {
  for (const d of dbs) d.close();
  dbs = [];
  vi.restoreAllMocks();
});

type Plan = "free" | "plus" | "cloud" | "lapsed";

interface DnsCall {
  op: "set" | "clear";
  name: string;
  value?: string;
}
function fakeDns(): RelayDns & { calls: DnsCall[] } {
  const calls: DnsCall[] = [];
  return {
    calls,
    async setTxt(name, value) {
      calls.push({ op: "set", name, value });
    },
    async clearTxt(name) {
      calls.push({ op: "clear", name });
    },
  };
}

/** A fresh Ed25519 signing key as the Worker stores it (base64 of the 32-byte seed) and its public key. */
async function testKey() {
  const pair = (await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"])) as CryptoKeyPair;
  const pkcs8 = new Uint8Array((await crypto.subtle.exportKey("pkcs8", pair.privateKey)) as ArrayBuffer);
  return { seedB64: b64(pkcs8.slice(pkcs8.length - 32)), publicKey: pair.publicKey };
}

async function world(plan: Plan = "plus") {
  const db = realSqlExecutor();
  dbs.push(db);
  await db.execute("PRAGMA foreign_keys = OFF", []);
  const a = await accounts.getOrCreateAccount(db, "owner@example.com", "g-1", 1, "data-db", "https://data.test");
  const mac = await accounts.enrollDevice(db, a.id, "mac-key", "approved", 2, "mac");
  const set = (p: string, until: number | null, tier: string | null) =>
    db.execute("UPDATE account SET plan = ?, plan_until_unix_ms = ?, plan_tier = ? WHERE id = ?", [p, until, tier, a.id]);
  if (plan === "plus") await set("cloud", NOW + 20 * DAY, "plus");
  if (plan === "cloud") await set("cloud", NOW + 20 * DAY, "cloud");
  if (plan === "lapsed") await set("cloud", NOW - DAY, "plus");
  const key = await testKey();
  const env = {
    GOOGLE_CLIENT_ID: "test-client-id",
    ALLOWED_GOOGLE_EMAILS: "owner@example.com",
    OPEN_SIGN_IN: "true",
    TURSO_PLATFORM_API_TOKEN: "t",
    TURSO_ORG_SLUG: "org",
    MCP_RELAY_DOMAIN: "mcp.whimbrelapp.com",
    MCP_RELAY_EMAILS: "someone@example.com, owner@example.com",
    MCP_RELAY_TICKET_SIGNING_KEY: key.seedB64,
    CLOUDFLARE_DNS_TOKEN: "dns-token",
    CLOUDFLARE_ZONE_ID: "zone",
    ENROLLMENT_HANDOFF: new MemoryKV().asKv(),
  } as unknown as Env;
  return { db, accountId: a.id, macId: mac.id, env, key, dns: fakeDns() };
}
type World = Awaited<ReturnType<typeof world>>;

const req = (body: unknown) => new Request("https://example.com/x", { method: "POST", body: JSON.stringify(body) });
const authBody = (extra: object = {}, key = "mac-key") => ({ idToken: "t", devicePublicKey: key, ...extra });

/** A proof minted for `deviceId` straight from the Worker's HMAC (the tests that go through /challenge and open it
 * are further down). `expUnix` defaults to a fresh challenge's. */
async function mintProof(w: World, deviceId: string, now = NOW, expUnix = Math.floor(now / 1000) + CHALLENGE_LIFETIME_S) {
  return { value: encodeProofValue(await proofValue(w.env.MCP_RELAY_TICKET_SIGNING_KEY!, w.accountId, deviceId, expUnix)), expUnix };
}
/** `authBody` plus a good proof for the device that `key` names (none when no device has that key). */
async function relayBody(w: World, extra: object = {}, key = "mac-key", now = NOW) {
  const device = await accounts.findDeviceByPublicKey(w.db, w.accountId, key);
  return authBody(device ? { proof: await mintProof(w, device.id, now), ...extra } : extra, key);
}

async function label(w: World, key = "mac-key", now = NOW, deps: object = {}) {
  const res = await handleMcpRelayLabel(req(await relayBody(w, {}, key, now)), w.env, w.db, now, { dns: w.dns, ...deps });
  return { res, body: (await res.clone().json()) as { label?: string; error?: string } };
}
async function ticket(w: World, key = "mac-key", now = NOW) {
  const res = await handleMcpRelayTicket(req(await relayBody(w, {}, key, now)), w.env, w.db, now, { dns: w.dns });
  return { res, body: (await res.clone().json()) as { ticket?: string; expUnix?: number; error?: string } };
}
const acme = async (w: World, value: unknown, key = "mac-key") =>
  handleMcpRelayAcme(req(await relayBody(w, { value }, key)), w.env, w.db, NOW, { dns: w.dns });

const VALUE = "A".repeat(43);

it("a_device_gets_a_12_character_base32_label_and_keeps_it", async () => {
  const w = await world();
  const first = await label(w);
  expect(first.res.status).toBe(200);
  expect(first.body.label).toMatch(/^[a-z2-7]{12}$/);
  const again = await label(w, "mac-key", NOW + DAY);
  expect(again.body.label).toBe(first.body.label);
});

it("a_label_collision_is_retried_with_a_new_label", async () => {
  const w = await world();
  const pc = await accounts.enrollDevice(w.db, w.accountId, "pc-key", "approved", 3, "windows");
  void pc;
  const first = await label(w);
  const seq = [first.body.label!, first.body.label!, "abcdefghij23"];
  const second = await label(w, "pc-key", NOW, { newLabel: () => seq.shift()! });
  expect(second.body.label).toBe("abcdefghij23");
});

it("two_devices_on_one_account_get_different_labels", async () => {
  const w = await world();
  await accounts.enrollDevice(w.db, w.accountId, "pc-key", "approved", 3, "windows");
  const a = await label(w, "mac-key");
  const b = await label(w, "pc-key");
  expect(a.body.label).not.toBe(b.body.label);
});

it("a_replacing_device_gets_a_fresh_label_and_never_the_old_one", async () => {
  const w = await world();
  const old = await label(w);
  const next = await accounts.enrollDevice(w.db, w.accountId, "new-key", "approved", 3, "mac");
  await accounts.setReplacesDevice(w.db, next.id, w.macId);
  const fresh = await label(w, "new-key");
  expect(fresh.body.label).toMatch(/^[a-z2-7]{12}$/);
  expect(fresh.body.label).not.toBe(old.body.label);
  // The old device keeps its own label, at the same generation.
  expect(await liveRows(w, w.macId)).toEqual([{ label: old.body.label, gen: 0 }]);
});

it("a_released_label_comes_back_within_90_days_and_not_after", async () => {
  const w = await world();
  const first = await label(w);
  const rel = await handleMcpRelayRelease(req(await relayBody(w)), w.env, w.db, NOW, { dns: w.dns });
  expect(rel.status).toBe(204);
  expect((await label(w, "mac-key", NOW + 89 * DAY)).body.label).toBe(first.body.label);
  await handleMcpRelayRelease(req(await relayBody(w, {}, "mac-key", NOW + 89 * DAY)), w.env, w.db, NOW + 89 * DAY, { dns: w.dns });
  const late = await label(w, "mac-key", NOW + 89 * DAY + RELAY_LABEL_RETURN_MS + 1);
  expect(late.body.label).toMatch(/^[a-z2-7]{12}$/);
  expect(late.body.label).not.toBe(first.body.label);
});

it("a_ticket_is_signed_and_names_the_label_account_and_device", async () => {
  const w = await world();
  const { res, body } = await ticket(w);
  expect(res.status).toBe(200);
  expect(body.expUnix).toBe(Math.floor(NOW / 1000) + 3600);
  const [payload, sig] = body.ticket!.split(".");
  const ok = await crypto.subtle.verify("Ed25519", w.key.publicKey, b64urlDecode(sig), new TextEncoder().encode(payload));
  expect(ok).toBe(true);
  const claims = JSON.parse(new TextDecoder().decode(b64urlDecode(payload)));
  const own = (await label(w)).body.label;
  expect(claims).toEqual({ label: own, account_id: w.accountId, device_id: w.macId, exp_unix: body.expUnix, gen: 0 });
  expect(Object.keys(claims)).toEqual(["label", "account_id", "device_id", "exp_unix", "gen"]);
});

it("the_worker_signs_the_relay_proto_test_vector", async () => {
  // Same vector as core/relay-proto/src/lib.rs `the_ticket_test_vector_is_stable`, which proves both
  // directions: the Rust encoder produces it, the Rust verifier accepts it, and here the Worker reproduces it.
  const VECTOR =
    "eyJsYWJlbCI6ImFiY2RlZmdoaWoyMyIsImFjY291bnRfaWQiOiJhY2N0XzEyMyIsImRldmljZV9pZCI6ImRldl80NTYiLCJleHBfdW5peCI6MTkwMDAwMDMwMCwiZ2VuIjoyfQ.k3o43bxXGU0w_2Qtygme2F-YibB_jjRfbuHViIMjLedzRhLDndR0Y42zeUYOxXEQVt9WgCP5LBrCxGDLQ95lCQ";
  const seed = b64(new Uint8Array(32).fill(7));
  const out = await signTicket({ label: "abcdefghij23", account_id: "acct_123", device_id: "dev_456", exp_unix: 1_900_000_300, gen: 2 }, seed);
  expect(out).toBe(VECTOR);
});

it("free_and_lapsed_accounts_get_402", async () => {
  for (const plan of ["free", "lapsed"] as const) {
    const w = await world(plan);
    const { res, body } = await ticket(w);
    expect(res.status).toBe(402);
    expect(body).toEqual({ error: "plus required" });
  }
});

it("plus_and_cloud_accounts_get_a_ticket", async () => {
  for (const plan of ["plus", "cloud"] as const) {
    const w = await world(plan);
    const { res, body } = await ticket(w);
    expect(res.status).toBe(200);
    expect(body.ticket).toMatch(/^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]{86}$/);
  }
});

it("an_unapproved_device_gets_403", async () => {
  const w = await world();
  await accounts.enrollDevice(w.db, w.accountId, "pending-key", "pending", 3, "windows");
  for (const key of ["pending-key", "unknown-key"]) {
    expect((await label(w, key)).res.status).toBe(403);
    expect((await ticket(w, key)).res.status).toBe(403);
    expect((await acme(w, VALUE, key)).status).toBe(403);
  }
  expect(w.dns.calls).toEqual([]);
});

it("acme_sets_the_txt_only_for_the_callers_own_label", async () => {
  const w = await world();
  await accounts.enrollDevice(w.db, w.accountId, "pc-key", "approved", 3, "windows");
  const mine = (await label(w, "mac-key")).body.label!;
  const theirs = (await label(w, "pc-key")).body.label!;
  const res = await acme(w, VALUE);
  expect(res.status).toBe(204);
  // A body that names another label is ignored: the name always comes from the caller's own label.
  const sneaky = await handleMcpRelayAcme(req(await relayBody(w, { value: VALUE, label: theirs, name: `_acme-challenge.${theirs}.mcp.whimbrelapp.com` })), w.env, w.db, NOW, { dns: w.dns });
  expect(sneaky.status).toBe(204);
  expect(w.dns.calls).toEqual([
    { op: "set", name: `_acme-challenge.${mine}.mcp.whimbrelapp.com`, value: VALUE },
    { op: "set", name: `_acme-challenge.${mine}.mcp.whimbrelapp.com`, value: VALUE },
  ]);
  const cleared = await handleMcpRelayAcmeClear(req(await relayBody(w)), w.env, w.db, NOW, { dns: w.dns });
  expect(cleared.status).toBe(204);
  expect(w.dns.calls[2]).toEqual({ op: "clear", name: `_acme-challenge.${mine}.mcp.whimbrelapp.com` });
});

it("acme_refuses_a_value_that_is_not_43_base64url_chars", async () => {
  const w = await world();
  await label(w);
  for (const bad of ["", "A".repeat(42), "A".repeat(44), "A".repeat(42) + "=", "A".repeat(42) + "+", "A".repeat(42) + " ", `${"A".repeat(42)}"`, 5, null, undefined]) {
    expect((await acme(w, bad)).status).toBe(400);
  }
  expect(w.dns.calls).toEqual([]);
  expect((await acme(w, "Az09-_".repeat(7) + "A")).status).toBe(204);
});

it("acme_for_a_free_account_is_402_and_without_a_label_is_409", async () => {
  const free = await world("free");
  expect((await acme(free, VALUE)).status).toBe(402);
  const w = await world();
  expect((await acme(w, VALUE)).status).toBe(409);
  expect(w.dns.calls).toEqual([]);
});

const claimsOf = (ticket: string) => JSON.parse(new TextDecoder().decode(b64urlDecode(ticket.split(".")[0]))) as { label: string; gen: number; device_id: string };
const liveRows = async (w: World, deviceId: string) =>
  w.db.execute("SELECT label, gen FROM mcp_relay_label WHERE device_id = ? AND released_at_unix_ms IS NULL", [deviceId]);

/** A pending swap: a new computer that replaces the Mac, which already holds a label. */
async function swap(w: World) {
  const old = await label(w);
  const next = await accounts.enrollDevice(w.db, w.accountId, "new-key", "pending", 3, "mac");
  await accounts.setReplacesDevice(w.db, next.id, w.macId);
  return { old: old.body.label!, nextId: next.id };
}

it("approving_a_swap_releases_the_old_label_and_the_new_device_gets_a_fresh_one", async () => {
  const w = await world();
  const { old, nextId } = await swap(w);
  const before = claimsOf((await ticket(w)).body.ticket!);
  expect(before.gen).toBe(0);
  const res = await handleApproveDevice(req(authBody({ wrappedGroupKey: "k" })), w.env, nextId, w.db);
  expect(res.status).toBe(200);
  // The replaced computer is revoked, and its revoke released its label and bumped the generation, so its
  // unexpired tickets are stale at the relay. The label stays with the old device id (reserved), not the new one.
  expect(await liveRows(w, w.macId)).toEqual([]);
  const oldRow = await w.db.execute("SELECT device_id, gen, released_at_unix_ms FROM mcp_relay_label WHERE label = ?", [old]);
  expect(oldRow).toHaveLength(1);
  expect(oldRow[0]).toMatchObject({ device_id: w.macId, gen: 1 });
  expect(oldRow[0].released_at_unix_ms).not.toBeNull();
  // Nothing moved to the new computer by the approval: it holds no label until it asks for one, and then gets a fresh one.
  expect(await liveRows(w, nextId)).toEqual([]);
  const fresh = (await label(w, "new-key")).body.label!;
  expect(fresh).not.toBe(old);
  expect(claimsOf((await ticket(w, "new-key")).body.ticket!)).toMatchObject({ label: fresh, device_id: nextId, gen: 0 });
  // Approving again (a retry) changes nothing.
  await handleApproveDevice(req(authBody({ wrappedGroupKey: "k" }, "new-key")), w.env, nextId, w.db);
  expect(claimsOf((await ticket(w, "new-key")).body.ticket!)).toMatchObject({ label: fresh, gen: 0 });
  expect(await w.db.execute("SELECT device_id, gen FROM mcp_relay_label WHERE label = ?", [old])).toEqual([{ device_id: w.macId, gen: 1 }]);
});

it("a_reset_swap_releases_the_old_label_and_gets_a_fresh_one", async () => {
  const w = await world();
  const { old, nextId } = await swap(w);
  vi.spyOn(turso, "createAccountDatabase").mockResolvedValue({ name: "fresh-db", url: "https://fresh.test" });
  vi.spyOn(turso, "deleteAccountDatabase").mockResolvedValue(undefined);
  vi.spyOn(turso, "mintDeviceToken").mockResolvedValue("device-jwt");
  await w.db.execute("UPDATE device SET last_seen_unix_ms = 1 WHERE id = ?", [w.macId]); // quiet: reset refuses while another computer is active
  const res = await handleResetAccount(req(authBody({ confirm: true }, "new-key")), w.env, w.db);
  expect(res.status).toBe(200);
  expect(await liveRows(w, w.macId)).toEqual([]);
  expect(await w.db.execute("SELECT device_id, gen FROM mcp_relay_label WHERE label = ? AND released_at_unix_ms IS NOT NULL", [old])).toEqual([
    { device_id: w.macId, gen: 1 },
  ]);
  const mine = await label(w, "new-key");
  expect(mine.body.label).not.toBe(old);
  expect(claimsOf((await ticket(w, "new-key")).body.ticket!)).toMatchObject({ label: mine.body.label, device_id: nextId, gen: 0 });
});

it("revoking_a_device_bumps_the_generation_and_releases_its_label", async () => {
  const w = await world();
  const own = (await label(w)).body.label!;
  expect(claimsOf((await ticket(w)).body.ticket!).gen).toBe(0);
  await accounts.revokeDevice(w.db, w.macId, NOW + 1000);
  expect(await liveRows(w, w.macId)).toEqual([]);
  const rows = await w.db.execute("SELECT released_at_unix_ms, gen FROM mcp_relay_label WHERE label = ?", [own]);
  expect(rows).toEqual([{ released_at_unix_ms: NOW + 1000, gen: 1 }]);
  // The silent-device revoke does the same.
  const pc = await accounts.enrollDevice(w.db, w.accountId, "pc-key", "approved", 3, "windows");
  const pcLabel = (await label(w, "pc-key")).body.label!;
  expect(await accounts.revokeIfSilentSince(w.db, pc.id, Date.now() + 1e6, NOW + 5)).toBe(true);
  expect(await w.db.execute("SELECT gen FROM mcp_relay_label WHERE label = ? AND released_at_unix_ms IS NOT NULL", [pcLabel])).toEqual([{ gen: 1 }]);
});

it("deleting_an_account_tombstones_its_labels_and_never_reuses_the_name", async () => {
  const w = await world();
  const own = (await label(w)).body.label!;
  await deleteAccountRows(w.db, w.accountId);
  const rows = await w.db.execute("SELECT account_id, device_id, released_at_unix_ms, gen FROM mcp_relay_label WHERE label = ?", [own]);
  expect(rows).toHaveLength(1);
  expect(rows[0].account_id).toBeNull();
  expect(rows[0].device_id).toBeNull();
  expect(rows[0].released_at_unix_ms).not.toBeNull();
  // The name stays taken: inserting the same label again collides.
  const again = await w.db.execute(
    "INSERT INTO mcp_relay_label (label, account_id, device_id, created_at_unix_ms) VALUES (?, 'a2', 'd2', 1) ON CONFLICT DO NOTHING RETURNING label",
    [own],
  );
  expect(again).toEqual([]);
});

it("the_account_delete_and_revoke_paths_work_before_migration_0011_ran", async () => {
  const w = await world();
  await w.db.execute("DROP TABLE mcp_relay_label", []);
  await accounts.revokeDevice(w.db, w.macId, NOW);
  await deleteAccountRows(w.db, w.accountId);
  expect((await label(w)).res.status).toBe(403); // the account is gone
});

// ---- Device proof (sec-c H1): every relay route but /challenge needs proof of the device's private key ----

const hexBytes = (h: string) => Uint8Array.from(h.match(/../g)!, (x) => parseInt(x, 16));
const PKCS8_X25519 = [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x04, 0x22, 0x04, 0x20];

/** A real X25519 device key: the public key as the devices table stores it (standard base64) and the private key. */
async function deviceKey() {
  const pair = (await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"])) as CryptoKeyPair;
  const pub = new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  return { publicKeyB64: b64(pub), publicKey: pub, privateKey: pair.privateKey };
}

/** The test's own opener for a sealed challenge, written from the format notes in mcpRelay.ts (not the Worker's code). */
async function openChallenge(sealedB64url: string, devicePrivate: CryptoKey, devicePublic: Uint8Array, expUnix: number): Promise<Uint8Array> {
  const raw = b64urlDecode(sealedB64url);
  expect(raw[0]).toBe(1);
  const epk = raw.slice(1, 33);
  const iv = raw.slice(33, 45);
  const ct = raw.slice(45);
  const eph = await crypto.subtle.importKey("raw", epk, { name: "X25519" }, false, []);
  const shared = await crypto.subtle.deriveBits({ name: "X25519", public: eph } as unknown as Algorithm, devicePrivate, 256);
  const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveBits"]);
  const salt = new Uint8Array(64);
  salt.set(epk);
  salt.set(devicePublic, 32);
  const key = await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt, info: new TextEncoder().encode(CHALLENGE_SEAL_INFO) }, ikm, 256);
  const aes = await crypto.subtle.importKey("raw", key, "AES-GCM", false, ["decrypt"]);
  const aad = new TextEncoder().encode(`${CHALLENGE_SEAL_INFO}:${expUnix}`);
  return new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv, additionalData: aad }, aes, ct));
}

/** A world whose Mac (and a second computer, the "attacker", also approved) hold real X25519 keys. */
async function realKeyWorld(plan: Plan = "plus") {
  const w = await world(plan);
  const mac = await deviceKey();
  await w.db.execute("UPDATE device SET public_key = ? WHERE id = ?", [mac.publicKeyB64, w.macId]);
  const other = await deviceKey();
  const otherDevice = await accounts.enrollDevice(w.db, w.accountId, other.publicKeyB64, "approved", 3, "windows");
  return { ...w, mac, other, otherId: otherDevice.id };
}

/** POST /challenge as the device whose public key is `publicKeyB64`, then open it with `privateKey`. */
async function challengeAndOpen(w: World, k: Awaited<ReturnType<typeof deviceKey>>, now = NOW) {
  const res = await handleMcpRelayChallenge(req(authBody({}, k.publicKeyB64)), w.env, w.db, now);
  expect(res.status).toBe(200);
  const body = (await res.json()) as { challenge: string; expUnix: number };
  expect(body.expUnix).toBe(Math.floor(now / 1000) + CHALLENGE_LIFETIME_S);
  const value = await openChallenge(body.challenge, k.privateKey, k.publicKey, body.expUnix);
  return { value: encodeProofValue(value), expUnix: body.expUnix };
}

type RouteName = "label" | "ticket" | "acme" | "acme/clear" | "release";
const ROUTES: Record<RouteName, typeof handleMcpRelayLabel> = {
  label: handleMcpRelayLabel,
  ticket: handleMcpRelayTicket,
  acme: handleMcpRelayAcme,
  "acme/clear": handleMcpRelayAcmeClear,
  release: handleMcpRelayRelease,
};
const SUCCESS: Record<RouteName, number> = { label: 200, ticket: 200, acme: 204, "acme/clear": 204, release: 204 };
const callRoute = (w: World, route: RouteName, body: object, now = NOW) =>
  ROUTES[route](req(route === "acme" ? { value: VALUE, ...body } : body), w.env, w.db, now, { dns: w.dns });

it("the_worker_seals_the_shared_challenge_vector_byte_for_byte", async () => {
  // Same file core/mcp-relay-client opens in src/proof.rs (`opens_the_shared_server_vector`).
  const v = JSON.parse(readFileSync(new URL("../../core/mcp-relay-client/tests/fixtures/relay-challenge-vector.json", import.meta.url), "utf8"));
  const sealed = await sealToDevice(hexBytes(v.device_public_hex), hexBytes(v.plaintext_hex), v.exp_unix, {
    ephemeralSecret: hexBytes(v.ephemeral_secret_hex),
    iv: hexBytes(v.iv_hex),
  });
  expect(sealed).toBe(v.sealed);
  // And the test's own opener, with the device's private key, gets the plaintext back.
  const priv = await crypto.subtle.importKey("pkcs8", new Uint8Array([...PKCS8_X25519, ...hexBytes(v.device_secret_hex)]), { name: "X25519" }, false, ["deriveBits"]);
  expect(await openChallenge(v.sealed, priv, hexBytes(v.device_public_hex), v.exp_unix)).toEqual(hexBytes(v.plaintext_hex));
});

it("every_relay_route_works_with_a_proof_from_a_real_challenge", async () => {
  const w = await realKeyWorld();
  const proof = await challengeAndOpen(w, w.mac);
  for (const route of ["label", "ticket", "acme", "acme/clear", "release"] as const) {
    const res = await callRoute(w, route, authBody({ proof }, w.mac.publicKeyB64));
    expect(res.status, route).toBe(SUCCESS[route]);
  }
  // The same proof still works later inside its five minutes (replay by the same device is fine).
  expect((await callRoute(w, "label", authBody({ proof }, w.mac.publicKeyB64), NOW + 299_000)).status).toBe(200);
});

it("every_relay_route_refuses_a_missing_wrong_expired_or_other_device_proof", async () => {
  const w = await realKeyWorld();
  const macKey = w.mac.publicKeyB64;
  const good = await challengeAndOpen(w, w.mac);
  // The attack: the other computer opens its own challenge, then names the Mac's public key with that proof.
  const otherDevicesProof = await challengeAndOpen(w, w.other);
  const flipped = good.value[0] === "A" ? "B" + good.value.slice(1) : "A" + good.value.slice(1);
  const bad: [string, object, number][] = [
    ["no proof", authBody({}, macKey), NOW],
    ["null proof", authBody({ proof: null }, macKey), NOW],
    ["string proof", authBody({ proof: good.value }, macKey), NOW],
    ["wrong value", authBody({ proof: { ...good, value: flipped } }, macKey), NOW],
    ["not base64url", authBody({ proof: { ...good, value: "!".repeat(43) } }, macKey), NOW],
    ["short value", authBody({ proof: { ...good, value: good.value.slice(0, 42) } }, macKey), NOW],
    ["exp changed", authBody({ proof: { ...good, expUnix: good.expUnix - 1 } }, macKey), NOW],
    ["exp as string", authBody({ proof: { ...good, expUnix: String(good.expUnix) } }, macKey), NOW],
    ["expired", authBody({ proof: good }, macKey), NOW + CHALLENGE_LIFETIME_S * 1000],
    ["another device's proof", authBody({ proof: otherDevicesProof }, macKey), NOW],
  ];
  // A proof the Worker itself minted too far ahead is refused as well.
  const farAhead = await mintProof(w, w.macId, NOW, Math.floor(NOW / 1000) + CHALLENGE_LIFETIME_S + 1);
  bad.push(["exp too far ahead", authBody({ proof: farAhead }, macKey), NOW]);
  for (const route of ["label", "ticket", "acme", "acme/clear", "release"] as const) {
    for (const [why, body, now] of bad) {
      const res = await callRoute(w, route, body, now);
      expect(res.status, `${route}: ${why}`).toBe(401);
      expect(await res.json(), `${route}: ${why}`).toEqual({ error: "device_proof_required" });
    }
  }
  // Nothing happened: no label was made, no DNS record written.
  expect(await liveRows(w, w.macId)).toEqual([]);
  expect(w.dns.calls).toEqual([]);
  // The other computer's proof still works for the other computer itself.
  expect((await callRoute(w, "label", authBody({ proof: otherDevicesProof }, w.other.publicKeyB64))).status).toBe(200);
});

it("a_challenge_needs_an_approved_device_and_is_sealed_to_that_device_only", async () => {
  const w = await realKeyWorld();
  const res = await handleMcpRelayChallenge(req(authBody({}, w.mac.publicKeyB64)), w.env, w.db, NOW);
  const { challenge, expUnix } = (await res.json()) as { challenge: string; expUnix: number };
  // The other computer's private key cannot open the Mac's challenge.
  await expect(openChallenge(challenge, w.other.privateKey, w.mac.publicKey, expUnix)).rejects.toThrow();
  // Unknown and pending keys get the usual 403, and no challenge.
  const pending = await deviceKey();
  await accounts.enrollDevice(w.db, w.accountId, pending.publicKeyB64, "pending", 4, "mac");
  for (const key of [pending.publicKeyB64, (await deviceKey()).publicKeyB64]) {
    expect((await handleMcpRelayChallenge(req(authBody({}, key)), w.env, w.db, NOW)).status).toBe(403);
  }
});

it("a_challenge_is_not_plan_gated_and_a_stored_key_that_is_not_x25519_is_a_400", async () => {
  const free = await realKeyWorld("free");
  expect((await handleMcpRelayChallenge(req(authBody({}, free.mac.publicKeyB64)), free.env, free.db, NOW)).status).toBe(200);
  const w = await world(); // the Mac's stored key is the placeholder "mac-key"
  const res = await handleMcpRelayChallenge(req(authBody()), w.env, w.db, NOW);
  expect(res.status).toBe(400);
  expect(await res.json()).toEqual({ error: "device key unusable" });
});

it("without_the_signing_key_every_relay_route_answers_503_and_never_skips_the_proof", async () => {
  const w = await realKeyWorld();
  const proof = await challengeAndOpen(w, w.mac);
  const env = { ...w.env, MCP_RELAY_TICKET_SIGNING_KEY: undefined } as unknown as Env;
  const noKey = { ...w, env };
  expect((await handleMcpRelayChallenge(req(authBody({}, w.mac.publicKeyB64)), env, w.db, NOW)).status).toBe(503);
  for (const route of ["label", "ticket", "acme", "acme/clear", "release"] as const) {
    for (const body of [authBody({}, w.mac.publicKeyB64), authBody({ proof }, w.mac.publicKeyB64)]) {
      const res = await callRoute(noKey, route, body);
      expect(res.status, route).toBe(503);
      expect(await res.json()).toEqual({ error: "relay_unavailable" });
    }
  }
  expect(w.dns.calls).toEqual([]);
});

it("routes_outside_the_relay_still_need_no_proof", async () => {
  const w = await realKeyWorld();
  const res = await handleListDevices(req(authBody({}, w.mac.publicKeyB64)), w.env, w.db);
  expect(res.status).toBe(200);
  expect(((await res.json()) as { devices: unknown[] }).devices).toHaveLength(2);
});

// ---- Allow-list (MCP_RELAY_EMAILS) and the label domain (MCP_RELAY_DOMAIN) ----

const ALL_ROUTES = ["challenge", "label", "ticket", "acme", "acme/clear", "release"] as const;
const callAny = (w: World, route: (typeof ALL_ROUTES)[number], body: object) =>
  route === "challenge" ? handleMcpRelayChallenge(req(body), w.env, w.db, NOW) : callRoute(w, route, body);

it("an_account_not_on_mcp_relay_emails_gets_403_relay_not_enabled_on_every_route", async () => {
  for (const emails of [undefined, "", "  ", " , ", "someone@example.com", "owner@example.co"]) {
    const w = await realKeyWorld();
    const proof = await challengeAndOpen(w, w.mac);
    w.env = { ...w.env, MCP_RELAY_EMAILS: emails } as unknown as Env;
    for (const route of ALL_ROUTES) {
      const res = await callAny(w, route, authBody({ proof }, w.mac.publicKeyB64));
      expect(res.status, `${route} with ${JSON.stringify(emails)}`).toBe(403);
      expect(await res.json()).toEqual({ error: "relay_not_enabled" });
    }
    // Nothing happened: no label was made, no DNS record written.
    expect(await w.db.execute("SELECT label FROM mcp_relay_label", [])).toEqual([]);
    expect(w.dns.calls).toEqual([]);
  }
});

it("the_allow_list_ignores_case_and_spaces", async () => {
  const w = await realKeyWorld();
  w.env = { ...w.env, MCP_RELAY_EMAILS: " other@example.com ,  OWNER@Example.COM " } as unknown as Env;
  const proof = await challengeAndOpen(w, w.mac);
  for (const route of ["label", "ticket", "acme", "acme/clear", "release"] as const) {
    expect((await callRoute(w, route, authBody({ proof }, w.mac.publicKeyB64))).status, route).toBe(SUCCESS[route]);
  }
});

it("the_allow_list_comes_after_auth_and_before_the_503s", async () => {
  const w = await realKeyWorld();
  // An unknown device is still 403 "device not approved", not relay_not_enabled.
  const stranger = await deviceKey();
  const res = await handleMcpRelayChallenge(req(authBody({}, stranger.publicKeyB64)), w.env, w.db, NOW);
  expect(res.status).toBe(403);
  expect(await res.json()).toEqual({ error: "device not approved" });
  // A listed account on a Worker without the signing key or with a wrong domain is 503; an unlisted one is 403.
  const errors = vi.spyOn(console, "error").mockImplementation(() => {});
  for (const broken of [{ MCP_RELAY_TICKET_SIGNING_KEY: undefined }, { MCP_RELAY_DOMAIN: "relay.whimbrelapp.com" }]) {
    const listed = { ...w, env: { ...w.env, ...broken } as unknown as Env };
    expect((await handleMcpRelayChallenge(req(authBody({}, w.mac.publicKeyB64)), listed.env, w.db, NOW)).status).toBe(503);
    const unlisted = { ...listed.env, MCP_RELAY_EMAILS: "" } as unknown as Env;
    const r = await handleMcpRelayChallenge(req(authBody({}, w.mac.publicKeyB64)), unlisted, w.db, NOW);
    expect(r.status).toBe(403);
    expect(await r.json()).toEqual({ error: "relay_not_enabled" });
  }
  errors.mockRestore();
});

it("a_mcp_relay_domain_other_than_mcp_whimbrelapp_com_makes_every_relay_route_answer_503_and_logs_why", async () => {
  for (const domain of ["relay.whimbrelapp.com", "relay.example.com", "MCP.whimbrelapp.com", "mcp.whimbrelapp.com.", " mcp.whimbrelapp.com"]) {
    const w = await realKeyWorld();
    const proof = await challengeAndOpen(w, w.mac);
    w.env = { ...w.env, MCP_RELAY_DOMAIN: domain } as unknown as Env;
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    for (const route of ALL_ROUTES) {
      const res = await callAny(w, route, authBody({ proof }, w.mac.publicKeyB64));
      expect(res.status, `${route} with ${domain}`).toBe(503);
      expect(await res.json()).toEqual({ error: "relay_unavailable" });
    }
    expect(errors).toHaveBeenCalledTimes(ALL_ROUTES.length);
    expect(String(errors.mock.calls[0][0])).toContain(`MCP_RELAY_DOMAIN is ${JSON.stringify(domain)}`);
    expect(String(errors.mock.calls[0][0])).toContain("mcp.whimbrelapp.com");
    errors.mockRestore();
    expect(await w.db.execute("SELECT label FROM mcp_relay_label", [])).toEqual([]);
    expect(w.dns.calls).toEqual([]);
  }
});

it("an_unset_mcp_relay_domain_still_serves_labels_and_tickets_and_only_acme_answers_503", async () => {
  const w = await realKeyWorld();
  w.env = { ...w.env, MCP_RELAY_DOMAIN: undefined } as unknown as Env;
  const proof = await challengeAndOpen(w, w.mac);
  const body = authBody({ proof }, w.mac.publicKeyB64);
  expect((await callRoute(w, "label", body)).status).toBe(200);
  expect((await callRoute(w, "ticket", body)).status).toBe(200);
  expect((await callRoute(w, "acme", body)).status).toBe(503);
  expect((await callRoute(w, "acme/clear", body)).status).toBe(503);
  expect((await callRoute(w, "release", body)).status).toBe(204);
});
