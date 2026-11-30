// The loaded part of the string catalog. No React in this file, so tests can load English before they
// replace React's hooks. l10nSplit.ts builds the per-locale modules behind LOADERS (one per language,
// each its own chunk), so a window loads only the languages it shows.
import { LOADERS } from "virtual:l10n/index";
// English is small and the fallback for everything, so it is always there, in every entry point.
import english from "virtual:l10n/en";

interface StringUnit {
  stringUnit?: { value: string };
}

export interface Localization extends StringUnit {
  variations?: { plural?: Record<string, StringUnit> };
}

export interface Catalog {
  strings: Record<string, { localizations?: Record<string, Localization> }>;
}

/** The base language of a tag: `fr-CA` → `fr`. */
export function base(lang: string): string {
  return lang.split("-")[0];
}

/** The localizations loaded so far, merged across languages. Starts empty: until a language loads, t()
 *  shows the English source key. */
export const LOADED: Catalog = { strings: {} };
const loading = new Map<string, Promise<void>>();

function merge(lang: string, slice: Record<string, unknown>): void {
  for (const [key, localization] of Object.entries(slice)) {
    const entry = (LOADED.strings[key] ??= {});
    (entry.localizations ??= {})[lang] = localization as Localization;
  }
}
merge("en", english);

function loadOne(lang: string): Promise<void> {
  const loader = LOADERS[lang];
  if (!loader) return Promise.resolve();
  let p = loading.get(lang);
  if (!p) {
    p = loader().then(
      (m) => merge(lang, m.default),
      () => {
        // A chunk that fails to load leaves that language on its fallbacks; a later call may retry.
        loading.delete(lang);
      },
    );
    loading.set(lang, p);
  }
  return p;
}

/** Loads what showing `lang` needs: the language and its base language (English is always there). */
export function loadLocale(lang: string): Promise<void> {
  return Promise.all([...new Set([lang, base(lang)])].map(loadOne)).then(() => {});
}
