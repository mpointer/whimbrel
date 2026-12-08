import { describe, expect, it } from "vitest";
import bar from "./ShellAskBar.tsx?raw";
import shell from "./RedesignedShell.tsx?raw";
import header from "./HeaderRow.tsx?raw";
import app from "../../App.tsx?raw";
import home from "../../today/redesign/HomeView.tsx?raw";
import todayView from "../../today/TodayView.tsx?raw";
import chatStart from "../../conversations/ChatStart.tsx?raw";
import type { TabId } from "../../tabs";
import { pinnedAsk } from "./askBarModel";

const list = { kind: "list" } as const;
const input = (over: Partial<Parameters<typeof pinnedAsk>[0]> = {}) => ({ tab: "today" as TabId, topic: null, conversation: list, liveShown: false, screenTitle: null, ...over });

describe("the one Ask bar, pinned at the foot of every main screen (P1)", () => {
  it("is drawn on every section but Settings, and asks about everything except on a topic page", () => {
    const all: TabId[] = ["today", "meetings", "library", "topics", "conversations", "automations", "integrations"];
    for (const tab of all) expect(pinnedAsk(input({ tab, topic: { id: 7, name: "Pricing" } }))?.topic ?? null).toEqual(tab === "topics" ? { id: 7, name: "Pricing" } : null);
    // The Topics list (no topic shown) asks about everything.
    expect(pinnedAsk(input({ tab: "topics" }))).toEqual({ topic: null });
  });

  it("is not drawn on Settings", () => {
    expect(pinnedAsk(input({ tab: "settings" }))).toBeNull();
  });

  it("steps aside where the screen has a composer of its own, so two never stack", () => {
    expect(pinnedAsk(input({ liveShown: true }))).toBeNull();
    expect(pinnedAsk(input({ tab: "meetings", screenTitle: "Pricing review" }))).toBeNull();
    expect(pinnedAsk(input({ tab: "conversations", conversation: { kind: "page", id: 3 } }))).toBeNull();
    expect(pinnedAsk(input({ tab: "conversations", conversation: { kind: "draft", key: 1, scope: { kind: "everything" }, name: null, question: null, shown: null, filter: null } }))).toBeNull();
    // The Conversations list is the one that uses the bar.
    expect(pinnedAsk(input({ tab: "conversations" }))).toEqual({ topic: null });
  });

  it("opens a new conversation, about the topic on its page and under the chips that are showing", () => {
    expect(bar).toContain("askTarget(tab, ask.topic?.id ?? null, filtered)");
    expect(bar).toContain("startConversation(target.scope, question,");
    expect(bar).toContain("(homeChips || header.findShown) && hasFilter(chips)");
  });

  it("takes Ctrl+K wherever it is drawn with a field, and the header keeps it where there is no bar", () => {
    expect(bar).toContain("window.addEventListener(ASK_BAR_FOCUS_EVENT");
    expect(bar).toContain("e.preventDefault()");
    expect(shell).toContain("window.dispatchEvent(new CustomEvent(ASK_BAR_FOCUS_EVENT, { cancelable: true }))) setFocusTick");
    expect(shell).toContain("{askBar ? <ShellAskBar");
  });

  it("is the shell's: Home, Today and the Conversations start have no Ask of their own", () => {
    expect(home).not.toContain("askBar");
    expect(todayView).not.toContain("AskBar");
    expect(chatStart).not.toContain("<form");
    expect(chatStart).not.toContain("<input");
  });

  it("leaves the header with search only: no Ask control, no Ctrl+Enter, no Ctrl+K keycap while the bar has it", () => {
    expect(header).not.toContain("onAltSubmit");
    expect(header).not.toContain("Ctrl+Enter");
    expect(header).not.toContain("onAsk");
    expect(header).toContain('hint={p.askBar ? undefined : "Ctrl+K"}');
    expect(shell).not.toContain("onAsk");
    expect(app).not.toContain("askFromHeader");
  });

  it("leads Home with Coming up and ends it with Recent, and keeps the capture note on an empty day", () => {
    expect(home.indexOf('t("Coming up")')).toBeGreaterThan(-1);
    expect(home.indexOf('t("Coming up")')).toBeLessThan(home.indexOf('t("Waiting for approval")'));
    expect(home.indexOf('t("Recent")')).toBeGreaterThan(home.indexOf('voiceText(voice, "recapHeader")'));
    expect(home).not.toContain("WEmptyState");
    expect(home).toMatch(/emptyDay = \([\s\S]*th-capture-note[\s\S]*\);/);
  });
});
