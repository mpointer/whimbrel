// Pages inside a Settings section (issue 1338): every search hit has one place to open, and what the spec never puts
// behind a click stays on the first page.
import { describe, expect, it } from "vitest";
import { SETTINGS_SEARCH_ENTRIES } from "../settingsSearch";
import { searchRedesign } from "./search";
import { SETTINGS_SECTIONS } from "../settingsSections";
import { pageFor, pageTitle, SECTION_PAGES, sectionPages } from "./pages";

const REGISTRY = new Set(SETTINGS_SEARCH_ENTRIES.map((e) => e.id));

describe("section pages", () => {
  it("put each search anchor on at most one page, only anchors of that section, and every page has a name and a line", () => {
    for (const section of SETTINGS_SECTIONS) {
      const pages = sectionPages(section);
      const anchors = pages.flatMap((p) => p.anchors);
      expect(new Set(anchors).size, section).toBe(anchors.length);
      for (const a of anchors) {
        expect(REGISTRY.has(a), a).toBe(true);
        expect(SETTINGS_SEARCH_ENTRIES.find((e) => e.id === a)?.section, a).toBe(section);
      }
      expect(new Set(pages.map((p) => p.id)).size).toBe(pages.length);
      for (const p of pages) {
        expect(REGISTRY.has(p.id), p.id).toBe(false);
        expect(p.title().length).toBeGreaterThan(0);
        expect(p.summary().length).toBeGreaterThan(0);
        expect(p.title() + p.summary()).not.toMatch(/[\u2013\u2014]/);
      }
    }
  });

  // The registry side only: Never captured has no anchor, and a card can move without its anchor moving.
  // MemorySection.test.tsx checks what the first page draws.
  it("map the recording notice, Memory, Keeping data, Storage and Local-only mode to first pages", () => {
    for (const [section, id] of [
      ["meetings", "meetings.recordingNotice"],
      ["capture", "capture.capture"],
      ["capture", "capture.retention"],
      ["capture", "capture.storage"],
      ["ai", "ai.localOnly"],
    ] as const) {
      expect(REGISTRY.has(id), id).toBe(true);
      expect(pageFor(section, id), id).toBeNull();
    }
  });

  it("split Memory & Privacy, Meetings, AI, Sync & Devices and Connectors, and no other section", () => {
    expect(Object.keys(SECTION_PAGES).sort()).toEqual(["ai", "capture", "connectors", "devices", "meetings"]);
  });

  it("find Backups by search, on its own page, as on the Mac", () => {
    expect(pageFor("devices", "devices.backups")).toBe("devices.page.backups");
    expect(searchRedesign("backups").map((e) => e.id)).toContain("devices.backups");
  });

  it("keep sync and the device list on the Sync & Devices first page", () => {
    for (const id of ["devices.sync", "devices.list"]) expect(pageFor("devices", id), id).toBeNull();
  });

  it("find the page for an anchor or a page id, and nothing for a first-page anchor or another section's page", () => {
    expect(pageFor("capture", "capture.hotkey")).toBe("capture.page.hotkey");
    expect(pageFor("capture", "capture.page.data")).toBe("capture.page.data");
    expect(pageFor("ai", "ai.keys")).toBe("ai.page.providers");
    expect(pageFor("meetings", "meetings.alerts")).toBe("meetings.page.alerts");
    expect(pageFor("capture", "capture.capture")).toBeNull();
    expect(pageFor("capture", "ai.page.tasks")).toBeNull();
    expect(pageFor("ai", null)).toBeNull();
    expect(pageTitle("ai", "ai.page.usage")).toBe("Usage and prompts");
    expect(pageTitle("ai", "meetings.page.alerts")).toBeNull();
  });
});
