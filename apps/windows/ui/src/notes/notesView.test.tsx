import { beforeEach, describe, expect, it, vi } from "vitest";
import { Tree, press, text, type TNode } from "../testkit/tree";
import * as notes from "./notes";
import { NotesView } from "./NotesView";
import { TopicNotes } from "./TopicNotes";

// The page over a faked shell: what is drawn, what a screen reader is told, and which commands the buttons send.
vi.mock("react", async (actual) => {
  const react = (await import("../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>());
  // The stand-in draws no providers: a context is its default (English).
  return { ...react, useContext: (c: unknown) => (c as { _currentValue: unknown })._currentValue };
});
const h = vi.hoisted(() => ({ calls: [] as [string, Record<string, unknown>][], answers: {} as Record<string, unknown>, heard: {} as Record<string, (e: { payload: unknown }) => void> }));
vi.mock("@tauri-apps/api/event", () => ({
  emit: async () => {},
  listen: async (name: string, heard: (e: { payload: unknown }) => void) => {
    h.heard[name] = heard;
    return () => {};
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {},
  invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
    h.calls.push([cmd, args]);
    const a = h.answers[cmd];
    return typeof a === "function" ? a(args) : (a ?? null);
  },
}));

const note = (id: string, body: string) => ({ id, body, createdMs: 1, editedMs: 1, authorDeviceId: "pc", conflictOf: null });
const row = (id: string, title: string, topicKeys: string[] = [], conflictOf: string | null = null) => ({ id, title, preview: "", createdMs: 1, editedMs: 1, conflictOf, topicKeys });
const OFFSITE = { topicId: 7, key: "k-offsite", name: "Offsite 2027" };

beforeEach(() => {
  // The app has one desk: each test starts with an empty one.
  Object.assign(notes.notesDesk, { open: null, pending: null, list: null, topics: [], waiting: [], query: "", told: false });
  vi.stubGlobal("document", { activeElement: null, body: { nodeType: 1 }, getElementById: () => null });
  vi.stubGlobal("requestAnimationFrame", (f: () => void) => f());
  h.calls = [];
  h.heard = {};
  h.answers = {
    notes_enabled: true,
    note_list: [row("a", "Call with the landlord"), row("b", "Planning the offsite", [OFFSITE.key]), row("c", "", [], "a")],
    topics_page_list: [{ topic: OFFSITE, kind: "project", nextMeetingUnixMs: null, openMine: 0 }],
    note_get: ({ id }: { id: string }) => ({ status: "ok", note: note(id, "Call with the landlord\nmore") }),
    note_topics: [],
    notes_waiting_devices: [],
    topic_notes: { notes: [row("b", "Planning the offsite", [OFFSITE.key])], total: 1 },
  };
});

async function page(): Promise<Tree> {
  const tree = new Tree(() => <NotesView />).render();
  await tree.settle();
  return tree.settle();
}
const click = async (tree: Tree, n: TNode) => {
  (n.props.onClick as () => void)();
  await tree.settle();
  await tree.settle();
};
const rowNamed = (tree: Tree, words: string) => tree.one((n) => n.tag === "button" && String(n.props.className).startsWith("topic-row") && text(n).includes(words), words);
const area = (tree: Tree) => tree.one((n) => n.tag === "textarea");
const called = (cmd: string) => h.calls.filter(([c]) => c === cmd).map(([, a]) => a);

describe("the Notes page", () => {
  it("lists Unfiled first and then the topics, and marks a conflict copy", async () => {
    const tree = await page();
    expect(tree.all((n) => n.tag === "h2").map((n) => text(n))).toEqual(["Unfiled", "Offsite 2027"]);
    expect(text(rowNamed(tree, "Conflict copy"))).toContain("Note");
  });

  it("opens a note in a field a screen reader can name, and types into it", async () => {
    const tree = await page();
    await click(tree, rowNamed(tree, "landlord"));
    expect(area(tree).props).toMatchObject({ "aria-label": "Note", value: "Call with the landlord\nmore" });
    expect(rowNamed(tree, "landlord").props["aria-current"]).toBe("true");
    (area(tree).props.onChange as (e: unknown) => void)({ target: { value: "changed" } });
    await tree.settle();
    expect(area(tree).props.value).toBe("changed");
    expect(called("notes_unsaved")).toEqual([{ unsaved: true }]);
  });

  it("asks once before a delete, naming the note, then offers Undo", async () => {
    const tree = await page();
    await click(tree, rowNamed(tree, "landlord"));
    await click(tree, tree.button("Delete note"));
    expect(tree.has('Delete "Call with the landlord"? It will be removed from all your computers.')).toBe(true);
    const confirm = tree.all((n) => n.tag === "button" && text(n).trim() === "Delete note").at(-1)!;
    await click(tree, confirm);
    expect(tree.has("Note deleted")).toBe(true);
    expect(called("note_delete")).toEqual([]);
    await click(tree, tree.button("Undo"));
    expect(area(tree).props.value).toBe("Call with the landlord\nmore");
  });

  it("offers a topic, a choice and a new topic, and knows a taken name", async () => {
    const tree = await page();
    await click(tree, rowNamed(tree, "landlord"));
    await click(tree, tree.button("Choose..."));
    const name = () => tree.one((n) => n.tag === "input" && n.props["aria-label"] === "Topic name");
    (name().props.onChange as (e: unknown) => void)({ target: { value: "offsite  2027" } });
    await tree.settle();
    await click(tree, tree.button("New topic..."));
    expect(tree.has("A topic named Offsite 2027 already exists.")).toBe(true);
    await click(tree, tree.button("Use that topic"));
    expect(called("note_file")).toEqual([{ id: "a", topicKey: OFFSITE.key }]);
    await click(tree, tree.button("Choose..."));
    press(name(), "Escape", { tag: "input" });
    await tree.settle();
    expect(tree.all((n) => n.props["aria-label"] === "Topic name")).toEqual([]);
  });

  it("names the devices sync waits for, and asks before it stops waiting for one", async () => {
    h.answers.notes_waiting_devices = [{ id: "mac", name: "Studio Mac" }];
    const tree = await page();
    expect(tree.has("Notes are not syncing yet. Update Whimbrel on Studio Mac.")).toBe(true);
    await click(tree, tree.button("Remove this device"));
    expect(called("client_retire_device")).toEqual([]);
    await click(tree, tree.button("Remove"));
    expect(called("client_retire_device")).toEqual([{ deviceId: "mac" }]);
  });

  it("says why the window stayed open, and that closing again loses the text", async () => {
    const stop = notes.startNotes();
    const tree = await page();
    await click(tree, rowNamed(tree, "landlord"));
    h.answers.note_save = () => Promise.reject(new Error("busy"));
    (area(tree).props.onChange as (e: unknown) => void)({ target: { value: "changed" } });
    h.heard["notes-save-now"]({ payload: 4 });
    await tree.settle();
    await tree.settle();
    expect(called("notes_saved_now")).toEqual([{ request: 4, saved: false }]);
    expect(tree.has("This note could not be saved. Your text is still here.")).toBe(true);
    expect(tree.has("If you close it again, the unsaved text is lost.")).toBe(true);
    stop();
  });
});

describe("a topic page's notes", () => {
  it("shows nothing while notes are off", async () => {
    h.answers.notes_enabled = false;
    notes.startNotes();
    const tree = new Tree(() => <TopicNotes topic={OFFSITE} />).render();
    await tree.settle();
    expect(tree.root).toEqual([]);
    expect(called("topic_notes")).toEqual([]);
  });

  it("lists the topic's notes and starts a new one filed there", async () => {
    notes.startNotes();
    const tree = new Tree(() => <TopicNotes topic={OFFSITE} />).render();
    await tree.settle();
    await tree.settle();
    expect(tree.has("Planning the offsite")).toBe(true);
    h.answers.note_create = ({ body }: { body: string }) => ({ status: "ok", note: note("n", body) });
    await click(tree, tree.button("New note"));
    notes.notesDesk.type("Venue");
    await notes.notesDesk.leavePage();
    expect(called("note_file")).toEqual([{ id: "n", topicKey: OFFSITE.key }]);
  });
});
