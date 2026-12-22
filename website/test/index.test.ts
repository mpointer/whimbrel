import { beforeEach, describe, expect, it } from "vitest";
import { createExecutionContext, env, waitOnExecutionContext } from "cloudflare:test";
import { handle, LEAD_COOKIE, type Env } from "../src/app";

const UPDATES = "https://updates.whimbrelapp.com";

interface Call {
  url: string;
  init?: RequestInit;
}

/** A stand-in for global fetch: serves the two release manifests and records every call
 * (Turnstile, the lead webhook) so tests can assert on outbound traffic. */
function fakeFetch(overrides: Record<string, () => Response> = {}) {
  const calls: Call[] = [];
  const routes: Record<string, () => Response> = {
    [`${UPDATES}/version.json`]: () => Response.json({ version: "0.9.21", url: `${UPDATES}/Whimbrel-0.9.21.zip`, sha256: "x" }),
    [`${UPDATES}/windows/latest.json`]: () =>
      Response.json({
        version: "0.9.21",
        platforms: {
          "windows-x86_64": { signature: "s", url: `${UPDATES}/windows/Whimbrel_0.9.21_x64-setup.exe` },
          "windows-aarch64": { signature: "s", url: `${UPDATES}/windows/Whimbrel_0.9.21_arm64-setup.exe` },
        },
      }),
    ...overrides,
  };
  const fn = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    calls.push({ url, init });
    const route = routes[url];
    return route ? route() : new Response("not found", { status: 404 });
  }) as typeof fetch;
  return { fn, calls };
}

function testEnv(extra: Partial<Env> = {}): Env {
  return { ASSETS: env.ASSETS, DB: env.DB, UPDATES_URL: UPDATES, ...extra };
}

async function call(request: Request, opts: { env?: Partial<Env>; fetch?: ReturnType<typeof fakeFetch> } = {}) {
  const ctx = createExecutionContext();
  const f = opts.fetch ?? fakeFetch();
  const response = await handle(request, testEnv(opts.env), ctx, f.fn);
  await waitOnExecutionContext(ctx);
  return response;
}

function registerJson(body: Record<string, unknown>) {
  return new Request("https://whimbrel.test/api/register", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

const valid = { name: "Ada Lovelace", email: "Ada@Example.com", platform: "mac", company: "Analytical", role: "engineer", teamSize: "2-10" };

function cookieFrom(response: Response): string {
  const header = response.headers.get("set-cookie") ?? "";
  const m = header.match(new RegExp(`${LEAD_COOKIE}=([^;]+)`));
  if (!m) throw new Error(`no lead cookie in: ${header}`);
  return `${LEAD_COOKIE}=${m[1]}`;
}

beforeEach(async () => {
  await env.DB.exec("DELETE FROM downloads; DELETE FROM email_preference_events; DELETE FROM leads;");
});

describe("POST /api/register", () => {
  it("stores a valid lead, normalizes the email, and sets the lead cookie", async () => {
    const res = await call(registerJson({ ...valid, marketingOptIn: true, utm_source: "newsletter", landing_page: "/features/meeting-notes/" }));
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ ok: true, next: "/download/thanks/?platform=mac" });
    const cookie = res.headers.get("set-cookie")!;
    expect(cookie).toContain("HttpOnly");
    expect(cookie).toContain("Secure");
    expect(cookie).toContain("SameSite=Lax");

    const row = await env.DB.prepare("SELECT * FROM leads").first<Record<string, unknown>>();
    expect(row).toMatchObject({
      email: "ada@example.com",
      name: "Ada Lovelace",
      company: "Analytical",
      role: "engineer",
      team_size: "2-10",
      platform: "mac",
      marketing_opt_in: 1,
      utm_source: "newsletter",
      landing_page: "/features/meeting-notes/",
      registrations: 1,
    });
  });

  it("rejects missing or invalid fields with per-field errors and stores nothing", async () => {
    const res = await call(registerJson({ name: " ", email: "not-an-email", platform: "linux" }));
    expect(res.status).toBe(400);
    const body = (await res.json()) as { ok: boolean; errors: Record<string, string> };
    expect(body.ok).toBe(false);
    expect(Object.keys(body.errors).sort()).toEqual(["email", "name", "platform"]);
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM leads").first("n")).toBe(0);
  });

  it("drops unknown select values instead of rejecting the lead", async () => {
    const res = await call(registerJson({ ...valid, role: "astronaut", teamSize: "lots" }));
    expect(res.status).toBe(200);
    const row = await env.DB.prepare("SELECT role, team_size FROM leads").first();
    expect(row).toEqual({ role: null, team_size: null });
  });

  it("re-registering the same email updates one row, keeps the id and first-touch attribution, and never revokes opt-in", async () => {
    const first = await call(registerJson({ ...valid, marketingOptIn: true, utm_source: "google" }));
    const second = await call(registerJson({ ...valid, email: "ada@example.com", platform: "windows", company: "", utm_source: "twitter" }));
    expect(cookieFrom(first)).toBe(cookieFrom(second));

    const rows = await env.DB.prepare("SELECT * FROM leads").all<Record<string, unknown>>();
    expect(rows.results).toHaveLength(1);
    expect(rows.results[0]).toMatchObject({
      platform: "windows",
      company: "Analytical",
      marketing_opt_in: 1,
      utm_source: "google",
      registrations: 2,
    });
  });

  it("answers a filled honeypot like a success but stores nothing", async () => {
    const res = await call(registerJson({ ...valid, whimbrel_hp: "http://spam.example" }));
    expect(res.status).toBe(200);
    expect(res.headers.get("set-cookie")).toBeNull();
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM leads").first("n")).toBe(0);
  });

  it("accepts a plain form post and redirects to the thank-you page", async () => {
    const form = new URLSearchParams({ ...valid, platform: "windows" });
    const res = await call(
      new Request("https://whimbrel.test/api/register", {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: form.toString(),
      }),
    );
    expect(res.status).toBe(303);
    expect(res.headers.get("location")).toBe("/download/thanks/?platform=windows");
    expect(res.headers.get("set-cookie")).toContain(LEAD_COOKIE);
  });

  it("registers a Windows on Arm choice as windows and sends it to the Arm download", async () => {
    const res = await call(registerJson({ ...valid, email: "arm@example.com", platform: "windows-arm" }));
    expect(await res.json()).toEqual({ ok: true, next: "/download/thanks/?platform=windows&arch=arm64" });
    const lead = await env.DB.prepare("SELECT platform FROM leads WHERE email = 'arm@example.com'").first("platform");
    expect(lead).toBe("windows");
  });

  it("redirects an invalid form post back to the form with an error flag", async () => {
    const res = await call(
      new Request("https://whimbrel.test/api/register", {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: "name=&email=x",
      }),
    );
    expect(res.status).toBe(303);
    expect(res.headers.get("location")).toBe("/download/?error=1#register");
  });

  it("requires a valid Turnstile token when TURNSTILE_SECRET is set", async () => {
    const turnstile = "https://challenges.cloudflare.com/turnstile/v0/siteverify";
    const failing = fakeFetch({ [turnstile]: () => Response.json({ success: false }) });
    const denied = await call(registerJson({ ...valid, "cf-turnstile-response": "bad" }), { env: { TURNSTILE_SECRET: "s" }, fetch: failing });
    expect(denied.status).toBe(403);
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM leads").first("n")).toBe(0);

    const passing = fakeFetch({ [turnstile]: () => Response.json({ success: true }) });
    const allowed = await call(registerJson({ ...valid, "cf-turnstile-response": "good" }), { env: { TURNSTILE_SECRET: "s" }, fetch: passing });
    expect(allowed.status).toBe(200);
    expect(passing.calls.map((c) => c.url)).toContain(turnstile);
  });

  it("posts the lead to LEAD_WEBHOOK_URL without the bot-check fields", async () => {
    const hook = "https://hooks.example.com/lead";
    const f = fakeFetch({ [hook]: () => new Response("ok") });
    await call(registerJson({ ...valid, "cf-turnstile-response": "t" }), { env: { LEAD_WEBHOOK_URL: hook }, fetch: f });
    const sent = f.calls.find((c) => c.url === hook);
    expect(sent).toBeDefined();
    const payload = JSON.parse(String(sent!.init!.body));
    expect(payload).toMatchObject({ event: "lead.registered", email: "ada@example.com", platform: "mac" });
    expect(payload).not.toHaveProperty("turnstileToken");
    expect(payload).not.toHaveProperty("honeypot");
  });

  describe("email", () => {
    const RESEND = "https://api.resend.com/emails";
    const emailEnv = {
      RESEND_API_KEY: "re_test",
      EMAIL_FROM: "Whimbrel <whimbrel@futuremeanswered.com>",
      EMAIL_REPLY_TO: "mike@futuremeanswered.com",
      LEAD_ALERT_EMAIL: "mike@futuremeanswered.com",
    };
    const sentEmails = (f: ReturnType<typeof fakeFetch>) =>
      f.calls.filter((c) => c.url === RESEND).map((c) => JSON.parse(String(c.init!.body)) as Record<string, unknown>);

    it("alerts the team about a registration from a cached form, but sends the registrant nothing (#1426)", async () => {
      const f = fakeFetch({ [RESEND]: () => Response.json({ id: "e1" }) });
      await call(registerJson(valid), { env: emailEnv, fetch: f });
      const sent = sentEmails(f);
      expect(sent.map((e) => (e.to as string[])[0])).toEqual(["mike@futuremeanswered.com"]);
      expect(sent[0]).toMatchObject({ reply_to: "ada@example.com", subject: "New Whimbrel lead: Ada Lovelace (Analytical), Mac" });
      expect(f.calls.find((c) => c.url === RESEND)!.init!.headers).toMatchObject({ authorization: "Bearer re_test" });
      // The next-day "your download links" note is not due either.
      expect(await env.DB.prepare("SELECT followup_sent_at IS NOT NULL AS done FROM leads").first("done")).toBe(1);
    });

    it("alerts on a returning lead", async () => {
      await call(registerJson(valid), { env: emailEnv, fetch: fakeFetch({ [RESEND]: () => Response.json({}) }) });
      const f = fakeFetch({ [RESEND]: () => Response.json({}) });
      await call(registerJson({ ...valid, platform: "windows" }), { env: emailEnv, fetch: f });
      const sent = sentEmails(f);
      expect(sent).toHaveLength(1);
      expect(sent[0].subject).toBe("Returning Whimbrel lead: Ada Lovelace (Analytical), Windows");
    });

    it("escapes registrant text in HTML email", async () => {
      const f = fakeFetch({ [RESEND]: () => Response.json({}) });
      await call(registerJson({ ...valid, name: "<b>Eve</b> X", company: "<script>" }), { env: emailEnv, fetch: f });
      for (const email of sentEmails(f)) {
        expect(email.html).not.toContain("<b>Eve</b>");
        expect(email.html).not.toContain("<script>");
      }
    });

    it("sends nothing without RESEND_API_KEY, and a Resend failure never fails the registration", async () => {
      const off = fakeFetch();
      await call(registerJson(valid), { env: { ...emailEnv, RESEND_API_KEY: undefined }, fetch: off });
      expect(off.calls.some((c) => c.url === RESEND)).toBe(false);

      const failing = fakeFetch({ [RESEND]: () => new Response("down", { status: 500 }) });
      const res = await call(registerJson({ ...valid, email: "grace@example.com" }), { env: emailEnv, fetch: failing });
      expect(res.status).toBe(200);
    });

    it("sends nothing for a honeypot submission", async () => {
      const f = fakeFetch({ [RESEND]: () => Response.json({}) });
      await call(registerJson({ ...valid, whimbrel_hp: "x" }), { env: emailEnv, fetch: f });
      expect(sentEmails(f)).toHaveLength(0);
    });
  });

  it("rejects other methods", async () => {
    const res = await call(new Request("https://whimbrel.test/api/register"));
    expect(res.status).toBe(405);
  });
});

describe("POST /api/news: release news, the only email a download asks for (#1426)", () => {
  const RESEND = "https://api.resend.com/emails";
  const mailEnv = { RESEND_API_KEY: "re_test", EMAIL_FROM: "Whimbrel <whimbrel@futuremeanswered.com>", EMAIL_TOKEN_SECRET: "t-secret", LEAD_ALERT_EMAIL: "mike@futuremeanswered.com" };
  const news = (body: Record<string, unknown>) =>
    new Request("https://whimbrel.test/api/news", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  const mails = (f: ReturnType<typeof fakeFetch>) => f.calls.filter((c) => c.url === RESEND).map((c) => JSON.parse(String(c.init!.body)) as Record<string, unknown>);

  it("needs only an email, saves an opted-out lead and sends just the confirmation link", async () => {
    const f = fakeFetch({ [RESEND]: () => Response.json({ id: "e1" }) });
    const res = await call(news({ email: "Ada@Example.com", utm_source: "producthunt", signup_language: "fr" }), { env: mailEnv, fetch: f });
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ ok: true, status: "sent" });
    const row = await env.DB.prepare("SELECT * FROM leads").first<Record<string, unknown>>();
    expect(row).toMatchObject({ email: "ada@example.com", name: "", platform: "none", product_emails: "opted_out", marketing_opt_in: 1, utm_source: "producthunt", signup_language: "fr" });
    expect(row!.followup_sent_at).not.toBeNull();
    const sent = mails(f);
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ to: ["ada@example.com"], subject: "Confirmez les nouvelles de Whimbrel" });
    expect(String(sent[0].text)).not.toContain("inscription");
    expect(res.headers.get("set-cookie")).toBeNull();
  });

  it("rejects a bad email and stores nothing", async () => {
    const res = await call(news({ email: "nope" }), { env: mailEnv });
    expect(res.status).toBe(400);
    expect(await res.json()).toEqual({ ok: false, errors: { email: "Enter a valid email address." } });
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM leads").first("n")).toBe(0);
  });

  it("keeps an existing lead's details, and answers a subscribed address exactly like a new one, sending nothing", async () => {
    await call(registerJson(valid));
    await env.DB.prepare("UPDATE leads SET product_emails = 'opted_in'").run();
    const f = fakeFetch({ [RESEND]: () => Response.json({}) });
    const res = await call(news({ email: "ada@example.com" }), { env: mailEnv, fetch: f });
    expect(await res.json()).toEqual({ ok: true, status: "sent" });
    expect(mails(f)).toHaveLength(0);
    expect(await env.DB.prepare("SELECT name, company, platform FROM leads").first()).toEqual({ name: "Ada Lovelace", company: "Analytical", platform: "mac" });
  });

  it("answers a honeypot like a success and stores nothing", async () => {
    const res = await call(news({ email: "bot@example.com", whimbrel_hp: "x" }), { env: mailEnv });
    expect(await res.json()).toEqual({ ok: true, status: "sent" });
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM leads").first("n")).toBe(0);
  });

  it("says when the confirmation could not be sent", async () => {
    const res = await call(news({ email: "ada@example.com" }), { env: { ...mailEnv, EMAIL_FROM: undefined } });
    expect(res.status).toBe(503);
    expect(await res.json()).toEqual({ ok: false, errors: { form: "We couldn't send the confirmation email. Please try again later." } });
  });

  it("a form post without script goes to the check-your-email page in the form's language", async () => {
    const res = await call(
      new Request("https://whimbrel.test/api/news", {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: "email=ada%40example.com&signup_language=es",
      }),
      { env: mailEnv, fetch: fakeFetch({ [RESEND]: () => Response.json({}) }) },
    );
    expect(res.status).toBe(303);
    expect(res.headers.get("location")).toBe("/es/download/news/");
  });

  it("rejects other methods", async () => {
    expect((await call(new Request("https://whimbrel.test/api/news"))).status).toBe(405);
  });
});

describe("GET /api/download/:platform", () => {
  const downloadRows = async () =>
    (
      await env.DB.prepare(
        "SELECT lead_id, platform, version, country, utm_source, utm_medium, utm_campaign, referrer, landing_page FROM downloads ORDER BY id",
      ).all()
    ).results;

  it("sends a visitor with no registration straight to the installer and counts the download (#1426)", async () => {
    const res = await call(new Request("https://whimbrel.test/api/download/windows"));
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toBe(`${UPDATES}/windows/Whimbrel_0.9.21_x64-setup.exe`);
    expect(res.headers.get("set-cookie")).toBeNull();
    expect(await downloadRows()).toEqual([
      { lead_id: null, platform: "windows", version: "0.9.21", country: null, utm_source: null, utm_medium: null, utm_campaign: null, referrer: null, landing_page: null },
    ]);
  });

  it("keeps the visitor's campaign tags on an anonymous download", async () => {
    const q = new URLSearchParams({
      utm_source: "producthunt",
      utm_medium: "launch",
      utm_campaign: "2027-01-05",
      referrer: "https://www.producthunt.com/",
      landing_page: "/?utm_source=producthunt",
    });
    const res = await call(new Request(`https://whimbrel.test/api/download/mac?${q}`));
    expect(res.headers.get("location")).toBe(`${UPDATES}/Whimbrel-0.9.21.zip`);
    expect(await downloadRows()).toEqual([
      {
        lead_id: null,
        platform: "mac",
        version: "0.9.21",
        country: null,
        utm_source: "producthunt",
        utm_medium: "launch",
        utm_campaign: "2027-01-05",
        referrer: "https://www.producthunt.com/",
        landing_page: "/?utm_source=producthunt",
      },
    ]);
  });

  it("trims and caps campaign tags, and stores empty ones as null", async () => {
    const res = await call(new Request(`https://whimbrel.test/api/download/mac?utm_source=${"x".repeat(300)}&utm_medium=%20%20&referrer=${"r".repeat(900)}`));
    expect(res.status).toBe(302);
    const [row] = (await downloadRows()) as Record<string, string | null>[];
    expect(row.utm_source).toHaveLength(200);
    expect(row.utm_medium).toBeNull();
    expect(row.referrer).toHaveLength(500);
  });

  it("treats a cookie for an unknown lead as no lead, and still downloads", async () => {
    const res = await call(
      new Request("https://whimbrel.test/api/download/mac", { headers: { cookie: `${LEAD_COOKIE}=00000000-0000-4000-8000-000000000000` } }),
    );
    expect(res.headers.get("location")).toBe(`${UPDATES}/Whimbrel-0.9.21.zip`);
    expect(((await downloadRows()) as { lead_id: string | null }[])[0].lead_id).toBeNull();
  });

  it("redirects a known crawler without counting it", async () => {
    for (const ua of ["Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)", "Mozilla/5.0 (compatible; bingbot/2.0)", "curl/8.4.0"]) {
      const res = await call(new Request("https://whimbrel.test/api/download/mac", { headers: { "user-agent": ua } }));
      expect(res.status).toBe(302);
    }
    expect(await downloadRows()).toEqual([]);
  });

  it("still sends the visitor to the installer when the download can't be recorded", async () => {
    // For example, the Worker deployed before migration 0004 added the campaign columns.
    await env.DB.prepare("ALTER TABLE downloads DROP COLUMN utm_source").run();
    try {
      const res = await call(new Request("https://whimbrel.test/api/download/mac"));
      expect(res.status).toBe(302);
      expect(res.headers.get("location")).toMatch(/^https:\/\/updates\./);
    } finally {
      await env.DB.prepare("ALTER TABLE downloads ADD COLUMN utm_source TEXT").run();
    }
  });

  it("asks search engines not to index the download redirect", async () => {
    const res = await call(new Request("https://whimbrel.test/api/download/mac"));
    expect(res.headers.get("x-robots-tag")).toBe("noindex");
    expect(res.headers.get("cache-control")).toBe("no-store");
  });

  it("redirects a registered visitor to the current installer and records the download", async () => {
    const cookie = cookieFrom(await call(registerJson(valid)));
    const mac = await call(new Request("https://whimbrel.test/api/download/mac", { headers: { cookie } }));
    expect(mac.status).toBe(302);
    expect(mac.headers.get("location")).toBe(`${UPDATES}/Whimbrel-0.9.21.zip`);

    const win = await call(new Request("https://whimbrel.test/api/download/windows", { headers: { cookie: `other=1; ${cookie}` } }));
    expect(win.headers.get("location")).toBe(`${UPDATES}/windows/Whimbrel_0.9.21_x64-setup.exe`);

    const downloads = await env.DB.prepare("SELECT platform, version, lead_id IS NOT NULL AS attributed FROM downloads ORDER BY id").all();
    expect(downloads.results).toEqual([
      { platform: "mac", version: "0.9.21", attributed: 1 },
      { platform: "windows", version: "0.9.21", attributed: 1 },
    ]);
  });

  it("accepts the email link's ?lead= in place of the cookie, and sets the cookie", async () => {
    const leadId = cookieFrom(await call(registerJson(valid))).split("=")[1];
    const res = await call(new Request(`https://whimbrel.test/api/download/windows?lead=${leadId}`));
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toBe(`${UPDATES}/windows/Whimbrel_0.9.21_x64-setup.exe`);
    expect(cookieFrom(res)).toBe(`${LEAD_COOKIE}=${leadId}`);
  });

  it("treats an unknown or malformed ?lead= as no lead: downloads, sets no cookie", async () => {
    for (const lead of ["00000000-0000-4000-8000-000000000000", "not-a-uuid"]) {
      const res = await call(new Request(`https://whimbrel.test/api/download/mac?lead=${lead}`));
      expect(res.headers.get("location")).toBe(`${UPDATES}/Whimbrel-0.9.21.zip`);
      expect(res.headers.get("set-cookie")).toBeNull();
    }
    expect(((await downloadRows()) as { lead_id: string | null }[]).map((r) => r.lead_id)).toEqual([null, null]);
  });

  it("never redirects to a host other than the updates Worker", async () => {
    const cookie = cookieFrom(await call(registerJson(valid)));
    const evil = fakeFetch({ [`${UPDATES}/version.json`]: () => Response.json({ version: "6.6.6", url: "https://evil.example/Whimbrel.zip" }) });
    const res = await call(new Request("https://whimbrel.test/api/download/mac", { headers: { cookie } }), { fetch: evil });
    expect(res.headers.get("location")).toBe("/download/unavailable/?platform=mac");
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM downloads").first("n")).toBe(0);
  });

  it("accepts an installer on the updates Worker's workers.dev address when UPDATES_HOSTS lists it", async () => {
    const cookie = cookieFrom(await call(registerJson(valid)));
    const custom = "https://kestrel-updates-worker.mpointer.workers.dev/Whimbrel-1.0.0.zip";
    const f = () => fakeFetch({ [`${UPDATES}/version.json`]: () => Response.json({ version: "1.0.0", url: custom }) });
    const allowed = await call(new Request("https://whimbrel.test/api/download/mac", { headers: { cookie } }), {
      env: { UPDATES_HOSTS: "kestrel-updates-worker.mpointer.workers.dev" },
      fetch: f(),
    });
    expect(allowed.headers.get("location")).toBe(custom);
    const refused = await call(new Request("https://whimbrel.test/api/download/mac", { headers: { cookie } }), { fetch: f() });
    expect(refused.headers.get("location")).toBe("/download/unavailable/?platform=mac");
  });

  it("sends a Windows on Arm visitor to the arm64 installer, with or without a lead", async () => {
    const anonymous = await call(new Request("https://whimbrel.test/api/download/windows-arm"));
    expect(anonymous.headers.get("location")).toBe(`${UPDATES}/windows/Whimbrel_0.9.21_arm64-setup.exe`);

    const cookie = cookieFrom(await call(registerJson(valid)));
    const res = await call(new Request("https://whimbrel.test/api/download/windows-arm", { headers: { cookie } }));
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toBe(`${UPDATES}/windows/Whimbrel_0.9.21_arm64-setup.exe`);
    const row = await env.DB.prepare("SELECT platform, version FROM downloads ORDER BY id DESC").first();
    expect(row).toEqual({ platform: "windows", version: "0.9.21 arm64" });
  });

  it("has no Arm download, and says so, when the manifest lists only x64", async () => {
    const cookie = cookieFrom(await call(registerJson(valid)));
    const x64Only = () =>
      fakeFetch({
        [`${UPDATES}/windows/latest.json`]: () =>
          Response.json({ version: "0.9.22", platforms: { "windows-x86_64": { signature: "s", url: `${UPDATES}/windows/Whimbrel_0.9.22_x64-setup.exe` } } }),
      });
    const res = await call(new Request("https://whimbrel.test/api/download/windows-arm", { headers: { cookie } }), { fetch: x64Only() });
    expect(res.headers.get("location")).toBe("/download/unavailable/?platform=windows&arch=arm64");
    const releases = await call(new Request("https://whimbrel.test/api/releases"), { fetch: x64Only() });
    expect(((await releases.json()) as { windows_arm: unknown }).windows_arm).toBeNull();
  });

  it("shows the unavailable page when nothing is published, with or without a lead, and counts nothing", async () => {
    const cookie = cookieFrom(await call(registerJson(valid)));
    const empty = () => fakeFetch({ [`${UPDATES}/windows/latest.json`]: () => new Response("Not Found", { status: 404 }) });
    for (const headers of [{ cookie }, {}] as Record<string, string>[]) {
      const res = await call(new Request("https://whimbrel.test/api/download/windows", { headers }), { fetch: empty() });
      expect(res.headers.get("location")).toBe("/download/unavailable/?platform=windows");
    }
    expect(await downloadRows()).toEqual([]);
  });
});

describe("canonical host", () => {
  const hosts = { CANONICAL_HOST: "whimbrelapp.com", REDIRECT_HOSTS: "www.whimbrelapp.com, kestrel-website.mpointer.workers.dev" };

  it("301s a listed host to the same path and query on the canonical host", async () => {
    const res = await call(new Request("https://www.whimbrelapp.com/pricing/?utm_source=x#faq"), { env: hosts });
    expect(res.status).toBe(301);
    expect(res.headers.get("location")).toBe("https://whimbrelapp.com/pricing/?utm_source=x");
    const old = await call(new Request("https://kestrel-website.mpointer.workers.dev/download/mac/"), { env: hosts });
    expect(old.headers.get("location")).toBe("https://whimbrelapp.com/download/mac/");
  });

  it("uses 308 for a form post so the method survives", async () => {
    const res = await call(new Request("https://www.whimbrelapp.com/api/register", { method: "POST", body: "x" }), { env: hosts });
    expect(res.status).toBe(308);
    expect(await env.DB.prepare("SELECT COUNT(*) AS n FROM leads").first("n")).toBe(0);
  });

  it("serves the canonical host, unlisted hosts, and everything when CANONICAL_HOST is unset", async () => {
    for (const [url, extra] of [
      ["https://whimbrelapp.com/", hosts],
      ["https://kestrel-website.mpointer.workers.dev/", { CANONICAL_HOST: "whimbrelapp.com", REDIRECT_HOSTS: "www.whimbrelapp.com" }],
      ["https://www.whimbrelapp.com/", {}],
    ] as const) {
      const res = await call(new Request(url), { env: extra });
      expect(res.status, url).toBe(200);
    }
  });
});

describe("other routes", () => {
  it("GET /api/releases reports versions without download URLs", async () => {
    const res = await call(new Request("https://whimbrel.test/api/releases"));
    expect(await res.json()).toEqual({ mac: { version: "0.9.21" }, windows: { version: "0.9.21" }, windows_arm: { version: "0.9.21" } });
  });

  it("unknown /api/ paths are JSON 404s", async () => {
    const res = await call(new Request("https://whimbrel.test/api/nope"));
    expect(res.status).toBe(404);
  });

  it("serves the built home page from the asset store", async () => {
    const res = await call(new Request("https://whimbrel.test/"));
    expect(res.status).toBe(200);
    const html = await res.text();
    expect(html).toContain("<h1>Your client calls are stored");
    expect(html).toContain('"@type":"FAQPage"');
  });

  // Consent: the product-email box is never ticked for the visitor, in any language, and it
  // sits right above the submit button. The thank-you page's ask stays hidden until the
  // script learns the visitor is a lead who isn't opted in.
  it("downloads need no form: the pages offer plain download links, the news form and an unticked early access box (#1426)", async () => {
    for (const prefix of ["", "/es", "/fr", "/de"]) {
      const html = await (await call(new Request(`https://whimbrel.test${prefix}/download/`))).text();
      expect(html, prefix).toMatch(/href="(\/es|\/fr|\/de)?\/download\/thanks\/\?platform=mac"/);
      expect(html, prefix).not.toContain('id="register-form"');
      expect(html, prefix).toContain('id="news-form" action="/api/news"');
      expect(html, prefix).toContain('id="beta-form" action="/api/beta"');
      expect(html, prefix).toContain('<input type="hidden" name="form" value="early-access">');
      for (const name of ["wantsBeta", "wantsTeams", "marketingOptIn"]) {
        const box = html.match(new RegExp(`<input type="checkbox" name="${name}"[^>]*>`));
        expect(box, `${prefix} ${name}`).not.toBeNull();
        expect(box![0], `${prefix} ${name}`).not.toMatch(/\bchecked\b/);
      }
      const thanks = await (await call(new Request(`https://whimbrel.test${prefix}/download/thanks/`))).text();
      expect(thanks, prefix).toContain('id="news-form"');
      expect(thanks, prefix).toMatch(/href="(\/es|\/fr|\/de)?\/api\/download\/mac"/);
      for (const page of ["/download/mac/", "/download/windows/"]) {
        const p = await (await call(new Request(`https://whimbrel.test${prefix}${page}`))).text();
        // The old line: "First time here? You'll be asked to register before the download starts."
        expect(p, prefix + page).not.toMatch(/#register|asked to register|before the download starts/i);
        expect(p, prefix + page).toMatch(/href="(\/es|\/fr|\/de)?\/download\/thanks\/\?platform=(mac|windows)"/);
      }
    }
    const en = await (await call(new Request("https://whimbrel.test/download/"))).text();
    expect(en).toContain("No registration needed.");
    expect(en).toContain("The optional Plus plan needs an account, which you create in the app.");
  });

  it("pricing_states_plus_price_and_tax", async () => {
    const html = await (await call(new Request("https://whimbrel.test/pricing/"))).text();
    expect(html).toContain("$15");
    expect(html).toContain("$144 a year");
    expect(html).toContain("$12 a month billed annually");
    expect(html).not.toContain("$50 a year");
    expect(html).not.toContain("$5 a month");
    expect(html).not.toContain("Private mode");
    expect(html).toContain("Plus tax where applicable");
    expect(html).not.toContain("Nothing is for sale yet");
  });

  it("cloud_thanks_and_cancelled_pages_are_noindex", async () => {
    for (const path of ["/cloud/thanks/", "/cloud/cancelled/"]) {
      const res = await call(new Request(`https://whimbrel.test${path}`));
      expect(res.status).toBe(200);
      expect(await res.text()).toMatch(/<meta name="robots" content="noindex/);
    }
  });

  it("robots_disallows_cloud_pages", async () => {
    const txt = await (await call(new Request("https://whimbrel.test/robots.txt"))).text();
    expect(txt).toContain("Disallow: /cloud/");
  });

  it("terms_has_the_cloud_section", async () => {
    const html = await (await call(new Request("https://whimbrel.test/tos/"))).text();
    expect(html).toContain("Whimbrel Cloud");
    expect(html).toContain("cancels the subscription");
  });

  // /changelog/ is built from the repository's CHANGELOG.md, the plain-language notes, not
  // from PR titles; unreleased work and the unreleased iPhone app stay off it.
  it("builds the changelog page from CHANGELOG.md", async () => {
    const html = await (await call(new Request("https://whimbrel.test/changelog/"))).text();
    expect(html).toContain('<h2>Version 0.9.52</h2>');
    expect(html).toContain("Export everything writes your meetings with their transcripts");
    expect(html).toContain('<span class="tag">Windows</span>');
    expect(html).toContain("The app, its icon and its installer carry the new name.");
    expect(html).toContain("<code>apps/macos/scripts/install-launch-agent.sh /Applications/Whimbrel.app</code>");
    expect(html).not.toContain("Unreleased");
    expect(html).not.toContain(">iPhone<");
    // The private repository's "(#397)" references are dropped.
    expect(html).toContain("The Whimbrel icon and wordmark appear at the top of Today.</li>");
    // Releases older than CHANGELOG.md still come from the GitHub release notes.
    expect(html).toContain('<h2>Version 0.3.12</h2>');
  });

  // The trust surface (docs/superpowers/specs/2026-11-04-trust-surface-design.md): the
  // privacy page carries the "what leaves your computer" table the apps link to, and no
  // page claims "no telemetry" while the update check sends a weekly identifier.
  // X4 Task 13c: the Mac app's "library not found" notice links here. The steps must be the
  // safe ones: quit first, set the old -wal/-shm aside with the library, never delete.
  it("serves the library backup help page the app links to, with the safe steps", async () => {
    const res = await call(new Request("https://whimbrel.test/help/restore-library-backup/"));
    expect(res.status).toBe(200);
    const html = await res.text();
    expect(html).toContain("<h1>Restoring a library backup</h1>");
    expect(html).toContain("Show in Finder");
    expect(html).toContain("<code>core-memory.sqlite-wal</code>, <code>core-memory.sqlite-shm</code>");
    expect(html).toContain("Do not delete them yet.");
    expect(html).toContain("It cannot bring back a library whose file is gone");
    expect(html.indexOf("<strong>Quit Whimbrel</strong>")).toBeLessThan(html.indexOf("<strong>Move the current library"));
    expect(html.toLowerCase()).not.toMatch(/nothing leaves|never leaves|we never receive/);
  });

  it("lists what leaves the computer on the privacy page and nowhere claims no telemetry", async () => {
    const privacy = await (await call(new Request("https://whimbrel.test/privacy/"))).text();
    expect(privacy).toContain('<h2 id="leaves">What leaves your computer</h2>');
    expect(privacy).toContain("A random identifier that changes every week");
    expect(privacy).toContain("<td>When the app starts, then once a day.</td>");
    for (const path of ["/", "/open-source/", "/es/", "/es/open-source/", "/fr/", "/fr/open-source/", "/de/", "/de/open-source/"]) {
      const html = await (await call(new Request(`https://whimbrel.test${path}`))).text();
      expect(html, path).not.toMatch(/no telemetry|sin telemetría|sans télémétrie|ni télémétrie|has no analytics or telemetry|keine Telemetrie|ohne Telemetrie/);
      // The check runs at launch and daily; only its identifier is weekly.
      expect(html, path).not.toMatch(/weekly update check|comprobación semanal|mise à jour hebdomadaire|wöchentliche/);
    }
  });
});
