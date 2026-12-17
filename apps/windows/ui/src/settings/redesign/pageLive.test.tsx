// Live states on the rows of a section's pages: words always, a tone only when something needs attention.
import { describe, expect, it, vi } from "vitest";
import { Tree, text } from "../../testkit/tree";
import { SectionPageList } from "./PageList";
import meetings from "./sections/MeetingsSection.tsx?raw";
import ai from "./sections/AiSection.tsx?raw";
import connectors from "./sections/ConnectorsSection.tsx?raw";
import devices from "./sections/DevicesSection.tsx?raw";
import settingsCss from "../../system/settings.css?raw";

vi.mock("react", async (actual) => (await import("../../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>()));
vi.stubGlobal("document", { activeElement: null, getElementById: () => null });

const chips = (tree: Tree) => tree.all((n) => typeof n.props.className === "string" && n.props.className.startsWith("w-status "));

describe("a section's page rows", () => {
  it("give a chip that wraps room above and below its words, and card corners", () => {
    const rule = settingsCss.slice(settingsCss.indexOf(".w-spages .w-setting-desc .w-status {"));
    expect(rule.slice(0, rule.indexOf("}"))).toMatch(/padding-block: var\(--w-space-xxs\);\s*border-radius: var\(--w-radius-card\);/);
  });

  it("show a live state with a tone as a status chip, and keep the page's own summary otherwise", () => {
    const tree = new Tree(() => (
      <SectionPageList section="meetings" onPage={() => {}} live={{ "meetings.page.transcription": { text: "Download needed", tone: "warning" } }} />
    )).render();
    const c = chips(tree);
    expect(c).toHaveLength(1);
    expect(c[0].props.className).toBe("w-status w-status-warning");
    expect(text(c[0])).toContain("Download needed");
  });

  it("show a plain live state as plain words, with no chip", () => {
    const tree = new Tree(() => <SectionPageList section="connectors" onPage={() => {}} live={{ "connectors.page.gmail": "me@example.com" }} />).render();
    expect(chips(tree)).toHaveLength(0);
    expect(text(tree.one((n) => n.tag === "nav", "nav"))).toContain("me@example.com");
  });

  it("mark only the states that need attention", () => {
    expect(meetings).toContain('{ text: t("Download needed"), tone: "warning" as const }');
    expect(meetings).toContain('{ text: t("Download failed"), tone: "problem" as const }');
    expect(ai).toContain('{ text: ollamaWarningLine(settings.ollamaWarning), tone: "warning" }');
    expect(ai).toContain('{ text: modelWarningLine(w), tone: "warning" }');
    expect(connectors).toContain('emails.length > 0 && reconnect.length > 0 ? { text, tone: "warning" } : text');
    expect(connectors).toContain('v.status === "failed" ? { text: serverLine(v), tone: "problem" } : serverLine(v)');
    expect(devices).toContain('c.tone === "warning" || c.tone === "problem" ? c.tone : undefined');
    expect(devices).toContain('setBackups({ text: message(e), tone: "problem" })');
  });
});
