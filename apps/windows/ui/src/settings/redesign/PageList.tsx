// The list of a section's other pages, under its first page (issue 1338): each page's name and what is on it.
import { t } from "../../l10n";
import { WSettingsPageList, type WAttentionTone } from "../../system";
import type { SettingsSectionId } from "../settingsSections";
import { sectionPages } from "./pages";
import { redesignSectionTitle } from "./sections";

/** A page's live state: its words, and a tone when it needs attention (then it shows as a status chip). */
export type PageLive = string | { text: string; tone?: WAttentionTone } | null | undefined;

/** `live` replaces a page's summary with its live state (a download, a model warning, the accounts connected), so a
 *  problem shows on the first page and is not hidden behind a click. */
/** `hidden` leaves out a page the section does not have right now (Sync & Devices: the phone beta, Backups). */
export function SectionPageList({
  section,
  onPage,
  live = {},
  hidden = [],
}: {
  section: SettingsSectionId;
  onPage: (id: string) => void;
  live?: Record<string, PageLive>;
  hidden?: readonly string[];
}) {
  const pages = sectionPages(section)
    .filter((p) => !hidden.includes(p.id))
    .map((p) => {
      const v = live[p.id];
      const text = typeof v === "string" ? v : v?.text;
      return text ? { id: p.id, title: p.title(), summary: text, tone: typeof v === "string" ? undefined : v?.tone } : { id: p.id, title: p.title(), summary: p.summary() };
    });
  return <WSettingsPageList label={t("More {section} settings", { section: redesignSectionTitle(section) })} pages={pages} onOpen={onPage} />;
}
