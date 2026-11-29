import { describe, expect, it } from "vitest";
import bar from "./TodayAskBar.tsx?raw";
import shell from "../../shell/redesign/RedesignedShell.tsx?raw";
import header from "../../shell/redesign/HeaderRow.tsx?raw";
import home from "./HomeView.tsx?raw";

describe("the Ask bar pinned at Today's foot (P1)", () => {
  it("opens a new conversation about everything, the one chat view", () => {
    expect(bar).toContain('startConversation({ kind: "everything" }, question, null, null, hasFilter(chips) ? chips : null)');
  });

  it("takes Ctrl+K on Today, and the header keeps it everywhere else", () => {
    expect(bar).toContain("window.addEventListener(TODAY_ASK_FOCUS_EVENT");
    expect(bar).toContain("e.preventDefault()");
    expect(shell).toContain("window.dispatchEvent(new CustomEvent(TODAY_ASK_FOCUS_EVENT, { cancelable: true }))) setFocusTick");
  });

  it("is the one Ask on Today: the header drops its Ctrl+K keycap and its Ask control there", () => {
    expect(shell).toContain('homeAsk={active === "today" && !liveShown && !screenTitle}');
    expect(header).toContain('hint={p.homeAsk ? undefined : "Ctrl+K"}');
    expect(header).toMatch(/p\.homeAsk \? undefined : \(/);
  });

  it("leads Home with Coming up and ends it with Recent, and keeps the capture note on an empty day", () => {
    expect(home.indexOf('t("Coming up")')).toBeGreaterThan(-1);
    expect(home.indexOf('t("Coming up")')).toBeLessThan(home.indexOf('t("Waiting for approval")'));
    expect(home.indexOf('t("Recent")')).toBeGreaterThan(home.indexOf('voiceText(voice, "recapHeader")'));
    expect(home).not.toContain("WEmptyState");
    expect(home).toMatch(/emptyDay = \([\s\S]*th-capture-note[\s\S]*\);/);
  });
});
