/**
 * Takes the holiday banner (scripts/holiday-banner.mjs) out of every page once the year is over,
 * so it goes away without a deploy. Midnight Pacific, so it shows through 31 December everywhere
 * in the US mainland. Delete in the new year with the rest of the banner.
 */
export const HOLIDAY_BANNER_ENDS = "2027-01-01T08:00:00Z";

export function holidayBannerOn(now: number = Date.now()): boolean {
  return now < Date.parse(HOLIDAY_BANNER_ENDS);
}

export function withoutHolidayBanner(res: Response): Response {
  if (!(res.headers.get("content-type") ?? "").includes("text/html")) return res;
  return new HTMLRewriter().on("[data-holiday-banner]", { element: (el) => void el.remove() }).transform(res);
}
