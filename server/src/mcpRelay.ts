import type { SqlExecutor } from "./accounts";

/** MCP relay: stable per-device labels, signed tunnel tickets and ACME DNS-01 records.
 * The relay itself (relay/, core/relay-proto) verifies the tickets; this file only issues them.
 * Table: mcp_relay_label (migration 0011). */

const DAY_MS = 24 * 60 * 60 * 1000;
/** A released label comes back to the same device within this long. */
export const RELAY_LABEL_RETURN_MS = 90 * DAY_MS;
/** The relay refuses exp_unix > now + 3900, so tickets last one hour. */
export const TICKET_LIFETIME_S = 3600;

const ALPHABET = "abcdefghijklmnopqrstuvwxyz234567";
const LABEL_TRIES = 8;

/** 12 characters of [a-z2-7]. 256 is a multiple of 32, so masking a random byte is unbiased. */
export function randomLabel(): string {
  const bytes = new Uint8Array(12);
  crypto.getRandomValues(bytes);
  let out = "";
  for (const b of bytes) out += ALPHABET[b & 31];
  return out;
}

export const isRelayLabel = (s: string) => /^[a-z2-7]{12}$/.test(s);
/** An ACME DNS-01 TXT value: a SHA-256 digest, base64url without padding. */
export const isAcmeValue = (v: unknown): v is string => typeof v === "string" && /^[A-Za-z0-9_-]{43}$/.test(v);

export interface RelayDns {
  setTxt(name: string, value: string): Promise<void>;
  clearTxt(name: string): Promise<void>;
}

export interface RelayEnv {
  MCP_RELAY_DOMAIN?: string;
  MCP_RELAY_TICKET_SIGNING_KEY?: string;
  CLOUDFLARE_DNS_TOKEN?: string;
  CLOUDFLARE_ZONE_ID?: string;
}

export interface RelayDeps {
  dns?: RelayDns;
  /** Test seam for the label generator. */
  newLabel?: () => string;
}

export const acmeName = (label: string, domain: string) => `_acme-challenge.${label}.${domain}`;

/** The domain the labels live under. The app has it built in (core/mcp-relay-client/src/tls.rs `LABEL_DOMAIN`), so the
 * Worker refuses a MCP_RELAY_DOMAIN with any other value. */
export const RELAY_LABEL_DOMAIN = "mcp.whimbrelapp.com";

// ---- Labels ----

/** A label and its generation (see relay-proto: the relay refuses a ticket older than the highest it has seen). */
export interface RelayLabel {
  label: string;
  gen: number;
}
const asLabel = (r: { label?: unknown; gen?: unknown }): RelayLabel => ({ label: r.label as string, gen: Number(r.gen) });

export async function ownLiveLabel(db: SqlExecutor, accountId: string, deviceId: string): Promise<string | null> {
  return (await ownLiveRelayLabel(db, accountId, deviceId))?.label ?? null;
}

async function ownLiveRelayLabel(db: SqlExecutor, accountId: string, deviceId: string): Promise<RelayLabel | null> {
  const rows = await db.execute(
    "SELECT label, gen FROM mcp_relay_label WHERE account_id = ? AND device_id = ? AND released_at_unix_ms IS NULL",
    [accountId, deviceId],
  );
  return rows.length === 0 ? null : asLabel(rows[0]);
}

/** Runs a relay-table write and ignores a registry that has not had migration 0011 (no table). */
export async function tolerateNoRelayTable(fn: () => Promise<unknown>): Promise<void> {
  try {
    await fn();
  } catch (err) {
    if (!/no such table:\s*"?mcp_relay_label/i.test(String((err as Error)?.message ?? err))) throw err;
  }
}

/** A revoked device lets go of its label (kept reserved, so it can come back to the same device within
 * 90 days) and the generation goes up, so the device's unexpired tickets are stale at the relay. */
export async function revokeRelayLabel(db: SqlExecutor, deviceId: string, now: number): Promise<void> {
  await tolerateNoRelayTable(() =>
    db.execute(
      "UPDATE mcp_relay_label SET released_at_unix_ms = ?, gen = gen + 1 WHERE device_id = ? AND released_at_unix_ms IS NULL",
      [now, deviceId],
    ),
  );
}

/** Account deletion tombstones the account's labels: the row stays, so the name is never reused (an old
 * computer may still hold a certificate for it), but it no longer names an account or a device. */
export async function tombstoneAccountLabels(db: SqlExecutor, accountId: string, now: number): Promise<void> {
  await tolerateNoRelayTable(() =>
    db.execute(
      "UPDATE mcp_relay_label SET account_id = NULL, device_id = NULL, released_at_unix_ms = COALESCE(released_at_unix_ms, ?), gen = gen + 1 WHERE account_id = ?",
      [now, accountId],
    ),
  );
}

/** The device's live label; else its own label released less than 90 days ago; else a new one. A label never moves to
 * another device: a computer that replaces another (a swap or a reset) gets a fresh label. */
export async function labelForDevice(
  db: SqlExecutor,
  accountId: string,
  deviceId: string,
  now: number,
  newLabel: () => string = randomLabel,
): Promise<RelayLabel> {
  const live = await ownLiveRelayLabel(db, accountId, deviceId);
  if (live) return live;
  const back = await db.execute(
    "UPDATE mcp_relay_label SET released_at_unix_ms = NULL WHERE label = (SELECT label FROM mcp_relay_label WHERE account_id = ? AND device_id = ? AND released_at_unix_ms IS NOT NULL AND released_at_unix_ms > ? ORDER BY released_at_unix_ms DESC LIMIT 1) AND NOT EXISTS (SELECT 1 FROM mcp_relay_label WHERE account_id = ? AND device_id = ? AND released_at_unix_ms IS NULL) RETURNING label, gen",
    [accountId, deviceId, now - RELAY_LABEL_RETURN_MS, accountId, deviceId],
  );
  if (back.length > 0) return asLabel(back[0]);
  for (let i = 0; i < LABEL_TRIES; i++) {
    const candidate = newLabel();
    // DO NOTHING covers both the label primary key (a collision) and the live (account, device) index (a racing call).
    const rows = await db.execute(
      "INSERT INTO mcp_relay_label (label, account_id, device_id, created_at_unix_ms, released_at_unix_ms) VALUES (?, ?, ?, ?, NULL) ON CONFLICT DO NOTHING RETURNING label, gen",
      [candidate, accountId, deviceId, now],
    );
    if (rows.length > 0) return asLabel(rows[0]);
    const raced = await ownLiveRelayLabel(db, accountId, deviceId);
    if (raced) return raced;
  }
  throw new Error("could not allocate a relay label");
}

/** Marks the device's live label released. Idempotent. */
export async function releaseLabel(db: SqlExecutor, accountId: string, deviceId: string, now: number): Promise<void> {
  await db.execute(
    "UPDATE mcp_relay_label SET released_at_unix_ms = ? WHERE account_id = ? AND device_id = ? AND released_at_unix_ms IS NULL",
    [now, accountId, deviceId],
  );
}

// ---- Tickets ----

export interface RelayTicket {
  label: string;
  account_id: string;
  device_id: string;
  exp_unix: number;
  gen: number;
}

const b64urlNoPad = (bytes: Uint8Array): string => {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

/** PKCS#8 prefix of an Ed25519 private key; the 32-byte seed follows. */
const PKCS8_ED25519_PREFIX = new Uint8Array([0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20]);

async function importSeed(seedB64: string): Promise<CryptoKey> {
  const raw = Uint8Array.from(atob(seedB64), (c) => c.charCodeAt(0));
  if (raw.length !== 32) throw new Error("MCP_RELAY_TICKET_SIGNING_KEY must be base64 of a 32-byte seed");
  const der = new Uint8Array(PKCS8_ED25519_PREFIX.length + 32);
  der.set(PKCS8_ED25519_PREFIX);
  der.set(raw, PKCS8_ED25519_PREFIX.length);
  return crypto.subtle.importKey("pkcs8", der, "Ed25519", false, ["sign"]);
}

/** base64url_nopad(JSON) + "." + base64url_nopad(Ed25519 signature over the ASCII payload segment).
 * Byte-compatible with relay-proto's encode_ticket: exactly these five keys, in this order (`gen` last), no whitespace. */
export async function signTicket(t: RelayTicket, seedB64: string): Promise<string> {
  const json = JSON.stringify({ label: t.label, account_id: t.account_id, device_id: t.device_id, exp_unix: t.exp_unix, gen: t.gen });
  const payload = b64urlNoPad(new TextEncoder().encode(json));
  const key = await importSeed(seedB64);
  const sig = new Uint8Array(await crypto.subtle.sign("Ed25519", key, new TextEncoder().encode(payload)));
  return `${payload}.${b64urlNoPad(sig)}`;
}

// ---- Device proof ----
//
// Every relay route but /challenge takes `proof`: evidence that the caller holds the private key of the device it
// names, not just its public key (public keys are listed to every device on the account). Device keys are X25519, an
// encryption key, so the Worker seals a value to the device's key and the caller sends it back opened.
//
// Stateless: the value is HMAC-SHA256(K, message(account_id, device_id, exp)), where K is derived by HKDF from the
// ticket signing seed with its own info label, so no new secret or table. It is good for CHALLENGE_LIFETIME_S and can
// be replayed inside that window by the same device only (nobody else can open it).
//
// Sealed format (core/mcp-relay-client/src/proof.rs opens it; both sides check tests/fixtures/relay-challenge-vector.json):
//   base64url_nopad( 0x01 || epk[32] || iv[12] || AES-256-GCM(key, iv, plaintext = value[32], aad) )
//   shared = X25519(ephemeral secret, device public key), refused if all zero
//   key    = HKDF-SHA256(ikm = shared, salt = epk || device public key, info = CHALLENGE_SEAL_INFO), 32 bytes
//   aad    = ASCII(CHALLENGE_SEAL_INFO + ":" + exp_unix in decimal)

/** How long a challenge, and so a proof, is good for. The Worker refuses an exp further ahead than this. */
export const CHALLENGE_LIFETIME_S = 300;
export const CHALLENGE_SEAL_VERSION = 1;
export const CHALLENGE_SEAL_INFO = "whimbrel-mcp-relay-challenge/v1";
const PROOF_KEY_INFO = "whimbrel-mcp-relay-device-proof-key/v1";
const PROOF_MESSAGE_PREFIX = "whimbrel-mcp-relay-device-proof/v1\n";

/** PKCS#8 prefix of an X25519 private key (OID 1.3.101.110); the 32-byte scalar follows. */
const PKCS8_X25519_PREFIX = new Uint8Array([0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x04, 0x22, 0x04, 0x20]);
/** The X25519 base point (u = 9): X25519(secret, base point) is the secret's public key. */
const X25519_BASE_POINT = (() => {
  const u = new Uint8Array(32);
  u[0] = 9;
  return u;
})();

const utf8 = (s: string) => new TextEncoder().encode(s);
type Bytes = Uint8Array<ArrayBuffer>;
const concat = (...parts: Uint8Array[]): Bytes => {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
};

/** Standard or URL-safe base64, padded or not; null when it is not base64. */
function decodeBase64(s: string): Bytes | null {
  if (!/^[A-Za-z0-9+/_-]*={0,2}$/.test(s)) return null;
  const std = s.replace(/-/g, "+").replace(/_/g, "/").replace(/=+$/, "");
  if (std.length % 4 === 1) return null;
  try {
    return Uint8Array.from(atob(std + "=".repeat((4 - (std.length % 4)) % 4)), (c) => c.charCodeAt(0));
  } catch {
    return null;
  }
}

/** The HMAC key, derived from the ticket signing seed. Throws on a malformed seed, as `signTicket` does. */
async function proofKey(seedB64: string): Promise<CryptoKey> {
  const seed = Uint8Array.from(atob(seedB64), (c) => c.charCodeAt(0));
  if (seed.length !== 32) throw new Error("MCP_RELAY_TICKET_SIGNING_KEY must be base64 of a 32-byte seed");
  const ikm = await crypto.subtle.importKey("raw", seed, "HKDF", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: utf8(PROOF_KEY_INFO) }, ikm, 256);
  return crypto.subtle.importKey("raw", bits, { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
}

/** The bytes the HMAC covers: a fixed prefix, then a JSON array, so no two (account, device, exp) share a message. */
const proofMessage = (accountId: string, deviceId: string, expUnix: number) =>
  utf8(PROOF_MESSAGE_PREFIX + JSON.stringify([accountId, deviceId, expUnix]));

/** The 32-byte value a challenge carries, for this device and expiry. */
export async function proofValue(seedB64: string, accountId: string, deviceId: string, expUnix: number): Promise<Bytes> {
  return new Uint8Array(await crypto.subtle.sign("HMAC", await proofKey(seedB64), proofMessage(accountId, deviceId, expUnix)));
}

/** Test seam: a fixed ephemeral secret and IV make the sealed bytes exact (the shared vector). */
export interface SealFixed {
  ephemeralSecret: Bytes;
  iv: Bytes;
}

/** Seals `plaintext` to the X25519 `devicePublicKey` (32 bytes) in the format above. Throws when the key is not
 * usable (a low-order point gives an all-zero secret, which X25519 refuses). */
export async function sealToDevice(devicePublicKey: Bytes, plaintext: Bytes, expUnix: number, fixed?: SealFixed): Promise<string> {
  if (devicePublicKey.length !== 32) throw new Error("device public key must be 32 bytes");
  let ephPrivate: CryptoKey;
  let epk: Bytes;
  if (fixed) {
    const der = concat(PKCS8_X25519_PREFIX, fixed.ephemeralSecret);
    ephPrivate = await crypto.subtle.importKey("pkcs8", der, { name: "X25519" }, false, ["deriveBits"]);
    const base = await crypto.subtle.importKey("raw", X25519_BASE_POINT, { name: "X25519" }, false, []);
    epk = new Uint8Array(await crypto.subtle.deriveBits({ name: "X25519", public: base } as unknown as Algorithm, ephPrivate, 256));
  } else {
    const pair = (await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"])) as CryptoKeyPair;
    ephPrivate = pair.privateKey;
    epk = new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  }
  const device = await crypto.subtle.importKey("raw", devicePublicKey, { name: "X25519" }, false, []);
  const shared = new Uint8Array(await crypto.subtle.deriveBits({ name: "X25519", public: device } as unknown as Algorithm, ephPrivate, 256));
  if (shared.every((b) => b === 0)) throw new Error("low-order device public key");
  const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveBits"]);
  const keyBits = await crypto.subtle.deriveBits(
    { name: "HKDF", hash: "SHA-256", salt: concat(epk, devicePublicKey), info: utf8(CHALLENGE_SEAL_INFO) },
    ikm,
    256,
  );
  const aes = await crypto.subtle.importKey("raw", keyBits, "AES-GCM", false, ["encrypt"]);
  const iv = fixed ? fixed.iv : crypto.getRandomValues(new Uint8Array(12));
  const ct = new Uint8Array(
    await crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: utf8(`${CHALLENGE_SEAL_INFO}:${expUnix}`) }, aes, plaintext),
  );
  return b64urlNoPad(concat(new Uint8Array([CHALLENGE_SEAL_VERSION]), epk, iv, ct));
}

/** A challenge for this device: its proof value sealed to its public key (base64, as the devices table stores it).
 * Null when the stored key is not a usable X25519 key. */
export async function makeChallenge(
  seedB64: string,
  accountId: string,
  deviceId: string,
  devicePublicKeyB64: string,
  nowMs: number,
): Promise<{ challenge: string; expUnix: number } | null> {
  const pub = decodeBase64(devicePublicKeyB64);
  if (!pub || pub.length !== 32) return null;
  const expUnix = Math.floor(nowMs / 1000) + CHALLENGE_LIFETIME_S;
  const value = await proofValue(seedB64, accountId, deviceId, expUnix);
  try {
    return { challenge: await sealToDevice(pub, value, expUnix), expUnix };
  } catch {
    return null;
  }
}

/** Whether `proof` (`{ value, expUnix }` from the request body) was minted for this account and device and has not
 * expired. Never throws on a malformed proof: anything unusable is false. */
export async function checkProof(seedB64: string, accountId: string, deviceId: string, proof: unknown, nowMs: number): Promise<boolean> {
  if (typeof proof !== "object" || proof === null) return false;
  const { value, expUnix } = proof as { value?: unknown; expUnix?: unknown };
  if (typeof value !== "string" || typeof expUnix !== "number" || !Number.isSafeInteger(expUnix)) return false;
  const nowS = Math.floor(nowMs / 1000);
  if (expUnix <= nowS || expUnix > nowS + CHALLENGE_LIFETIME_S) return false;
  if (!/^[A-Za-z0-9_-]{43}$/.test(value)) return false;
  const mac = decodeBase64(value);
  if (!mac || mac.length !== 32) return false;
  // crypto.subtle.verify compares in constant time.
  return crypto.subtle.verify("HMAC", await proofKey(seedB64), mac, proofMessage(accountId, deviceId, expUnix));
}

/** base64url without padding, as the proof's `value` is sent. */
export const encodeProofValue = (bytes: Uint8Array) => b64urlNoPad(bytes);

// ---- DNS ----

/** The real DNS writer: Cloudflare's DNS records API, one TXT record per name. */
export function cloudflareDns(token: string, zoneId: string): RelayDns {
  const base = `https://api.cloudflare.com/client/v4/zones/${encodeURIComponent(zoneId)}/dns_records`;
  const call = async (url: string, init: RequestInit = {}) => {
    const res = await fetch(url, {
      ...init,
      headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    });
    if (!res.ok) throw new Error(`cloudflare dns ${res.status}`);
    return (await res.json()) as { result?: { id: string }[] };
  };
  const existing = async (name: string) =>
    (await call(`${base}?type=TXT&name=${encodeURIComponent(name)}`)).result?.map((r) => r.id) ?? [];
  const clearTxt = async (name: string) => {
    for (const id of await existing(name)) await call(`${base}/${id}`, { method: "DELETE" });
  };
  return {
    clearTxt,
    async setTxt(name, value) {
      await clearTxt(name);
      await call(base, { method: "POST", body: JSON.stringify({ type: "TXT", name, content: value, ttl: 60 }) });
    },
  };
}
