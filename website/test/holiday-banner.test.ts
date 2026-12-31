/** The New Year 2027 banner: on each home page through 3 January, then gone without a deploy. */
import { describe, expect, it } from "vitest";
import { createExecutionContext, env, waitOnExecutionContext } from "cloudflare:test";
import { handle, type Env } from "../src/app";
import { HOLIDAY_BANNER_ENDS, holidayBannerOn, withoutHolidayBanner } from "../src/holiday";

async function page(path: string): Promise<string> {
  const ctx = createExecutionContext();
  const e: Env = { ASSETS: env.ASSETS, DB: env.DB, UPDATES_URL: "https://updates.whimbrelapp.com" };
  const res = await handle(new Request(`https://whimbrel.test${path}`), e, ctx, (async () => new Response("no", { status: 404 })) as typeof fetch);
  await waitOnExecutionContext(ctx);
  return res.text();
}

describe("holiday banner", () => {
  it("greets on every home page and nowhere else", async () => {
    const greetings: Record<string, string> = {
      "/": "Happy New Year from Whimbrel",
      "/es/": "Feliz Año Nuevo de parte de Whimbrel",
      "/fr/": "Bonne année de la part de Whimbrel",
      "/de/": "Ein frohes neues Jahr wünscht Whimbrel",
    };
    for (const [path, greeting] of Object.entries(greetings)) {
      if (!holidayBannerOn()) break;
      expect(await page(path), path).toContain(greeting);
    }
    for (const path of ["/pricing/", "/download/", "/es/pricing/"]) {
      expect(await page(path), path).not.toContain("data-holiday-banner");
    }
  });

  it("shows through 3 January Eastern and then removes itself", async () => {
    expect(holidayBannerOn(Date.parse("2027-01-03T23:59:00-05:00"))).toBe(true);
    expect(holidayBannerOn(Date.parse(HOLIDAY_BANNER_ENDS))).toBe(false);
    const html = '<main><aside class="holiday-banner" data-holiday-banner><p>Happy holidays</p></aside><section class="hero">Hi</section></main>';
    const out = await withoutHolidayBanner(new Response(html, { headers: { "content-type": "text/html; charset=utf-8" } })).text();
    expect(out).toBe('<main><section class="hero">Hi</section></main>');
  });
});
