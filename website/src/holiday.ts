/**
 * Takes the New Year banner (scripts/holiday-banner.mjs) out of every page when 4 January
 * starts (midnight Eastern; Mike, 2026-12-28), so it goes away without a deploy.
 * Delete after that with the rest of the banner.
 */
export const HOLIDAY_BANNER_ENDS = "2027-01-04T05:00:00Z";

export function holidayBannerOn(now: number = Date.now()): boolean {
  return now < Date.parse(HOLIDAY_BANNER_ENDS);
}

export function withoutHolidayBanner(res: Response): Response {
  if (!(res.headers.get("content-type") ?? "").includes("text/html")) return res;
  return new HTMLRewriter().on("[data-holiday-banner]", { element: (el) => void el.remove() }).transform(res);
}
