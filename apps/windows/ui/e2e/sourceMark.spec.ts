import { expect, test } from "@playwright/test";
import { installBridge } from "./fakeBridge";

// An answer's numbered source marks (`button.w-mark`) sit inside its sentences. The logo of the small windows is an
// `svg.w-mark`, and its `display: block` once reached the marks too and put every number on a line of its own. The answer is
// put into the running app, so every stylesheet that would reach a real one reaches it.
test("a source number stays on the line of its sentence", async ({ page }) => {
  await installBridge(page, { skins: [], skinId: null, paletteId: null, mode: "light", lang: "en-US" });
  await page.goto("/");
  await page.locator(".today").first().waitFor();
  await page.evaluate(() => {
    document.querySelector("main")!.insertAdjacentHTML(
      "afterbegin",
      `<div class="markdown th-find-text-answer"><p><span id="before">Sent.</span> <button type="button" class="w-mark" id="mark">1</button> <span id="after">Due.</span></p></div>`,
    );
  });
  const box = async (id: string) => (await page.locator(id).boundingBox())!;
  const [before, mark, after] = [await box("#before"), await box("#mark"), await box("#after")];
  expect(mark.x).toBeGreaterThanOrEqual(before.x + before.width);
  expect(after.x).toBeGreaterThanOrEqual(mark.x + mark.width);
  expect(Math.abs(after.y - before.y)).toBeLessThan(1);
});
