/** The December 2026 holiday banner: on each home page until the year is over, then gone without a deploy. */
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
      "/": "Happy holidays from Whimbrel",
      "/es/": "Felices fiestas de parte de Whimbrel",
      "/fr/": "Joyeuses Fêtes de la part de Whimbrel",
      "/de/": "Frohe Feiertage wünscht Whimbrel",
    };
    for (const [path, greeting] of Object.entries(greetings)) {
      if (!holidayBannerOn()) break;
      expect(await page(path), path).toContain(greeting);
    }
    for (const path of ["/pricing/", "/download/", "/es/pricing/"]) {
      expect(await page(path), path).not.toContain("data-holiday-banner");
    }
  });

  it("shows through 31 December in California and then removes itself", async () => {
    expect(holidayBannerOn(Date.parse("2026-12-31T23:59:00-08:00"))).toBe(true);
    expect(holidayBannerOn(Date.parse(HOLIDAY_BANNER_ENDS))).toBe(false);
    const html = '<main><aside class="holiday-banner" data-holiday-banner><p>Happy holidays</p></aside><section class="hero">Hi</section></main>';
    const out = await withoutHolidayBanner(new Response(html, { headers: { "content-type": "text/html; charset=utf-8" } })).text();
    expect(out).toBe('<main><section class="hero">Hi</section></main>');
  });
});
