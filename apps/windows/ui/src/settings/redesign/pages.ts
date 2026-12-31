// The pages inside a Settings section (issue 1338), as on the Mac: a section opens on its first page, which keeps the
// privacy cards (the recording notice and consent reminder, Memory, Never captured, retention, Local-only mode, sync), and
// lists its other pages under them. Each page names the search anchors drawn on it, so a search hit opens the right
// page. An anchor that is on no page is on the first page.
import { t } from "../../l10n";
import type { SettingsSectionId } from "../settingsSections";

export interface SettingsPage {
  id: string;
  title: () => string;
  /** One line saying what is on the page, shown under its name in the list. */
  summary: () => string;
  /** The search anchors (element ids) drawn on this page. */
  anchors: readonly string[];
}

export const SECTION_PAGES: Partial<Record<SettingsSectionId, readonly SettingsPage[]>> = {
  capture: [
    {
      id: "capture.page.data",
      title: () => t("Your data"),
      summary: () => t("What is kept, export and delete, and library encryption"),
      anchors: ["capture.obsidian", "capture.localOnly", "capture.delete", "capture.encryption", "capture.foreignFiles"],
    },
    {
      id: "capture.page.hotkey",
      title: () => t("Hotkey panel"),
      summary: () => t("The keyboard shortcut that opens the panel"),
      anchors: ["capture.hotkey"],
    },
  ],
  meetings: [
    {
      id: "meetings.page.recording",
      // Not "Recording": the catalog already has that word for a recording in progress.
      title: () => t("Calls and recording"),
      summary: () => t("Noticing calls, auto-start, the live transcript, the still-recording check and slides"),
      anchors: ["meetings.meetings"],
    },
    {
      id: "meetings.page.alerts",
      title: () => t("Alerts and voices"),
      summary: () => t("Question alerts, remembered voices and the Meeting Prep brief"),
      anchors: ["meetings.alerts"],
    },
    {
      id: "meetings.page.transcription",
      title: () => t("Transcription"),
      summary: () => t("The transcription model and telling speakers apart"),
      anchors: ["meetings.models"],
    },
  ],
  ai: [
    {
      id: "ai.page.providers",
      title: () => t("Providers"),
      summary: () => t("Whimbrel AI, your own API keys, Ollama and a custom server"),
      anchors: ["ai.whimbrelAI", "ai.keys", "ai.ollama", "ai.customServer"],
    },
    {
      id: "ai.page.tasks",
      title: () => t("Tasks"),
      summary: () => t("Which model does what, small tasks, reply priorities and semantic search"),
      anchors: ["ai.provider", "ai.typesafe", "ai.semanticSearch"],
    },
    {
      id: "ai.page.usage",
      title: () => t("Usage and prompts"),
      summary: () => t("Model usage, limits and your instructions"),
      anchors: ["ai.usage", "ai.instructions"],
    },
  ],
  // Sync & Devices keeps sync, the devices and a connected phone on its first page. The phone has a page only while it
  // shows the beta card, and Backups only while there is a backups card; the section hides the others (issue 1338).
  devices: [
    {
      id: "devices.page.phone",
      title: () => t("Whimbrel on your phone"),
      summary: () => t("The iPhone and Android apps, in beta"),
      anchors: ["devices.phone"],
    },
    {
      id: "devices.page.backups",
      title: () => t("Backups"),
      // Listed with the card's own status line in place of this, so a backup that needs attention says so up front.
      summary: () => t("Backups of this computer's library, and restoring them"),
      anchors: ["devices.backups"],
    },
    {
      id: "devices.page.friend",
      title: () => t("Tell a friend"),
      summary: () => t("A message with a link to Whimbrel, for you to copy"),
      anchors: ["devices.tellAFriend"],
    },
  ],
  // Connectors: one page per service, then the AI assistants. Each service's row says its state once read: not
  // connected, who needs reconnecting, or the connected addresses. Advanced (your own Google project) is on Gmail's page.
  connectors: [
    {
      id: "connectors.page.calendar",
      title: () => t("Google Calendar"),
      summary: () => t("A connected Google Calendar lets Whimbrel offer to record a meeting just before it starts."),
      anchors: ["connectors.accounts"],
    },
    {
      id: "connectors.page.gmail",
      // A product name, the same in every language (the Gmail card's own title is not translated either).
      title: () => "Gmail",
      summary: () => t("Gmail accounts, and your own Google Cloud project under Advanced"),
      anchors: ["connectors.gmail", "connectors.ownClient"],
    },
    {
      id: "connectors.page.mcp",
      title: () => t("AI assistants (MCP)"),
      summary: () => t("Local AI assistants that read your Whimbrel data with a token you can revoke"),
      anchors: ["connectors.mcp"],
    },
  ],
};

/** The pages after a section's first page, or none for a section that is one page. */
export function sectionPages(section: SettingsSectionId): readonly SettingsPage[] {
  return SECTION_PAGES[section] ?? [];
}

/** The page that shows `target` (a page id or an anchor drawn on it), or null for the first page. */
export function pageFor(section: SettingsSectionId, target: string | null | undefined): string | null {
  if (!target) return null;
  for (const page of sectionPages(section)) if (page.id === target || page.anchors.includes(target)) return page.id;
  return null;
}

/** An open page's name, or null when `page` is not one of the section's pages. */
export function pageTitle(section: SettingsSectionId, page: string | null): string | null {
  return sectionPages(section).find((p) => p.id === page)?.title() ?? null;
}
