// The parts for pages inside a Settings section (issue 1338): the list of pages, the Back link and its key.
import { describe, expect, it, vi } from "vitest";
import { isSettingsBackKey, settingsPageRowId, WSettingsBackLink, WSettingsPageList } from ".";
import { Tree, text } from "../testkit/tree";

vi.mock("react", async (actual) => (await import("../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>()));
vi.stubGlobal("document", { activeElement: null, getElementById: () => null });

const pages = [
  { id: "x.page.a", title: "Your data", summary: "Export and delete" },
  { id: "x.page.b", title: "Hotkey panel", summary: "The shortcut" },
];

describe("the list of a section's pages", () => {
  it("is a labelled nav with one button per page, naming the page and what is on it, and opens it", () => {
    const onOpen = vi.fn();
    const tree = new Tree(() => <WSettingsPageList label="More Memory settings" pages={pages} onOpen={onOpen} />).render();
    const nav = tree.one((n) => n.tag === "nav", "nav");
    expect(nav.props["aria-label"]).toBe("More Memory settings");
    const buttons = tree.all((n) => n.tag === "button");
    expect(buttons).toHaveLength(2);
    expect(text(buttons[0])).toContain("Your data");
    expect(text(buttons[0])).toContain("Export and delete");
    // Each row carries the id Back uses to put focus on it again.
    expect(tree.all((n) => n.props.id === settingsPageRowId("x.page.b"))).toHaveLength(1);
    (buttons[1].props.onClick as () => void)();
    expect(onOpen).toHaveBeenCalledWith("x.page.b");
  });

  it("shows a live state that needs attention as a status chip, and a plain summary as plain words", () => {
    const tree = new Tree(() => (
      <WSettingsPageList
        label="More Meetings settings"
        pages={[
          { id: "x.page.a", title: "Transcription", summary: "Download failed", tone: "problem" },
          { id: "x.page.b", title: "Voices", summary: "Remembered voices" },
        ]}
        onOpen={() => {}}
      />
    )).render();
    const chips = tree.all((n) => typeof n.props.className === "string" && n.props.className.startsWith("w-status "));
    expect(chips).toHaveLength(1);
    expect(chips[0].props.className).toBe("w-status w-status-problem");
    expect(text(chips[0])).toContain("Download failed");
    const buttons = tree.all((n) => n.tag === "button");
    expect(text(buttons[1])).toContain("Remembered voices");
  });

  it("draws nothing when the section has no other pages", () => {
    const tree = new Tree(() => <WSettingsPageList label="More" pages={[]} onOpen={() => {}} />).render();
    expect(tree.all((n) => n.tag === "nav")).toHaveLength(0);
  });
});

describe("Back", () => {
  it("is a button that names where it goes and its shortcut, and goes back", () => {
    const onBack = vi.fn();
    const tree = new Tree(() => <WSettingsBackLink sectionTitle="Meetings" onBack={onBack} />).render();
    const b = tree.one((n) => n.tag === "button", "Back");
    expect(b.props["aria-label"]).toBe("Back to Meetings");
    expect(b.props["aria-keyshortcuts"]).toBe("Alt+ArrowLeft");
    expect(text(b)).toContain("Meetings");
    (b.props.onClick as () => void)();
    expect(onBack).toHaveBeenCalled();
  });

  it("answers Alt+Left only, not Left alone or with another modifier", () => {
    const k = (over: Partial<{ key: string; altKey: boolean; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }>) => ({ key: "ArrowLeft", altKey: false, ctrlKey: false, metaKey: false, shiftKey: false, ...over });
    expect(isSettingsBackKey(k({ altKey: true }))).toBe(true);
    expect(isSettingsBackKey(k({}))).toBe(false);
    expect(isSettingsBackKey(k({ altKey: true, shiftKey: true }))).toBe(false);
    expect(isSettingsBackKey(k({ altKey: true, ctrlKey: true }))).toBe(false);
    expect(isSettingsBackKey(k({ altKey: true, key: "ArrowRight" }))).toBe(false);
  });
});
