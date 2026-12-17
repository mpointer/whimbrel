import type { SettingsSectionId } from "../settingsSections";

/** What every redrawn section receives from the frame (the same hand-offs the old SettingsView gives its cards). */
export interface SectionProps {
  /** Opens another Settings section (for example "Set up an AI provider" opens AI). With an anchor (a search registry
   *  id), opens the page that draws that setting and brings it into view (issue 1338). */
  onSection: (id: SettingsSectionId, anchor?: string) => void;
  /** The retention notice on the main screen reads the saved period again. */
  onRetentionSaved: () => void;
  /** Routines live in the Automations tab on Windows. */
  onOpenAutomations: () => void;
  /** The open page of this section (pages.ts), or null for its first page (issue 1338). */
  page: string | null;
  /** Opens one of this section's pages, or goes back to the first page with null. */
  onPage: (id: string | null) => void;
}
