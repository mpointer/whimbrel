// First use on the Clients tab, and Help in the sidebar (issue 1403), with every command stubbed.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { Tree, type TNode } from "../../testkit/tree";

vi.mock("react", async (actual) => ({
  ...(await import("../../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>()),
  useContext: (c: { _currentValue: unknown }) => c._currentValue,
}));
vi.stubGlobal("window", { addEventListener: () => {}, removeEventListener: () => {} });
const api = vi.hoisted(() => ({
  topicSuggestions: vi.fn(),
  acceptTopicSuggestion: vi.fn(),
  dismissTopicSuggestion: vi.fn(),
  hotkeyStatus: vi.fn(),
  workWordGet: vi.fn(),
  clientThreadsEnabled: vi.fn(),
  sendFeedback: vi.fn(),
  openExternal: vi.fn(),
}));
vi.mock("../../api", async (actual) => ({ ...(await actual<object>()), ...api }));

const { resetWorkWord } = await import("../../useWorkWord");
const { FirstUse, todayWork } = await import("./FirstUse");
const { HelpMenu } = await import("../../shell/redesign/HelpMenu");

const text = (n: TNode | string): string => (typeof n === "string" ? n : n.children.map(text).join(""));
const all = (tree: Tree) => tree.all((n) => n.tag === "p" || n.tag === "h2" || n.tag === "li" || n.tag === "button").map(text);
const press = async (tree: Tree, words: string) => {
  const found = tree.all((n) => n.tag === "button" && text(n) === words)[0];
  (found.props.onClick as () => void)();
  await tree.settle();
};
const suggestion = (topicId: number, name: string) => ({ topicId, name, itemCount: 3 });
const named = vi.fn();
const draw = (over: object = {}) => new Tree(() => <FirstUse work={[]} workLoaded onNamed={named} onStartRecording={vi.fn()} startDisabled={false} {...over} />).render().settle();

/** The word as stored: each screen reads it again when it opens. */
const store = (word: string) => {
  const stored = { word, one: "", many: "" };
  api.workWordGet.mockResolvedValue(stored);
  resetWorkWord({ stored, on: true });
};

beforeEach(() => {
  vi.clearAllMocks();
  api.topicSuggestions.mockResolvedValue([suggestion(1, "Acme"), suggestion(2, "Birch")]);
  api.acceptTopicSuggestion.mockResolvedValue({});
  api.dismissTopicSuggestion.mockResolvedValue(undefined);
  api.hotkeyStatus.mockResolvedValue({ registered: true, shortcut: "Control+Alt+Space" });
  api.clientThreadsEnabled.mockResolvedValue(true);
  store("client");
});

describe("first use", () => {
  it("lists today's meetings, then screen work, each once, five at most", () => {
    const block = { start_unix_ms: 0, end_unix_ms: 1, more_apps: 0, apps: [{ app_bundle_id: "a", more_items: 0, items: ["Plan", " Call ", "", "B", "C", "D", "E"] }] };
    expect(todayWork(["Call"], [block])).toEqual(["Call", "Plan", "B", "C", "D"]);
  });

  it("names a suggested topic as it is and reads the list again", async () => {
    const tree = await draw({ work: ["Weekly call"] });
    expect(all(tree)).toEqual(expect.arrayContaining(["Name what you work on and it shows here.", "Weekly call", "Suggested"]));
    await press(tree, "Name it");
    expect(api.acceptTopicSuggestion).toHaveBeenCalledWith(1, "Acme");
    expect(named).toHaveBeenCalledOnce();
  });

  it("takes a suggestion away with Not this, and says when it could not", async () => {
    const tree = await draw();
    await press(tree, "Not this");
    expect(api.dismissTopicSuggestion).toHaveBeenCalledWith(1);
    expect(all(tree).join()).not.toContain("Acme");
    expect(named).not.toHaveBeenCalled();
    api.acceptTopicSuggestion.mockRejectedValue("no");
    await press(tree, "Name it");
    expect(all(tree)).toContain("Could not add that topic.");
    expect(all(tree).join()).toContain("Birch");
  });

  it("offers Start recording when there is nothing, but not before the day was read", async () => {
    api.topicSuggestions.mockResolvedValue([]);
    expect(all(await draw())).toEqual(["Nothing saved yet.", "Start recording"]);
    expect(all(await draw({ workLoaded: false }))).toEqual(["Name what you work on and it shows here."]);
  });

  it("asks for the word, with the hotkey under it, only while none is stored", async () => {
    const drawn = (tree: Tree) => JSON.stringify(tree.all(() => true).map((n) => n.children.filter((c) => typeof c === "string")));
    expect(drawn(await draw())).not.toContain("Ask about any window");
    store("");
    const tree = await draw();
    expect(drawn(tree)).toContain("What do you call the work you track?");
    expect(drawn(tree)).toMatch(/Ask about any window with .+\./);
    // Answered: it stays for this visit, so an own word can be typed.
    store("custom");
    tree.render();
    expect(drawn(tree)).toContain("Many");
  });
});

describe("Help", () => {
  it("offers the three choices of the tray's menu and says where the diagnostics file is", async () => {
    api.sendFeedback.mockResolvedValue({ bundlePath: "C:/made-up.zip", bundleError: null });
    api.openExternal.mockResolvedValue(undefined);
    const tree = await new Tree(() => <HelpMenu />).render().settle();
    await press(tree, "Help");
    expect(tree.all((n) => n.props.role === "menuitem").map(text)).toEqual(["Send Feedback…", "Join the Whimbrel Discord…", "Tell a friend"]);
    await press(tree, "Send Feedback…");
    expect(all(tree)).toContain("Saved C:/made-up.zip. Attach it to the email.");
    await press(tree, "Help");
    await press(tree, "Join the Whimbrel Discord…");
    expect(api.openExternal).toHaveBeenCalledOnce();
  });
});
