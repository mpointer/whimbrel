import { describe, expect, it } from "vitest";
import { createExecutionContext, env, waitOnExecutionContext } from "cloudflare:test";
import { handle, type Env } from "../src/app";

async function get(url: string, method = "GET") {
  const ctx = createExecutionContext();
  const res = await handle(new Request(url, { method, redirect: "manual" }), { ASSETS: env.ASSETS, DB: env.DB, UPDATES_URL: "https://updates.test" } as Env, ctx);
  await waitOnExecutionContext(ctx);
  return res;
}

// The asset store answers /pricing, /pricing.html and /pricing/index.html with a 307 (temporary)
// to /pricing/. Search engines keep the old address for a temporary redirect, and Bing then
// reports the page as "not indexed: redirect", so the Worker makes these permanent.
describe("page address redirects", () => {
  it.each(["/pricing", "/pricing.html", "/pricing/index.html", "/compare/granola-alternative"])("301s %s to the trailing-slash page", async (path) => {
    const res = await get(`https://whimbrelapp.com${path}`);
    expect(res.status).toBe(301);
    const want = path.replace(/(\/index)?\.html$/, "") + "/";
    expect(new URL(res.headers.get("location")!, "https://whimbrelapp.com").pathname).toBe(want);
  });

  it("keeps the query string", async () => {
    const res = await get("https://whimbrelapp.com/pricing?utm_source=x");
    expect(res.status).toBe(301);
    expect(new URL(res.headers.get("location")!, "https://whimbrelapp.com").search).toBe("?utm_source=x");
  });

  it("serves the trailing-slash page itself, and still 404s an unknown one", async () => {
    expect((await get("https://whimbrelapp.com/pricing/")).status).toBe(200);
    expect((await get("https://whimbrelapp.com/no-such-page")).status).toBe(404);
  });
});
