// The Integrations tab (P2 item 7, the Mac's IntegrationsAdapter): every integration with its state, built from the connectors this PC
// has. Pure, so the states, the chips and the search are tested without the shell.
import type { CalendarAccounts, GmailAccounts, McpServerView, VaultView } from "../generated/types";
import { t } from "../l10n";
import { gmailPermissions } from "../settings/gmailModel";
import type { WIconName } from "../system";

export type IntegrationState =
  | { kind: "connected"; detail: string | null }
  /** A switch that is on (the MCP server, the Obsidian export): nothing is signed in, so it is not called Connected. */
  | { kind: "on" }
  | { kind: "needsAttention"; why: string }
  | { kind: "available" }
  | { kind: "comingSoon" }
  | { kind: "unavailable"; why: string }
  /** Its state hasn't been read yet: no Connect, so a connected account never offers a second sign-in. */
  | { kind: "checking" }
  /** Reading its state failed: Try again, rather than a Connect that may be wrong. */
  | { kind: "unknown" };

export interface Integration {
  id: string;
  name: string;
  detail: string;
  icon: WIconName;
  state: IntegrationState;
  /** "Connect" for a sign-in, "Set up" for something set in Settings. */
  connectLabel: string;
  /** Under the button: what the sign-in will ask for (the Connectors card's own note). Never hidden when there is one. */
  note?: string;
}

export type IntegrationFilter = "all" | "connected" | "available" | "comingSoon";
export const FILTERS: readonly IntegrationFilter[] = ["all", "connected", "available", "comingSoon"];

export function filterLabel(f: IntegrationFilter): string {
  switch (f) {
    case "all":
      return t("All");
    case "connected":
      return t("Connected");
    case "available":
      return t("Available");
    case "comingSoon":
      return t("Coming soon");
  }
}

export interface IntegrationsInput {
  calendar: CalendarAccounts | null;
  gmail: GmailAccounts | null;
  mcp: McpServerView | null;
  vault: VaultView | null;
  /** Gmail and Calendar use the person's own Google Cloud project (Advanced): the permission note says so. */
  ownClient: boolean;
  /** The reads that failed. A null source not listed here is still loading. */
  failed?: readonly IntegrationSource[];
}

export type IntegrationSource = "calendar" | "gmail" | "mcp" | "vault";

/** Checking or unknown while [source] has no answer, else null: the state comes from what was read. */
function pending(input: IntegrationsInput, source: IntegrationSource): IntegrationState | null {
  if (input.failed?.includes(source)) return input[source] == null ? { kind: "unknown" } : null;
  return input[source] == null ? { kind: "checking" } : null;
}

const accountsLine = (emails: readonly string[]) => (emails.length === 1 ? emails[0] : t("{count} accounts", { count: emails.length }));

/** An account-based integration: Connected (one address, or "2 accounts"), Sign in again, Connect, or not here at all (`blocked`). */
function accountState(emails: readonly string[], reconnect: boolean, blocked: string | null | undefined): IntegrationState {
  if (emails.length === 0) return blocked ? { kind: "unavailable", why: blocked } : { kind: "available" };
  if (reconnect) return { kind: "needsAttention", why: t("Sign in again") };
  return { kind: "connected", detail: accountsLine(emails) };
}

export function integrations(input: IntegrationsInput): Integration[] {
  const connect = t("Connect");
  const setUp = t("Set up");
  const gmailEmails = input.gmail?.accounts.map((a) => a.email) ?? [];
  const gmailReconnect = input.gmail?.accounts.some((a) => a.needsReconnect || a.signInExpired) ?? false;
  const calEmails = input.calendar?.emails ?? [];
  const calReconnect = (input.calendar?.signInExpired.length ?? 0) > 0;
  return [
    (() => {
      const state = pending(input, "gmail") ?? accountState(gmailEmails, gmailReconnect, input.gmail?.blocked);
      // The same permission note the Connectors card shows under its Connect, beside this Connect too.
      const note = state.kind === "available" ? gmailPermissions(input.ownClient) : undefined;
      return { id: "gmail", name: t("Gmail"), detail: t("Sends the emails your routines draft, such as the end-of-day recap."), icon: "mail" as const, state, connectLabel: connect, note };
    })(),
    { id: "googleCalendar", name: t("Google Calendar"), detail: t("Your meetings on Today, and briefs before them."), icon: "calendar", state: pending(input, "calendar") ?? accountState(calEmails, calReconnect, input.calendar?.blocked), connectLabel: connect },
    { id: "outlook", name: t("Outlook 365"), detail: t("Your Microsoft calendar and mail."), icon: "mail", state: { kind: "comingSoon" }, connectLabel: connect }, // Owner decision: Coming soon on Windows.
    { id: "mcp", name: t("AI apps (MCP)"), detail: t("Let Claude and other AI apps ask your work memory, with the access you choose."), icon: "apps", state: pending(input, "mcp") ?? (input.mcp?.enabled ? { kind: "on" } : { kind: "available" }), connectLabel: setUp },
    { id: "obsidian", name: t("Obsidian"), detail: t("Writes your meeting notes into a folder in your vault."), icon: "document", state: pending(input, "vault") ?? (input.vault?.enabled ? { kind: "on" } : { kind: "available" }), connectLabel: setUp },
    // Owner decision: these four, and Outlook above, show as Coming soon, with no date.
    { id: "slack", name: t("Slack"), detail: "", icon: "chat", state: { kind: "comingSoon" }, connectLabel: connect },
    { id: "notion", name: t("Notion"), detail: "", icon: "document", state: { kind: "comingSoon" }, connectLabel: connect },
    { id: "zoom", name: t("Zoom"), detail: "", icon: "meetings", state: { kind: "comingSoon" }, connectLabel: connect },
    { id: "teams", name: t("Microsoft Teams"), detail: "", icon: "people", state: { kind: "comingSoon" }, connectLabel: connect },
  ];
}

export const isConnected = (i: Integration) => i.state.kind === "connected" || i.state.kind === "needsAttention" || i.state.kind === "on";

/** What a chip and a search show, in order. Search reads the name and the line under it, ignoring case. */
export function shown(list: readonly Integration[], filter: IntegrationFilter, query: string): Integration[] {
  const words = query.trim().toLocaleLowerCase();
  return list.filter((i) => {
    const kept =
      filter === "all" ? true : filter === "connected" ? isConnected(i) : filter === "available" ? i.state.kind === "available" : i.state.kind === "comingSoon";
    if (!kept) return false;
    return words === "" || i.name.toLocaleLowerCase().includes(words) || i.detail.toLocaleLowerCase().includes(words);
  });
}
