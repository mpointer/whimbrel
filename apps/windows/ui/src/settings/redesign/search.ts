// Settings search for the redesigned tab: the reorganisation's registry and matching (settingsSearch.ts), with the
// words the redesign changed. "capture" still finds the Memory & Privacy section, and "memory" finds it too.
import { t } from "../../l10n";
import { fold, SETTINGS_SEARCH_ENTRIES, type SettingsSearchEntry } from "../settingsSearch";
import { currentWorkWord } from "../../useWorkWord";
import { searchWords, type WorkWord } from "../../workWord";
import { redesignSectionTitle } from "./sections";

const RENAMED: Record<string, { title: string; add: string[] }> = {
  "capture.capture": { title: "Memory", add: ["activity capture", "memory", "pause", "screen captures"] },
  "capture.encryption": { title: "Library encryption", add: ["database encryption", "your library"] },
  "capture.retention": { title: "Keeping data", add: ["keep forever"] },
};

/** The registry the redesigned tab searches: same ids (they are the rows' anchors), new titles where a name changed,
 *  and every Memory & Privacy entry also answers to "capture" and "memory". */
export const REDESIGN_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = SETTINGS_SEARCH_ENTRIES.map((entry) => {
  const renamed = RENAMED[entry.id];
  const extra = entry.section === "capture" ? ["capture", "memory"] : [];
  const keywords = [...entry.keywords, ...(renamed?.add ?? []), ...extra];
  return { ...entry, title: renamed?.title ?? entry.title, keywords: [...new Set(keywords)] };
});

/** A result's title in the app's language (the English title is its key). */
export const searchTitle = (entry: SettingsSearchEntry): string => t(entry.title);

/** The entry's keywords in the app's language: its one catalog entry, split at the commas. In English (or with no
 *  translation yet) that is the English list again. */
export function translatedKeywords(entry: SettingsSearchEntry): string[] {
  if (!entry.keywordsKey) return [];
  return t(entry.keywordsKey)
    .split(",")
    .map((k) => k.trim())
    .filter((k) => k.length > 0);
}

/** How `q` (already folded) sits in `text`: 2 at the start of a word, 1 only inside a word, 0 not at all. */
export function matchStrength(text: string, q: string): 0 | 1 | 2 {
  const t = fold(text);
  let found: 0 | 1 = 0;
  for (let i = t.indexOf(q); i >= 0; i = t.indexOf(q, i + 1)) {
    if (i === 0 || !/[\p{L}\p{N}]/u.test(t[i - 1])) return 2;
    found = 1;
  }
  return found;
}

/** Queries this short match only at the start of a word, so "ai" finds "AI providers" and not "maintain" (issue 1055). */
const SHORT_QUERY = 3;

/** Title matches first (the English title or its translation), then keyword matches (English or translated) or the
 *  section's title. Within each, matches at the start of a word come before matches inside one. Case and accent
 *  insensitive; never a regular expression. English words keep working in every language. */
export function searchRedesign(query: string, word: WorkWord = currentWorkWord()): SettingsSearchEntry[] {
  const q = fold(query.trim());
  if (!q) return [];
  const least = q.length < SHORT_QUERY ? 2 : 1;
  const best = (texts: string[]) => Math.max(0, ...texts.map((s) => matchStrength(s, q)));
  const tiers: SettingsSearchEntry[][] = [[], [], [], []];
  for (const entry of REDESIGN_SEARCH_ENTRIES) {
    const title = best([entry.title, searchTitle(entry)]);
    if (title >= least) {
      tiers[title === 2 ? 0 : 1].push(entry);
      continue;
    }
    // Topics is also found by the word the person chose for the work they track.
    const chosen = entry.id === "topics.topics" ? searchWords(word) : [];
    const other = best([...entry.keywords, ...chosen, ...translatedKeywords(entry), redesignSectionTitle(entry.section)]);
    if (other >= least) tiers[other === 2 ? 2 : 3].push(entry);
  }
  return tiers.flat();
}
