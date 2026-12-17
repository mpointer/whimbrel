import { useEffect, useState } from "react";
import { calendarAccounts, gmailAccounts, mcpServerState } from "../../../api";
import { t } from "../../../l10n";
import { serverLine } from "../../mcpModel";
import { type PageLive, SectionPageList } from "../PageList";
import type { SectionProps } from "../types";
import { AccountsCard } from "./connectors/AccountsCard";
import { GmailAccountsCard } from "./connectors/GmailAccountsCard";
import { McpCards } from "./connectors/McpCards";
import { OwnClientDisclosure } from "./connectors/OwnClientDisclosure";

/** Connectors. The first page lists one page per service, each saying its state, then the AI assistants (MCP): Google
 *  Calendar, Gmail with your own Google Cloud project under Advanced, and AI assistants (issue 1338). Same commands as
 *  the old cards. */
export function ConnectorsSection({ page, onPage }: SectionProps) {
  switch (page) {
    case "connectors.page.calendar":
      return <AccountsCard />;
    case "connectors.page.gmail":
      return (
        <>
          <GmailAccountsCard />
          <OwnClientDisclosure />
        </>
      );
    case "connectors.page.mcp":
      return <McpCards />;
    default:
      return <ConnectorsPageList onPage={onPage} />;
  }
}

/** Not connected, who needs reconnecting, or else every connected address: the Mac's rule for a service's row. */
export function connectorSummary(emails: readonly string[], reconnect: readonly string[]): string {
  if (emails.length === 0) return t("Not connected.");
  if (reconnect.length > 0) return t("Reconnect needed: {accounts}", { accounts: reconnect.join(", ") });
  return emails.join(", ");
}

/** The row's live state: the summary, marked as needing attention while an account needs reconnecting. */
export function connectorLive(emails: readonly string[], reconnect: readonly string[]): PageLive {
  const text = connectorSummary(emails, reconnect);
  return emails.length > 0 && reconnect.length > 0 ? { text, tone: "warning" } : text;
}

/** The page list, each row read with its card's own command when the first page opens. Until a read comes
 *  back (or if it fails), the row says what the page is for. */
function ConnectorsPageList({ onPage }: { onPage: (id: string) => void }) {
  const [calendar, setCalendar] = useState<PageLive>(null);
  const [gmail, setGmail] = useState<PageLive>(null);
  const [mcp, setMcp] = useState<PageLive>(null);
  useEffect(() => {
    let alive = true;
    calendarAccounts().then(
      (a) => alive && setCalendar(connectorLive(a.emails, a.signInExpired)),
      () => {},
    );
    gmailAccounts().then(
      (g) =>
        alive &&
        setGmail(
          connectorLive(
            g.accounts.map((a) => a.email),
            g.accounts.filter((a) => a.needsReconnect).map((a) => a.email),
          ),
        ),
      () => {},
    );
    // Whether assistants can reach Whimbrel at all, in the card's own words (running, not running, or why it failed).
    mcpServerState().then(
      (v) => alive && setMcp(v.status === "failed" ? { text: serverLine(v), tone: "problem" } : serverLine(v)),
      () => {},
    );
    return () => {
      alive = false;
    };
  }, []);
  return (
    <SectionPageList
      section="connectors"
      onPage={onPage}
      live={{ "connectors.page.calendar": calendar, "connectors.page.gmail": gmail, "connectors.page.mcp": mcp }}
    />
  );
}
