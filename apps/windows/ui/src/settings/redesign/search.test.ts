import { afterEach, describe, expect, it } from "vitest";
import catalogText from "../../l10n/Localizable.xcstrings?raw";
import { setLanguage } from "../../l10n";
import { SETTINGS_SEARCH_ENTRIES } from "../settingsSearch";
import { REDESIGN_SEARCH_ENTRIES, searchRedesign, searchTitle, translatedKeywords } from "./search";

// Issue 1055: Settings search in the app's language, with the English words still working.
const SHIPPED = ["de", "es", "fr", "fr-CA", "pt"];
const strings = (JSON.parse(catalogText) as { strings: Record<string, { localizations?: Record<string, unknown>; shouldTranslate?: boolean }> }).strings;
const ids = (query: string) => searchRedesign(query).map((e) => e.id);

afterEach(async () => {
  await setLanguage("en");
});

describe("the search catalog", () => {
  it("has every entry's keyword list, translated in each shipped language", () => {
    const missing = SETTINGS_SEARCH_ENTRIES.filter((e) => e.keywords.length > 0).flatMap((e) =>
      SHIPPED.filter((lang) => !strings[e.keywordsKey]?.localizations?.[lang]).map((lang) => `${e.id} [${lang}]`),
    );
    expect(missing).toEqual([]);
  });

  it("has every result title, translated or marked as a name", () => {
    const missing = REDESIGN_SEARCH_ENTRIES.filter((e) => {
      const entry = strings[e.title];
      if (!entry) return true;
      return entry.shouldTranslate !== false && SHIPPED.some((lang) => !entry.localizations?.[lang]);
    }).map((e) => e.title);
    expect(missing).toEqual([]);
  });
});

describe("search in English", () => {
  it("shows the English title and finds English keywords", () => {
    const hit = searchRedesign("dark mode")[0];
    expect(hit.id).toBe("general.appearance");
    expect(searchTitle(hit)).toBe("Appearance");
    expect(translatedKeywords(hit)).toEqual(hit.keywords.filter((k) => SETTINGS_SEARCH_ENTRIES.find((e) => e.id === hit.id)!.keywords.includes(k)));
  });
});

describe("search in German", () => {
  it("shows titles in German and finds a German title", async () => {
    await setLanguage("de");
    const title = searchTitle(REDESIGN_SEARCH_ENTRIES.find((e) => e.id === "general.appearance")!);
    expect(title).not.toBe("Appearance");
    expect(ids(title)).toContain("general.appearance");
  });

  it("finds a German keyword", async () => {
    await setLanguage("de");
    const entry = REDESIGN_SEARCH_ENTRIES.find((e) => e.id === "capture.delete")!;
    const german = translatedKeywords(entry);
    expect(german.length).toBeGreaterThan(0);
    expect(german).not.toEqual(SETTINGS_SEARCH_ENTRIES.find((e) => e.id === "capture.delete")!.keywords);
    expect(ids(german[0])).toContain("capture.delete");
  });

  it("still finds English titles and keywords", async () => {
    await setLanguage("de");
    expect(ids("Appearance")).toContain("general.appearance");
    expect(ids("dark mode")).toContain("general.appearance");
    expect(ids("wipe")).toContain("capture.delete");
  });
});

describe("search in Spanish", () => {
  it("finds a Spanish keyword without its accents", async () => {
    await setLanguage("es");
    const entry = REDESIGN_SEARCH_ENTRIES.find((e) => e.id === "ai.usage")!;
    const accented = translatedKeywords(entry).find((k) => k.normalize("NFD") !== k);
    expect(accented).toBeDefined();
    const plain = accented!.normalize("NFD").replace(/\p{M}/gu, "");
    expect(ids(plain)).toContain("ai.usage");
  });
});

describe("search coverage and short queries (issue 1055, part 2)", () => {
  it("finds rows inside a card through the card's entry", () => {
    expect(ids("conversations")).toContain("capture.retention");
    expect(ids("meetings and recordings")).toContain("capture.retention");
    expect(ids("monthly budget")).toContain("ai.keys");
    expect(ids("image search")).toContain("ai.keys");
    expect(ids("openrouter model")).toContain("ai.provider");
  });

  it("matches a short query only at the start of a word", async () => {
    const { matchStrength } = await import("./search");
    expect(matchStrength("Remember voices", "vo")).toBe(2);
    expect(matchStrength("Ollama", "ll")).toBe(1);
    expect(matchStrength("Ollama", "zz")).toBe(0);
    expect(ids("ll")).not.toContain("ai.ollama");
    expect(ids("oll")).toContain("ai.ollama");
  });

  it("puts matches at the start of a word before matches inside one", () => {
    // "API keys" has "key" as a word; "Hotkey panel" has it inside one.
    const found = ids("key");
    expect(found.indexOf("ai.keys")).toBeGreaterThanOrEqual(0);
    expect(found.indexOf("ai.keys")).toBeLessThan(found.indexOf("capture.hotkey"));
  });
});
