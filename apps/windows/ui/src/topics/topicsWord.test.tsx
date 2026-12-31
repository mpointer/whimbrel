// The topic list's heading for customers follows the chosen word (issue 1403) while the list is on screen.

import { expect, it, vi } from "vitest";
import { Tree } from "../testkit/tree";

const h = vi.hoisted(() => ({ subscribed: new Set<(l: () => void) => () => void>() }));
vi.mock("react", async (actual) => ({
  ...(await import("../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>()),
  // No provider in this test: a context reads as its default.
  // The toolkit reads a store once; this notes which stores the screen listens to.
  useSyncExternalStore: (subscribe: (l: () => void) => () => void, get: () => unknown) => {
    h.subscribed.add(subscribe);
    return get();
  },
  useContext: (c: { _currentValue: unknown }) => c._currentValue,
}));
vi.stubGlobal("window", { addEventListener: () => {}, removeEventListener: () => {} });
vi.stubGlobal("document", { activeElement: null, getElementById: () => null });
vi.mock("@tauri-apps/api/event", () => ({ emit: () => Promise.resolve(), listen: () => Promise.resolve(() => {}) }));
vi.mock("../api", async (actual) => {
  const never = () => new Promise(() => {});
  const real = await actual<object>();
  return {
    ...Object.fromEntries(Object.entries(real).map(([k, v]) => [k, typeof v === "function" ? never : v])),
    topicsPageList: () => Promise.resolve([{ topic: { topicId: 1, key: "acme", name: "Acme" }, kind: "customer", openSteps: 0, itemCount: 1 }]),
  };
});

const { resetWorkWord } = await import("../useWorkWord");
const { TopicsView } = await import("./TopicsView");

it("draws the customers' heading again when the word changes", async () => {
  const tree = await new Tree(() => <TopicsView />).render().settle();
  const headings = () => tree.all((n) => n.tag === "h2").map((n) => n.children.join(""));
  expect(headings()).toContain("Customer");
  const asked = vi.fn();
  h.subscribed.forEach((subscribe) => subscribe(asked));
  resetWorkWord({ stored: { word: "account", one: "", many: "" }, on: true });
  // One of the stores the list listens to is the word's, so React draws it again by itself.
  expect(asked).toHaveBeenCalled();
  tree.render();
  expect(headings()).toContain("Account");
});
