// The word for the work the person tracks (issue 1403): its sentences, the switch, Settings, search and the Clients tab.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { Tree } from "./testkit/tree";

vi.mock("react", async (actual) => (await import("./testkit/tree")).withStubbedHooks(await actual<typeof import("react")>()));
vi.stubGlobal("window", { addEventListener: () => {}, removeEventListener: () => {} });

const h = vi.hoisted(() => ({ set: vi.fn() }));
vi.mock("./api", () => ({
  workWordGet: () => Promise.reject(new Error("not read in this test")),
  clientThreadsEnabled: () => Promise.resolve(true),
  workWordSet: h.set,
}));

const { currentWorkWord, resetWorkWord, saveWorkWord } = await import("./useWorkWord");
const { customerKindLabel, LISTED_WORDS, manyTitle, oneTitle, searchWords, showOnlyTitle, workHeading, workLoadError, workWord } = await import("./workWord");
const { WorkWordRows } = await import("./settings/redesign/sections/topics/WorkWordRows");
const { searchRedesign } = await import("./settings/redesign/search");
const { kindLabel } = await import("./settings/topicsModel");

const stored = (word: string, one = "", many = "") => ({ word, one, many });

beforeEach(() => {
  resetWorkWord();
  h.set.mockReset();
});

describe("the sentences", () => {
  it("has full sentences for each listed word", () => {
    const many = ["Clients", "Customers", "Projects", "Engagements", "Products", "Matters", "Cases", "Accounts"];
    expect(LISTED_WORDS.map((w) => manyTitle(workWord(stored(w), true)))).toEqual(many);
    LISTED_WORDS.forEach((code, i) => {
      const w = workWord(stored(code), true);
      expect(workHeading(w)).toBe(`${many[i]} and topics`);
      expect(workLoadError(w)).toBe(`${many[i]} could not be loaded.`);
      expect(showOnlyTitle(w, "Acme")).toBe(`Show only this ${code}`);
      expect(oneTitle(w).toLowerCase()).toBe(code);
    });
  });

  it("shows an own word as typed, in sentences that work with any word", () => {
    const w = workWord(stored("custom", " Patient ", " Patients "), true);
    expect([manyTitle(w), workHeading(w), workLoadError(w), showOnlyTitle(w, "Acme"), oneTitle(w)]).toEqual([
      "Patients",
      "Patients and topics",
      "Patients could not be loaded.",
      "Show only Acme",
      "Patient",
    ]);
    expect(oneTitle(workWord(stored("custom", "", "Patients"), true))).toBe("Client");
  });

  it("falls back to Clients when unset, unknown, or an own word has nothing for many", () => {
    for (const s of [null, stored(""), stored("patient"), stored("custom", "Patient", "  ")]) expect(manyTitle(workWord(s, true))).toBe("Clients");
  });

  it("calls the customer kind by the word only when it names a customer", () => {
    expect(LISTED_WORDS.map((w) => customerKindLabel(workWord(stored(w), true)))).toEqual(["Client", "Customer", "Customer", "Customer", "Customer", "Customer", "Customer", "Account"]);
  });

  it("changes nothing with the switch off", () => {
    const w = workWord(stored("account"), false);
    expect([manyTitle(w), oneTitle(w), customerKindLabel(w), searchWords(w)]).toEqual(["Clients", "Client", "Customer", []]);
    resetWorkWord({ stored: stored("account") });
    expect(kindLabel("customer")).toBe("Customer");
    expect(new Tree(() => <WorkWordRows />).render().all((n) => n.tag === "select")).toHaveLength(0);
  });
});

describe("where it shows", () => {
  it("is found by Settings search", () => {
    resetWorkWord({ stored: stored("custom", "Patient", "Patients"), on: true });
    expect(searchRedesign("patients").map((e) => e.id)).toEqual(["topics.topics"]);
    resetWorkWord({ stored: stored("custom", "Patient", "Patients") });
    expect(searchRedesign("patients")).toEqual([]);
  });
});

describe("the setting", () => {
  it("offers the listed words and an own one, which asks for one and many", async () => {
    resetWorkWord({ stored: stored(""), on: true });
    h.set.mockImplementation((w: unknown) => Promise.resolve(w));
    const tree = new Tree(() => <WorkWordRows />).render();
    const select = () => tree.one((n) => n.tag === "select");
    expect(select().props.value).toBe("client");
    expect(tree.all((n) => n.tag === "option")).toHaveLength(LISTED_WORDS.length + 1);
    expect(tree.all((n) => n.tag === "input")).toHaveLength(0);
    (select().props.onChange as (e: unknown) => void)({ target: { value: "custom" } });
    await tree.settle();
    expect(h.set).toHaveBeenCalledWith(stored("custom"));
    expect(tree.render().all((n) => n.tag === "input")).toHaveLength(2);
  });

  it("puts the old word back when the save fails", async () => {
    resetWorkWord({ stored: stored("project"), on: true });
    h.set.mockRejectedValue(new Error("disk"));
    const saving = saveWorkWord(stored("matter"));
    expect(currentWorkWord().word).toBe("matter");
    await expect(saving).rejects.toThrow("disk");
    expect(currentWorkWord().word).toBe("project");
  });
});
