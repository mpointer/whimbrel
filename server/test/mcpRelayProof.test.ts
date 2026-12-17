// The relay device proof (sec-c H1) in the Workers runtime itself. The route tests in mcpRelay.realsql.test.ts run in
// Node, so this checks that workerd's X25519, HKDF, AES-GCM and HMAC give the same results.
import { expect, it } from "vitest";
import vector from "../../core/mcp-relay-client/tests/fixtures/relay-challenge-vector.json";
import { CHALLENGE_LIFETIME_S, checkProof, encodeProofValue, makeChallenge, proofValue, sealToDevice } from "../src/mcpRelay";

const hexBytes = (h: string) => Uint8Array.from(h.match(/../g)!, (x) => parseInt(x, 16));
const b64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes));
const NOW = Date.UTC(2026, 11, 15, 9, 0, 0);
const SEED = b64(new Uint8Array(32).fill(7));

it("workerd_seals_the_shared_challenge_vector_byte_for_byte", async () => {
  const sealed = await sealToDevice(hexBytes(vector.device_public_hex), hexBytes(vector.plaintext_hex), vector.exp_unix, {
    ephemeralSecret: hexBytes(vector.ephemeral_secret_hex),
    iv: hexBytes(vector.iv_hex),
  });
  expect(sealed).toBe(vector.sealed);
});

it("workerd_makes_a_challenge_for_a_real_key_and_checks_proofs", async () => {
  const pair = (await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"])) as CryptoKeyPair;
  const pub = new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  const out = await makeChallenge(SEED, "acct", "dev-mac", b64(pub), NOW);
  expect(out?.expUnix).toBe(Math.floor(NOW / 1000) + CHALLENGE_LIFETIME_S);
  expect(out?.challenge).toMatch(/^[A-Za-z0-9_-]{124}$/);
  const value = encodeProofValue(await proofValue(SEED, "acct", "dev-mac", out!.expUnix));
  expect(await checkProof(SEED, "acct", "dev-mac", { value, expUnix: out!.expUnix }, NOW)).toBe(true);
  expect(await checkProof(SEED, "acct", "dev-other", { value, expUnix: out!.expUnix }, NOW)).toBe(false);
  expect(await checkProof(SEED, "acct", "dev-mac", { value, expUnix: out!.expUnix }, NOW + CHALLENGE_LIFETIME_S * 1000)).toBe(false);
  // A low-order or malformed stored key is no challenge, not a throw.
  expect(await makeChallenge(SEED, "acct", "dev-mac", b64(new Uint8Array(32)), NOW)).toBeNull();
  expect(await makeChallenge(SEED, "acct", "dev-mac", "mac-key", NOW)).toBeNull();
});
