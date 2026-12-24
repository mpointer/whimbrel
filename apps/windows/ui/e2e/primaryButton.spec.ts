import { expect, test } from "@playwright/test";
import { parseColor, ratio } from "./contrast";
import { installBridge } from "./fakeBridge";

// A primary button (`.mode.mode--active`) outside the Thread containers must keep its own text color (#1415): system.css's
// `.w-sys :where(button, input) { color: inherit }` once won over it and drew the page's ink on the accent fill. The
// buttons are put into the running app, so every stylesheet that would reach a real one reaches these.

for (const scheme of ["light", "dark"] as const)
  test(`a primary button is readable, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await installBridge(page, { skins: [], skinId: null, paletteId: null, mode: scheme, lang: "en-US" });
    await page.goto("/");
    await page.locator(".today").first().waitFor();
    await page.evaluate(() => {
      document.querySelector("main")!.insertAdjacentHTML("afterbegin", `<div class="card confirm"><button id="primary" class="mode mode--active">Forget it</button></div>`);
    });
    const button = page.locator("#primary");
    for (const state of ["at rest", "under the pointer"]) {
      if (state === "under the pointer") await button.hover();
      const { color, background } = await button.evaluate((el) => {
        const s = getComputedStyle(el);
        return { color: s.color, background: s.backgroundColor };
      });
      expect(ratio(parseColor(color)!.rgb, parseColor(background)!.rgb), `${state}: ${color} on ${background}`).toBeGreaterThanOrEqual(4.5);
    }
  });
