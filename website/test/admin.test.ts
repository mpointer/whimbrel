import { beforeEach, describe, expect, it } from "vitest";
import { createExecutionContext, env, waitOnExecutionContext } from "cloudflare:test";
import { handle, type Env } from "../src/app";
import { leadsCsv, type LeadRow } from "../src/admin";

const TEAM = "whimbrel.cloudflareaccess.com";
const AUD = "aud-tag-123";
const NOW = Math.floor(Date.now() / 1000);

function b64url(bytes: Uint8Array | string): string {
  const raw = typeof bytes === "string" ? bytes : String.fromCharCode(...bytes);
  return btoa(raw).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

async function keyPair() {
  return (await crypto.subtle.generateKey(
    { name: "RSASSA-PKCS1-v1_5", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair;
}

async function token(privateKey: CryptoKey, claims: Record<string, unknown>, kid = "k1"): Promise<string> {
  const head = b64url(JSON.stringify({ alg: "RS256", kid, typ: "JWT" }));
  const body = b64url(JSON.stringify(claims));
  const sig = new Uint8Array(await crypto.subtle.sign("RSASSA-PKCS1-v1_5", privateKey, new TextEncoder().encode(`${head}.${body}`)));
  return `${head}.${body}.${b64url(sig)}`;
}

let signer: CryptoKeyPair;
let certs: Response;
const SYNC = "https://sync-control.example.turso.io";
let syncCalls: { auth: string | null; body: string }[] = [];
let syncReply: () => Response = () => Response.json({ results: [{ type: "ok", response: { result: { rows: [
  [{ type: "text", value: "ada@example.com" }, { type: "text", value: "free" }, { type: "integer", value: "1794500000000" }, { type: "text", value: "mac,ios" }],
] } } }, { type: "ok" }] });

function fetcher(): typeof fetch {
  return (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    if (url === `${SYNC}/v2/pipeline`) {
      syncCalls.push({ auth: new Headers(init?.headers).get("authorization"), body: String(init?.body) });
      return syncReply();
    }
    return url === `https://${TEAM}/cdn-cgi/access/certs` ? certs.clone() : new Response("nope", { status: 404 });
  }) as typeof fetch;
}

const configured: Partial<Env> = { ADMIN_ACCESS_TEAM: TEAM, ADMIN_ACCESS_AUD: AUD, ADMIN_EMAILS: "mike@example.com" };
const good = { aud: [AUD], iss: `https://${TEAM}`, exp: NOW + 600, email: "Mike@Example.com" };

async function get(path: string, opts: { jwt?: string; env?: Partial<Env>; method?: string } = {}) {
  const headers = opts.jwt ? { "cf-access-jwt-assertion": opts.jwt } : undefined;
  const ctx = createExecutionContext();
  const res = await handle(new Request(`https://whimbrel.test${path}`, { method: opts.method ?? "GET", headers }),
    { ASSETS: env.ASSETS, DB: env.DB, UPDATES_URL: "https://updates.whimbrelapp.com", ...opts.env } as Env, ctx, fetcher());
  await waitOnExecutionContext(ctx);
  return res;
}

async function seed() {
  const old = new Date((NOW - 20 * 86400) * 1000).toISOString(), recent = new Date((NOW - 2 * 86400) * 1000).toISOString();
  await env.DB.batch([
    env.DB.prepare("DELETE FROM beta_signups"), env.DB.prepare("DELETE FROM downloads"), env.DB.prepare("DELETE FROM leads"),
    env.DB.prepare(`INSERT INTO leads (id, email, name, company, platform, created_at, updated_at, utm_source) VALUES
      ('a', 'ada@example.com', 'Ada', 'Analytical', 'mac', ?1, ?1, 'producthunt'),
      ('b', 'bob@example.com', '=HYPERLINK(1)', NULL, 'windows', ?1, ?1, NULL),
      ('c', 'old@example.com', 'Old Lead', NULL, 'mac', ?2, ?2, NULL)`).bind(recent, old),
    env.DB.prepare(`INSERT INTO downloads (lead_id, platform, version, created_at) VALUES ('a', 'mac', '0.9.70', ?1)`).bind(recent),
    env.DB.prepare(`INSERT INTO beta_signups (id, lead_id, email, phones, computer, status, created_at) VALUES
      ('s1', 'a', 'ada@example.com', 'iphone', 'mac', 'approved', ?1)`).bind(recent),
  ]);
}

describe("/admin/leads", () => {
  beforeEach(async () => {
    signer = await keyPair();
    const jwk = (await crypto.subtle.exportKey("jwk", signer.publicKey)) as JsonWebKey;
    certs = Response.json({ keys: [{ ...jwk, kid: "k1" }] });
    await seed();
  });

  it("is 404 until Access is configured, and without a token", async () => {
    expect((await get("/admin/leads", { jwt: await token(signer.privateKey, good) })).status).toBe(404);
    expect((await get("/admin/leads", { env: configured })).status).toBe(404);
  });

  it("shows the last 7 days of leads with their downloads and beta request", async () => {
    const res = await get("/admin/leads", { env: configured, jwt: await token(signer.privateKey, good) });
    expect(res.status).toBe(200);
    expect(res.headers.get("cache-control")).toBe("no-store");
    const html = await res.text();
    expect(html).toContain("2 signed up in the last 7 days; 1 downloaded.");
    expect(html).toContain("mac 0.9.70");
    expect(html).toContain("approved (iphone)");
    expect(html).toContain("producthunt");
    expect(html).not.toContain("old@example.com");
    expect(html).toContain("=HYPERLINK(1)");
    expect(html).not.toContain("<script");
  });

  it("counts every download in the window by platform and version, with or without a lead, and by campaign (#1426)", async () => {
    const recent = new Date((NOW - 1 * 86400) * 1000).toISOString(), old = new Date((NOW - 20 * 86400) * 1000).toISOString();
    await env.DB.batch([
      env.DB.prepare(`INSERT INTO downloads (lead_id, platform, version, utm_source, created_at) VALUES
        (NULL, 'mac', '0.9.98', 'producthunt', ?1), (NULL, 'mac', '0.9.98', NULL, ?1), (NULL, 'windows', '0.9.98 arm64', 'producthunt', ?1),
        (NULL, 'windows', '0.9.98', NULL, ?2)`).bind(recent, old),
      env.DB.prepare("UPDATE leads SET wants_teams_at = ?1 WHERE id = 'a'").bind(recent),
    ]);
    const html = await (await get("/admin/leads", { env: configured, jwt: await token(signer.privateKey, good) })).text();
    expect(html).toContain("4 downloads in the last 7 days: Mac 3, Windows 1. 3 without a registration.");
    expect(html).toContain("<td>mac</td><td>0.9.98</td><td>2</td>");
    expect(html).toContain("<td>windows</td><td>0.9.98 arm64</td><td>1</td>");
    expect(html).toContain("<td>producthunt</td><td>2</td>");
    expect(html).toContain("<th>Teams</th>");
    expect(html).toMatch(/<td>\d{4}-\d\d-\d\d \d\d:\d\d<\/td>/);
  });

  it("also allows the emails in the ADMIN_EMAILS_EXTRA secret", async () => {
    const jwt = await token(signer.privateKey, { ...good, email: "Second@Example.com" });
    expect((await get("/admin/leads", { env: configured, jwt })).status).toBe(404);
    expect((await get("/admin/leads", { env: { ...configured, ADMIN_EMAILS_EXTRA: "second@example.com" }, jwt })).status).toBe(200);
  });

  it("says how to turn on app use when the sync secrets aren't set", async () => {
    const html = await (await get("/admin/leads", { env: configured, jwt: await token(signer.privateKey, good) })).text();
    expect(html).toContain("App use isn't shown");
  });

  it("shows which leads use the app, read with the read-only token", async () => {
    syncCalls = [];
    const env2 = { ...configured, ADMIN_SYNC_DB_URL: "libsql://sync-control.example.turso.io", ADMIN_SYNC_DB_TOKEN: "ro-token" };
    const html = await (await get("/admin/leads", { env: env2, jwt: await token(signer.privateKey, good) })).text();
    expect(html).toContain("1 use the app");
    expect(html).toContain("free · ios, mac");
    expect(html).toContain("2026-11-12");
    expect(syncCalls).toHaveLength(1);
    expect(syncCalls[0].auth).toBe("Bearer ro-token");
    expect(syncCalls[0].body).toContain("ada@example.com");
    expect(syncCalls[0].body).toContain("bob@example.com");
    const csv = await (await get("/admin/leads.csv", { env: env2, jwt: await token(signer.privateKey, good) })).text();
    expect(csv.split("\r\n")[0]).toContain("Uses the app");
  });

  it("still shows the leads when the sync database can't be read", async () => {
    syncReply = () => new Response("down", { status: 502 });
    const env2 = { ...configured, ADMIN_SYNC_DB_URL: "libsql://sync-control.example.turso.io", ADMIN_SYNC_DB_TOKEN: "ro-token" };
    const res = await get("/admin/leads", { env: env2, jwt: await token(signer.privateKey, good) });
    expect(res.status).toBe(200);
    const html = await res.text();
    expect(html).toContain("ada@example.com");
    expect(html).toContain("couldn't be read");
  });

  it("widens to all time", async () => {
    const html = await (await get("/admin/leads?days=all", { env: configured, jwt: await token(signer.privateKey, good) })).text();
    expect(html).toContain("old@example.com");
    expect(html).toContain("3 signed up in all time");
  });

  it("refuses a wrong audience, an expired token, another email, another key, and a non-GET", async () => {
    const other = await keyPair();
    for (const jwt of [
      await token(signer.privateKey, { ...good, aud: ["someone-else"] }),
      await token(signer.privateKey, { ...good, exp: NOW - 1 }),
      await token(signer.privateKey, { ...good, email: "eve@example.com" }),
      await token(signer.privateKey, { ...good, iss: "https://evil.cloudflareaccess.com" }),
      await token(other.privateKey, good),
      await token(signer.privateKey, good, "unknown-kid"),
      "not.a.jwt",
    ]) {
      expect((await get("/admin/leads", { env: configured, jwt })).status).toBe(404);
    }
    expect((await get("/admin/leads", { env: configured, jwt: await token(signer.privateKey, good), method: "POST" })).status).toBe(405);
  });

  it("exports CSV for the same window", async () => {
    const res = await get("/admin/leads.csv?days=30", { env: configured, jwt: await token(signer.privateKey, good) });
    expect(res.headers.get("content-type")).toContain("text/csv");
    expect(res.headers.get("content-disposition")).toContain("whimbrel-leads-30.csv");
    const csv = await res.text();
    expect(csv.split("\r\n")[0]).toMatch(/^Signed up,Name,Email/);
    expect(csv).toContain("old@example.com");
  });
});

describe("leadsCsv", () => {
  it("never lets a cell start a spreadsheet formula, and quotes commas", () => {
    const row = { email: "a@b.c", name: "=cmd|' /C calc'!A0", company: "Acme, Inc", downloads: 0, registrations: 1,
      marketing_opt_in: 0, platform: "mac", created_at: "2026-11-12T10:00:00Z" } as LeadRow;
    const line = leadsCsv([row]).split("\r\n")[1];
    expect(line).toContain("'=cmd");
    expect(line).toContain('"Acme, Inc"');
  });
});
