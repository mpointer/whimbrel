// The top-level tabs — docs/12 §6: same names and order as the Mac's WhimbrelShellView
// (Topics after Library, topics piece 2). Settings is a tab here, not a separate window (Windows convention).

import { t } from "./l10n";

export type TabId = "today" | "meetings" | "notes" | "library" | "topics" | "conversations" | "automations" | "integrations" | "settings";

export interface Tab {
  id: TabId;
  label: string;
  /** Set while the tab's content belongs to a later milestone. */
  comingIn?: string;
}

/** The tabs with their labels in the current language; called at render, so a language change shows. Their Ctrl+1 to Ctrl+8 follow
 *  this order (shell/redesign/shortcuts.ts). `notes`: whether notes are on (notes/notes.ts); they sit after Meetings and take Ctrl+9. */
export function tabs(notes = false): readonly Tab[] {
  return [
    { id: "today", label: t("Today") },
    { id: "meetings", label: t("Meetings") },
    ...(notes ? [{ id: "notes" as const, label: t("Notes") }] : []),
    { id: "library", label: t("Library") },
    { id: "topics", label: t("Topics") },
    { id: "conversations", label: t("Conversations") },
    { id: "automations", label: t("Automations") },
    // P2: Integrations, after Automations, as on the Mac.
    { id: "integrations", label: t("Integrations") },
    { id: "settings", label: t("Settings") },
  ];
}

export const DEFAULT_TAB: TabId = "today";

/** The tab to draw for `active`: the default tab when `active` is not in the list. The Mac's `WhimbrelTab.shown`. */
export function shownTab(list: readonly Tab[], active: TabId): Tab {
  return list.find((each) => each.id === active) ?? list.find((each) => each.id === DEFAULT_TAB) ?? list[0];
}
