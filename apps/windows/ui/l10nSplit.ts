// Splits the single string catalog (src/l10n/Localizable.xcstrings, the file translate.py and the Rust
// side read) into one module per locale at build time, so a WebView2 window loads only the languages
// it shows instead of all of them (about 2.3 MB of JSON, parsed in every window).
//
//   virtual:l10n/index    { LOADERS: { de: () => import("virtual:l10n/de"), ... } } (every language but English)
//   virtual:l10n/<lang>   default export: { [englishKey]: localization } for that language only
//
// Each per-locale module is its own chunk, so the bundler code-splits them and a window fetches a
// chunk only when its language is asked for. English (the fallback, with the plural forms; about 10 KB)
// is imported statically by l10nData.ts instead, so t() is right in every entry point at once.

import { readFileSync } from "node:fs";
import type { Plugin } from "vite";

export type Slice = Record<string, unknown>;

/** One slice per language: the entries of `catalog` that have a localization for it. Keys are the
 *  English source strings; a key with no entry for a language is simply absent from its slice. */
export function splitCatalog(catalogText: string): Record<string, Slice> {
  const catalog = JSON.parse(catalogText) as { strings: Record<string, { localizations?: Record<string, unknown> }> };
  const slices: Record<string, Slice> = {};
  for (const [key, entry] of Object.entries(catalog.strings)) {
    for (const [lang, localization] of Object.entries(entry.localizations ?? {})) {
      (slices[lang] ??= {})[key] = localization;
    }
  }
  return slices;
}

const PREFIX = "virtual:l10n/";

export function l10nSplit(catalogPath: string): Plugin {
  let slices: Record<string, Slice> | null = null;
  const load = () => (slices ??= splitCatalog(readFileSync(catalogPath, "utf8")));
  return {
    name: "l10n-split",
    resolveId(id) {
      return id.startsWith(PREFIX) ? "\0" + id : null;
    },
    load(id) {
      if (!id.startsWith("\0" + PREFIX)) return null;
      this.addWatchFile(catalogPath);
      const name = id.slice(("\0" + PREFIX).length);
      const all = load();
      if (name === "index") {
        const loaders = Object.keys(all)
          .filter((lang) => lang !== "en")
          .map((lang) => `${JSON.stringify(lang)}: () => import(${JSON.stringify(PREFIX + lang)}),`)
          .join("\n  ");
        return `export const LOADERS = {\n  ${loaders}\n};\n`;
      }
      return `export default ${JSON.stringify(all[name] ?? {})};\n`;
    },
    handleHotUpdate({ file, server }) {
      if (file === catalogPath) {
        slices = null;
        server.ws.send({ type: "full-reload" });
      }
    },
  };
}
