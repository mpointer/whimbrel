import { beforeEach, describe, expect, it, vi } from "vitest";
import { Tree, type } from "../../../../testkit/tree";
import { RestoreFlow } from "./RestoreFlow";

vi.mock("react", async (actual) => (await import("../../../../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>()));

// The shell is faked at `invoke`: "open" starts at the first step, as `Session::open` does.
const h = vi.hoisted(() => ({ actions: [] as string[], reply: "view" as "view" | "off" }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args?: { action?: { kind: string } }) => {
    if (cmd !== "backup_restore_do") return null;
    const kind = args!.action!.kind;
    h.actions.push(kind);
    if (h.reply === "off") return { enabled: false, view: null };
    const step = { kind: kind === "chooseWords" ? "words" : "choose" };
    return { enabled: true, view: { step, problem: null, pickerNotice: null, otherComputers: false, rows: [], selected: null, held: false, canOffer: true, existingLibrary: true } };
  },
}));

beforeEach(() => {
  h.actions = [];
  h.reply = "view";
});

const click = (n: { props: Record<string, unknown> }) => (n.props.onClick as () => void)();

describe("Restore my library while the page around it redraws", () => {
  // Settings reads the sync status every 2 seconds, and each read draws the card again with a new `onClose`. The screen
  // must open once: a second "open" goes back to the first step and spends one of the account's challenges.
  it("stays on the words, keeps what is typed and opens once", async () => {
    const tree = new Tree(() => <RestoreFlow existing onClose={() => {}} />).render();
    await tree.settle();
    click(tree.button("Type your 24 words"));
    await tree.settle();
    type(tree.field("Recovery words"), "abandon ability");
    for (let redraw = 0; redraw < 5; redraw++) {
      tree.render();
      await tree.settle();
    }
    expect(tree.field("Recovery words").props.value).toBe("abandon ability");
    expect(h.actions).toEqual(["open", "chooseWords"]);
  });

  it("closes through the newest onClose", async () => {
    const closed: number[] = [];
    let draw = 0;
    const tree = new Tree(() => {
      const n = ++draw;
      return <RestoreFlow existing onClose={() => closed.push(n)} />;
    }).render();
    await tree.settle();
    tree.render();
    h.reply = "off";
    const newest = draw;
    click(tree.button("Type your 24 words"));
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 0));
    expect(closed).toEqual([newest]);
  });
});
