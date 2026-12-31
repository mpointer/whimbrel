import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { BUILT_IN, installBridge } from "./fakeBridge";

// Home's Clients tab (issue 1403) in the built app, on core's made-up file: today is Wednesday, January 13, 2027.

const NOW = new Date(2027, 0, 13, 12).getTime();
const read = JSON.parse(readFileSync(new URL("../src/generated/clientThreads.json", import.meta.url), "utf-8"));
const detail = JSON.parse(readFileSync(new URL("../src/generated/clientThreadDetail.json", import.meta.url), "utf-8"));

async function open(page: Page, on: boolean, skinId: string | null = null, mode: "light" | "dark" = "light", stepFails = false) {
  await page.clock.setFixedTime(NOW);
  const skins = BUILT_IN;
  await installBridge(page, { skins, skinId, paletteId: null, mode, lang: "en-US", now: NOW });
  await page.addInitScript(
    ({ on, read, detail, stepFails }) => {
      const tauri = (window as unknown as { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> } }).__TAURI_INTERNALS__;
      const before = tauri.invoke;
      const calls: string[] = [];
      (window as unknown as { __calls: string[] }).__calls = calls;
      const steps: unknown[] = [];
      (window as unknown as { __steps: unknown[] }).__steps = steps;
      // What the store would hold after a step is checked off.
      let done = false;
      // The shell's events, so a test can send one.
      const callbacks: ((event: unknown) => void)[] = [];
      const heard: [string, number][] = [];
      Object.assign(tauri, { transformCallback: (cb: (event: unknown) => void) => callbacks.push(cb) - 1 });
      Object.assign(window, { __emit: (name: string, payload: unknown) => heard.filter(([n]) => n === name).forEach(([, id]) => callbacks[id]({ event: name, id, payload })) });
      tauri.invoke = async (cmd, args) => {
        calls.push(cmd);
        if (cmd === "plugin:event|listen") {
          const { event, handler } = args as { event: string; handler: number };
          heard.push([event, handler]);
          return handler;
        }
        const flags = window as unknown as { __dropAcme?: boolean; __lookupFails?: boolean; __unchecked?: boolean; __notes?: boolean; __noteGone?: boolean };
        if (cmd === "notes_enabled") return flags.__notes === true;
        if (cmd === "note_list")
          return flags.__noteGone ? [] : [{ id: "note-1", title: "Renewal terms", preview: "", createdMs: 1, editedMs: 1, topicKeys: ["acme"] }];
        if (cmd === "note_get") return { status: "ok", note: { id: "note-1", body: "Renewal terms", createdMs: 1, editedMs: 1 } };
        if (cmd === "client_threads_enabled") return on;
        if ((window as unknown as { __firstUse?: boolean }).__firstUse) {
          const w = window as unknown as { __named?: boolean };
          if (cmd === "accept_topic_suggestion") w.__named = true;
          if (cmd === "client_threads") return w.__named ? read : { namedTopics: 0, rows: [] };
          if (cmd === "topic_suggestions") return [{ topicId: 1, name: "Harbor renewal", itemCount: 4 }, { topicId: 2, name: "Office move", itemCount: 2 }];
          if (cmd === "dismiss_topic_suggestion") return null;
          if (cmd === "hotkey_status") return { error: null, registered: true, shortcut: "Control+Alt+Space" };
          if (cmd === "work_word_get") return { word: "", one: "", many: "" };
        }
        // Acme is the client of the design review only.
        if (cmd === "topic_lookup" && flags.__lookupFails) throw { kind: "store", message: "no" };
        if (cmd === "topic_lookup")
          return (args as { items: { kind: string; id: string | number }[] }).items.map((i) => (i.id === "e3" ? { topicId: 1, key: "acme", name: "Acme Co" } : null));
        const step = done ? { ...read.rows[0], status: "on_track", overdue: 0, youOwe: 1 } : read.rows[0];
        const mark = { kind: "note", title: "Renewal terms", day: "2027-01-12", atUnixMs: 1, count: 1, noteId: "note-1", open: null, tone: null };
        const acme = flags.__notes && !flags.__noteGone ? { ...step, marks: [...step.marks, mark] } : step;
        if (cmd === "client_threads") return { ...read, rows: [...(flags.__dropAcme ? [] : [{ ...acme }]), ...read.rows.slice(1)] };
        if (cmd === "client_thread_detail" && flags.__unchecked) {
          const confirmed = steps.length > 0;
          return { ...detail, row: acme, youOwe: [{ ...detail.youOwe[0], dueState: confirmed ? detail.youOwe[0].dueState : "check" }, ...detail.youOwe.slice(1)] };
        }
        if (cmd === "client_thread_detail") return { ...detail, row: acme, youOwe: done ? detail.youOwe.slice(1) : detail.youOwe };
        if (cmd === "topic_step_action") {
          steps.push(args);
          if (stepFails) throw { kind: "store", message: "no" };
          done = (args as { action: { action: string } }).action.action === "done";
          return true;
        }
        return before(cmd, args);
      };
    },
    { on, read, detail, stepFails },
  );
  await page.goto("/");
  await page.locator(".today").first().waitFor();
}
const calls = (page: Page) => page.evaluate(() => (window as unknown as { __calls: string[] }).__calls);
const row = (page: Page, name: string) => page.getByRole("button", { name: new RegExp(`^${name}\\. `) });

test("with the switch off Home has no tabs and reads no threads", async ({ page }) => {
  await open(page, false);
  await expect(page.getByRole("tab")).toHaveCount(0);
  await expect(page.locator(".th-timeline")).toBeVisible();
  expect(await calls(page)).not.toContain("client_threads");
});

test("opens on Clients, keeps the tab, and shows the Thread list only on Today", async ({ page }) => {
  await open(page, true);
  await expect(page.getByRole("tab", { name: "Clients" })).toHaveAttribute("aria-selected", "true");
  await expect(row(page, "Acme Co")).toBeVisible();
  await expect(page.locator(".w-thread")).toHaveCount(0);
  await page.getByRole("tab", { name: "Clients" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "Today" })).toBeFocused();
  await expect(page.locator(".th-timeline")).toBeVisible();
  await expect(page.locator(".w-thread")).toBeVisible();
  await page.reload();
  await expect(page.getByRole("tab", { name: "Today" })).toHaveAttribute("aria-selected", "true");
});

test("keyboard only: Enter opens a row, arrows move between marks, Escape returns", async ({ page }) => {
  await open(page, true);
  const acme = row(page, "Acme Co");
  await acme.focus();
  await page.keyboard.press("Enter");
  await expect(acme).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("ArrowRight");
  await expect(page.locator(".th-mark:focus")).toHaveAccessibleName(/^Meeting: Weekly call/);
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowLeft");
  await expect(page.locator(".th-mark:focus")).toHaveAccessibleName(/^Meeting: Weekly call/);
  await page.keyboard.press("Escape");
  await expect(acme).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(acme).toHaveAttribute("aria-expanded", "false");
});

test("one click opens a row, a double click leaves it open, and a mark keeps its own click", async ({ page }) => {
  await open(page, true);
  const acme = row(page, "Acme Co");
  const lane = page.locator(".th-client").first().locator(".th-lane");
  await lane.click({ position: { x: 4, y: 4 } });
  await expect(acme).toHaveAttribute("aria-expanded", "true");
  await lane.click({ position: { x: 4, y: 4 } });
  await expect(acme).toHaveAttribute("aria-expanded", "false");
  await page.locator(".th-client").first().getByRole("button", { name: /^Due: Send/ }).click({ force: true });
  await expect(acme).toHaveAttribute("aria-expanded", "false");
  await lane.dblclick({ position: { x: 4, y: 4 } });
  await expect(acme).toHaveAttribute("aria-expanded", "true");
  await expect.poll(() => calls(page)).toContain("plugin:event|emit");
});

test("pins a row from its menu", async ({ page }) => {
  await open(page, true);
  const name = read.rows[2].topic.name;
  await row(page, name).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Pin to top" }).click();
  await expect(page.locator(".th-client-title").first()).toHaveText(name);
});

test("pins with the keyboard, and Escape closes the menu", async ({ page }) => {
  await open(page, true);
  const name = read.rows[2].topic.name;
  await row(page, name).focus();
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menuitem", { name: "Pin to top" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menuitem")).toHaveCount(0);
  await expect(row(page, name)).toBeFocused();
  await page.keyboard.press("Shift+F10");
  await page.keyboard.press("Enter");
  await expect(page.locator(".th-client-title").first()).toHaveText(name);
});

test("marks that share a day are 24 px apart", async ({ page }) => {
  await open(page, true);
  for (const width of [1280, 1000]) {
    await page.setViewportSize({ width, height: 800 });
    await expect(page.locator(".th-client").first().locator(".th-mark:visible").first()).toBeVisible();
    const boxes = await Promise.all((await page.locator(".th-client").first().locator(".th-mark:visible").all()).map((m) => m.boundingBox()));
    const centres = boxes.map((b) => b!.x + b!.width / 2).sort((a, b) => a - b);
    for (let i = 1; i < centres.length; i++) expect(centres[i] - centres[i - 1], `at ${width}`).toBeGreaterThanOrEqual(23.5);
  }
});

test("a narrow window keeps the last contact, today and the next date, with targets of 24 px", async ({ page }) => {
  await open(page, true);
  const marks = page.locator(".th-client").first().locator(".th-mark:visible");
  await expect(marks.first()).toBeVisible();
  const wide = await marks.count();
  await page.setViewportSize({ width: 640, height: 800 });
  await expect.poll(() => marks.count()).toBeLessThan(wide);
  await expect(marks.first()).toBeVisible();
  for (const box of await Promise.all((await marks.all()).map((m) => m.boundingBox()))) {
    expect(box!.width).toBeGreaterThanOrEqual(24);
    expect(box!.height).toBeGreaterThanOrEqual(24);
  }
});

for (const skin of BUILT_IN)
  for (const mode of ["light", "dark"] as const)
    test(`fits the ${skin.skin.id} skin, ${mode}`, async ({ page }) => {
      await open(page, true, skin.skin.id, mode);
      await expect(row(page, "Acme Co")).toBeVisible();
      const overflow = await page.locator(".th-home").evaluate((el) => el.scrollWidth - el.clientWidth);
      expect(overflow).toBeLessThanOrEqual(1);
    });

test("High Contrast keeps the words and shapes", async ({ page }) => {
  await page.emulateMedia({ forcedColors: "active" });
  await open(page, true);
  await expect(page.locator(".th-client-status").first()).toHaveText(/overdue/);
  await expect(page.locator(".th-mark svg").first()).toBeVisible();
  const fill = (name: string) => page.getByRole("tab", { name }).evaluate((el) => getComputedStyle(el).backgroundColor);
  expect(await fill("Clients")).not.toBe(await fill("Today"));
  await page.screenshot({ path: "e2e/.generated/threads-high-contrast.png" });
});

test("right to left mirrors the time direction", async ({ page }) => {
  await open(page, true);
  await page.evaluate(() => (document.documentElement.dir = "rtl"));
  const marks = page.locator(".th-client").first().locator(".th-mark");
  const [first, last] = await Promise.all([marks.first().boundingBox(), marks.last().boundingBox()]);
  expect(first!.x).toBeGreaterThan(last!.x);
});

const steps = (page: Page) => page.evaluate(() => (window as unknown as { __steps: { key: string; action: { action: string } }[] }).__steps);

test("checking an item off changes the row's word and count", async ({ page }) => {
  await open(page, true);
  await row(page, "Acme Co").click();
  await expect(page.getByRole("heading", { name: "You owe" })).toBeVisible();
  await page.getByRole("button", { name: `Done, ${detail.youOwe[0].text}` }).click();
  await expect(page.locator(".th-client-status").first()).toHaveText("On track");
  await expect(page.locator(".th-client").first()).toHaveAttribute("data-status", "on_track");
  await expect(page.locator(".th-client-name").first()).toHaveAttribute("aria-label", /You owe 1,/);
  // The item left: focus is on the next one, not on the page.
  await expect(page.locator(".th-item-actions button:focus")).toHaveCount(1);
  await expect(page.getByText(detail.youOwe[0].text)).toHaveCount(0);
  expect(await steps(page)).toEqual([{ key: detail.youOwe[0].key, action: { action: "done" } }]);
});

test("a failed action says so and changes nothing", async ({ page }) => {
  await open(page, true, null, "light", true);
  await row(page, "Acme Co").click();
  await page.getByRole("button", { name: `Done, ${detail.youOwe[0].text}` }).click();
  await expect(page.getByText("Could not update that step.")).toBeVisible();
  await expect(page.locator(".th-client-status").first()).toHaveText("1 overdue");
  await expect(page.getByText(detail.youOwe[0].text)).toBeVisible();
});

test("dismiss asks for a reason, date changes are written, and Escape backs out one step at a time", async ({ page }) => {
  await open(page, true);
  const acme = row(page, "Acme Co");
  await acme.click();
  const text = detail.youOwe[0].text;
  await page.getByRole("button", { name: `Dismiss, ${text}` }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: `Dismiss, ${text}` })).toBeFocused();
  await expect(acme).toHaveAttribute("aria-expanded", "true");
  await page.getByRole("button", { name: `Change date, ${text}` }).click();
  await page.getByRole("button", { name: "No date" }).click();
  await page.getByRole("button", { name: `Dismiss, ${text}` }).click();
  await page.getByRole("button", { name: "Not a task" }).click();
  expect((await steps(page)).map((s) => s.action)).toEqual([
    { action: "edit", text, dueDate: null },
    { action: "dismiss", reason: "not_task" },
  ]);
  await page.getByRole("button", { name: "Open page" }).focus();
  await page.keyboard.press("Escape");
  await expect(acme).toHaveAttribute("aria-expanded", "false");
  await expect(acme).toBeFocused();
});

test("shows only one client on both tabs until the chip is chosen", async ({ page }) => {
  await open(page, true);
  await row(page, "Acme Co").click();
  await page.getByRole("button", { name: "Show only this client" }).click();
  await expect(page.locator(".th-client")).toHaveCount(1);
  const chip = page.getByRole("button", { name: "Only Acme Co. Show everyone" });
  await expect(chip).toBeFocused();
  await page.getByRole("tab", { name: "Today" }).click();
  await expect(chip).toBeVisible();
  const line = page.locator(".th-timeline");
  await expect(line.getByText("Design review")).toBeVisible();
  await expect(line.getByText("Board prep")).toHaveCount(0);
  await chip.press("Enter");
  await expect(page.getByRole("tab", { name: "Today" })).toBeFocused();
  await expect(line.getByText("Board prep")).toBeVisible();
  await expect(line.getByText("Design review")).toBeVisible();
  await page.getByRole("tab", { name: "Clients" }).click();
  await expect(page.locator(".th-client")).toHaveCount(read.rows.length);
});

const flag = (page: Page, name: string) => page.evaluate((n) => ((window as unknown as Record<string, boolean>)[n] = true), name);

async function showOnlyAcme(page: Page) {
  await row(page, "Acme Co").click();
  await page.getByRole("button", { name: "Show only this client" }).click();
}

test("a client that leaves the list takes its filter with it", async ({ page }) => {
  await open(page, true);
  await showOnlyAcme(page);
  await expect(page.locator(".th-client")).toHaveCount(1);
  await flag(page, "__dropAcme");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByRole("button", { name: "Only Acme Co. Show everyone" })).toHaveCount(0);
  await expect(page.locator(".th-client")).toHaveCount(read.rows.length - 1);
  await expect(page.getByRole("tab", { name: "Clients" })).toBeFocused();
});

test("a lookup that fails clears the filter instead of showing an empty day", async ({ page }) => {
  await open(page, true);
  await flag(page, "__lookupFails");
  await showOnlyAcme(page);
  await expect(page.getByRole("button", { name: "Only Acme Co. Show everyone" })).toHaveCount(0);
  await page.getByRole("tab", { name: "Today" }).click();
  await expect(page.locator(".th-timeline").getByText("Board prep")).toBeVisible();
});

test("Confirm keeps focus on the same item", async ({ page }) => {
  await open(page, true);
  await flag(page, "__unchecked");
  await row(page, "Acme Co").click();
  const text = detail.youOwe[0].text;
  await page.getByRole("button", { name: `Confirm, ${text}` }).press("Enter");
  await expect(page.getByRole("button", { name: `Confirm, ${text}` })).toHaveCount(0);
  await expect(page.getByRole("button", { name: `Change date, ${text}` })).toBeFocused();
});

test("after Confirm, a later reload leaves focus where the person put it", async ({ page }) => {
  await open(page, true);
  await flag(page, "__unchecked");
  await row(page, "Acme Co").click();
  const text = detail.youOwe[0].text;
  await page.getByRole("button", { name: `Confirm, ${text}` }).press("Enter");
  await expect(page.getByRole("button", { name: `Change date, ${text}` })).toBeFocused();
  await page.getByRole("heading", { name: "You owe" }).click();
  const reads = async () => (await calls(page)).filter((c) => c === "client_thread_detail").length;
  const before = await reads();
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(reads).toBeGreaterThan(before);
  await page.waitForTimeout(200);
  expect(await page.evaluate(() => document.activeElement === document.body)).toBe(true);
});

async function withNotes(page: Page) {
  await page.addInitScript(() => ((window as unknown as { __notes: boolean }).__notes = true));
  await open(page, true);
}
const noteMark = (page: Page) => page.getByRole("button", { name: /^Note: Renewal terms,/ });

test("a note mark, New note and a recent note open the Notes page", async ({ page }) => {
  for (const choose of [() => noteMark(page), () => page.getByRole("button", { name: "New note" }), () => page.locator(".th-recent-notes li button")]) {
    await withNotes(page);
    await choose().click();
    await expect(page.locator(".notes")).toBeVisible();
  }
  expect(await calls(page)).toContain("note_get");
});

test("a note that is gone leaves the list and the lane at the next read", async ({ page }) => {
  await withNotes(page);
  await expect(noteMark(page)).toBeVisible();
  await flag(page, "__noteGone");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(noteMark(page)).toHaveCount(0);
  await expect(page.locator(".th-recent-notes")).toHaveCount(0);
});

test("with notes off there is no button, list or note mark", async ({ page }) => {
  await open(page, true);
  await expect(row(page, "Acme Co")).toBeVisible();
  await expect(page.getByRole("button", { name: "New note" })).toHaveCount(0);
  await expect(page.locator(".th-recent-notes, .th-mark[data-kind='note']")).toHaveCount(0);
  await expect(page.locator(".th-key")).not.toContainText("Note");
  expect(await calls(page)).not.toContain("note_list");
});

test("a sync round's notes-changed refreshes Home", async ({ page }) => {
  await withNotes(page);
  await expect(noteMark(page)).toBeVisible();
  await flag(page, "__noteGone");
  await page.evaluate(() => (window as unknown as { __emit: (n: string, p: unknown) => void }).__emit("notes-changed", ["note-1"]));
  await expect(noteMark(page)).toHaveCount(0);
  await expect(page.locator(".th-recent-notes")).toHaveCount(0);
});

test("a closed list stays closed after a reload and keeps its counts", async ({ page }) => {
  await open(page, true);
  const head = page.locator("#th-clients-head").getByRole("button");
  await head.click();
  await expect(head).toHaveAttribute("aria-expanded", "false");
  await expect(row(page, "Acme Co")).toBeHidden();
  await expect(page.locator("#th-clients-head .th-overdue")).toBeVisible();
  await page.reload();
  await expect(head).toHaveAttribute("aria-expanded", "false");
  await head.click();
  await expect(row(page, "Acme Co")).toBeVisible();
});

test("first use asks for the word, and Not this keeps the keyboard in the list", async ({ page }) => {
  await page.addInitScript(() => Object.assign(window, { __firstUse: true }));
  await open(page, true);
  await expect(page.getByText("What do you call the work you track?")).toBeVisible();
  await expect(page.getByText("Ask about any window with Ctrl+Alt+Space.")).toBeVisible();
  await page.getByRole("button", { name: "Not this: Harbor renewal" }).click();
  await expect(page.getByText("Harbor renewal")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Suggested" })).toBeFocused();
  await page.getByRole("button", { name: "Not this: Office move" }).click();
  await expect(page.getByRole("heading", { name: "Suggested" })).toHaveCount(0);
  await expect(page.getByText("Name what you work on and it shows here.")).toBeFocused();
});

test("naming the first topic brings the list and takes the keyboard to its heading", async ({ page }) => {
  await page.addInitScript(() => Object.assign(window, { __firstUse: true }));
  await open(page, true);
  await page.getByRole("button", { name: "Name it: Harbor renewal" }).click();
  await expect(row(page, "Acme Co")).toBeVisible();
  await expect(page.locator("#th-clients-head").getByRole("button")).toBeFocused();
});

test("Help opens with the keyboard, and Escape closes it and goes back to its button", async ({ page }) => {
  await open(page, true);
  const help = page.getByRole("button", { name: "Help" });
  await help.press("Enter");
  await expect(page.getByRole("menuitem", { name: "Send Feedback…" })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("menuitem", { name: "Join the Whimbrel Discord…" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(help).toBeFocused();
});
