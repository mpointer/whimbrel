import { describe, expect, it } from "vitest";
import type { CalendarAccounts, GmailAccounts } from "../generated/types";
import { integrations, isConnected, shown } from "./integrationsModel";

const gmail = (emails: string[], over: Partial<GmailAccounts["accounts"][number]> = {}, blocked: string | null = null) =>
  ({ accounts: emails.map((email) => ({ email, needsReconnect: false, signInExpired: false, sendOnly: false, ...over })), blocked }) as unknown as GmailAccounts;
const calendar = (emails: string[], expired: string[] = []) => ({ emails, signInExpired: expired, accessIssues: [], blocked: null }) as unknown as CalendarAccounts;
const base = { calendar: null, gmail: null, mcp: null, vault: null, ownClient: false };
const state = (input: Parameters<typeof integrations>[0], id: string) => integrations(input).find((i) => i.id === id)?.state;

describe("Integrations (P2 item 7)", () => {
  it("shows Google's permission note beside Gmail's Connect, as the Connectors card does", () => {
    const tile = integrations({ ...base, gmail: gmail([]) }).find((i) => i.id === "gmail");
    expect(tile?.note).toMatch(/^Google will ask to let Whimbrel send email/);
    expect(integrations({ ...base, gmail: gmail([], {}, null), ownClient: true }).find((i) => i.id === "gmail")?.note).toMatch(/read and send email/);
    expect(integrations({ ...base, gmail: gmail(["a@example.test"]) }).find((i) => i.id === "gmail")?.note).toBeUndefined();
  });

  it("shows Gmail as Connected when an account is there, with the address or the count", () => {
    expect(state({ ...base, gmail: gmail(["a@example.test"]) }, "gmail")).toEqual({ kind: "connected", detail: "a@example.test" });
    expect(state({ ...base, gmail: gmail(["a@example.test", "b@example.test"]) }, "gmail")).toEqual({ kind: "connected", detail: "2 accounts" });
    expect(state({ ...base, gmail: gmail(["a@example.test"], { needsReconnect: true }) }, "gmail")).toEqual({ kind: "needsAttention", why: "Sign in again" });
    expect(state({ ...base, gmail: gmail([]) }, "gmail")).toEqual({ kind: "available" });
  });

  it("says why Gmail cannot be connected in a build that blocks it, and that Outlook is coming to Windows", () => {
    expect(state({ ...base, gmail: gmail([], {}, "Gmail is not set up in this build.") }, "gmail")).toEqual({ kind: "unavailable", why: "Gmail is not set up in this build." });
    expect(state(base, "outlook")).toEqual({ kind: "comingSoon" });
  });

  it("reads Google Calendar, MCP and Obsidian from their own state", () => {
    expect(state({ ...base, calendar: calendar(["a@example.test"], ["a@example.test"]) }, "googleCalendar")?.kind).toBe("needsAttention");
    expect(state({ ...base, mcp: { enabled: true } as never }, "mcp")).toEqual({ kind: "on" });
    expect(state({ ...base, vault: { enabled: false } as never }, "obsidian")).toEqual({ kind: "available" });
  });

  it("never offers Connect before a read answers, or after it fails", () => {
    const loading = { calendar: null, gmail: null, mcp: null, vault: null, ownClient: false, failed: [] };
    for (const id of ["gmail", "googleCalendar", "mcp", "obsidian"]) expect(state(loading, id)).toEqual({ kind: "checking" });
    expect(integrations(loading).find((i) => i.id === "gmail")?.note).toBeUndefined();
    const failed = { ...loading, failed: ["gmail", "calendar", "mcp", "vault"] as const };
    for (const id of ["gmail", "googleCalendar", "mcp", "obsidian"]) expect(state(failed, id)).toEqual({ kind: "unknown" });
    // A refresh that fails keeps the last answer it had.
    expect(state({ ...failed, gmail: gmail(["a@example.test"]) }, "gmail")).toEqual({ kind: "connected", detail: "a@example.test" });
    expect(shown(integrations(loading), "available", "").map((i) => i.id)).toEqual([]);
    expect(shown(integrations(failed), "connected", "").map((i) => i.id)).toEqual([]);
  });

  it("shows exactly the five chosen as Coming soon, and filters and searches", () => {
    const list = integrations({ ...base, gmail: gmail(["a@example.test"]) });
    expect(shown(list, "comingSoon", "").map((i) => i.id)).toEqual(["outlook", "slack", "notion", "zoom", "teams"]);
    expect(shown(list, "connected", "").every(isConnected)).toBe(true);
    expect(shown(list, "all", "CALENDAR").map((i) => i.id)).toEqual(["googleCalendar", "outlook"]);
    expect(shown(list, "connected", "slack")).toEqual([]);
  });
});
