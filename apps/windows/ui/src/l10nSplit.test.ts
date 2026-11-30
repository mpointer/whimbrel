import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { splitCatalog } from "../l10nSplit";
import { currentLocale, loadLocale, setLanguage, subscribeLanguage, t, type Catalog } from "./l10n";

const CATALOG_PATH = new URL("./l10n/Localizable.xcstrings", import.meta.url);

describe("splitCatalog", () => {
  const text = readFileSync(CATALOG_PATH, "utf8");
  const slices = splitCatalog(text);
  const whole = JSON.parse(text) as Catalog;

  it("has a slice for each language in the catalog and none for others", () => {
    const langs = new Set<string>();
    for (const e of Object.values(whole.strings)) for (const l of Object.keys(e.localizations ?? {})) langs.add(l);
    expect(Object.keys(slices).sort()).toEqual([...langs].sort());
  });

  it("loses no localization and adds none", () => {
    for (const [key, entry] of Object.entries(whole.strings)) {
      for (const [lang, loc] of Object.entries(entry.localizations ?? {})) expect(slices[lang][key]).toEqual(loc);
    }
    const total = Object.values(whole.strings).reduce((n, e) => n + Object.keys(e.localizations ?? {}).length, 0);
    expect(Object.values(slices).reduce((n, s) => n + Object.keys(s).length, 0)).toBe(total);
  });

  it("is much smaller per language than the whole", () => {
    expect(JSON.stringify(slices.fr).length * 3).toBeLessThan(text.length);
  });
});

describe("loading a language", () => {
  const whole = JSON.parse(readFileSync(CATALOG_PATH, "utf8")) as Catalog;
  /** A key with a plain translation in every language asked for, and what each says. */
  const sample = (langs: string[]) => {
    const key = Object.keys(whole.strings).find((k) => langs.every((l) => whole.strings[k].localizations?.[l]?.stringUnit))!;
    return { key, text: Object.fromEntries(langs.map((l) => [l, whole.strings[key].localizations![l].stringUnit!.value])) };
  };

  it("English plurals are there with nothing loaded, in any entry point", () => {
    expect(t("{count} meetings", { count: 1 })).toBe("1 meeting");
  });

  it("shows the language only once it is loaded, and switching back works", async () => {
    const { key, text } = sample(["fr"]);
    const seen: string[] = [];
    const unsub = subscribeLanguage(() => seen.push(currentLocale()));
    expect(t(key)).toBe(key);
    await setLanguage("fr");
    expect(seen).toEqual(["fr"]);
    expect(t(key)).toBe(text.fr);
    await setLanguage("en");
    expect(seen).toEqual(["fr", "en"]);
    expect(t(key)).toBe(key);
    unsub();
  });

  it("a later request supersedes an earlier one still loading", async () => {
    const { key, text } = sample(["de", "es"]);
    const a = setLanguage("de");
    const b = setLanguage("es");
    await Promise.all([a, b]);
    expect(currentLocale()).toBe("es");
    expect(t(key)).toBe(text.es);
    await setLanguage("en");
  });

  it("a regional language falls back to its base language's strings", async () => {
    const { key, text } = sample(["fr"]);
    await setLanguage("fr-FR");
    expect(t(key)).toBe(text.fr);
    await setLanguage("en");
  });

  it("an unknown language shows English and does not fail", async () => {
    await expect(loadLocale("xx-YY")).resolves.toBeUndefined();
    await setLanguage("xx-YY");
    expect(t("{count} meetings", { count: 2 })).toBe("2 meetings");
    await setLanguage("en");
  });
});
