import { describe, expect, it } from "vitest";
import { tabs, type TabId } from "../../tabs";
import { isNewNoteKey, liveShortcutOf, shortcutHint, shortcutOf } from "./shortcuts";

const order: TabId[] = ["today", "meetings", "library", "topics", "conversations", "automations", "integrations", "settings"];
const key = (k: string, extra: Record<string, boolean> = {}) => ({ key: k, ctrlKey: true, ...extra });

describe("shortcutOf", () => {
  it("maps Ctrl+1 to Ctrl+8 to the sections in sidebar order", () => {
    expect(order.map((_, i) => shortcutOf(key(String(i + 1)), order))).toEqual(order.map((id) => ({ kind: "section", id })));
    expect(shortcutOf(key("9"), order)).toBeNull();
  });
  it("shows the same keys in the sidebar's hints, in order", () => {
    expect(order.map((id) => shortcutHint(id))).toEqual(["Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8"]);
  });
  it("matches the sidebar's order from tabs()", () => {
    expect(tabs().map((each) => shortcutHint(each.id))).toEqual(["Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8"]);
  });
  it("maps Ctrl+K to search, either case", () => {
    expect(shortcutOf(key("k"), order)).toEqual({ kind: "search" });
    expect(shortcutOf(key("K"), order)).toEqual({ kind: "search" });
  });
  it("ignores keys that are not exactly Ctrl and the key", () => {
    expect(shortcutOf({ key: "1", ctrlKey: false }, order)).toBeNull();
    expect(shortcutOf(key("1", { altKey: true }), order)).toBeNull();
    expect(shortcutOf(key("1", { shiftKey: true }), order)).toBeNull();
    expect(shortcutOf(key("k", { metaKey: true }), order)).toBeNull();
    expect(shortcutOf(key("0"), order)).toBeNull();
    expect(shortcutOf(key("a"), order)).toBeNull();
  });
  it("writes the hint the sidebar shows", () => expect(shortcutHint("today")).toBe("Ctrl+1"));
});

describe("notes", () => {
  it("takes Ctrl+9 only while Notes is in the sidebar, and leaves the other eight as they are", () => {
    const withNotes = tabs(true).map((each) => each.id);
    expect(shortcutOf(key("9"), withNotes)).toEqual({ kind: "section", id: "notes" });
    expect(order.map((_, i) => shortcutOf(key(String(i + 1)), withNotes))).toEqual(order.map((id) => ({ kind: "section", id })));
  });
  it("makes a new note on Ctrl+Shift+N and nothing else", () => {
    expect(isNewNoteKey(key("N", { shiftKey: true }))).toBe(true);
    expect(isNewNoteKey(key("n"))).toBe(false);
    expect(isNewNoteKey(key("N", { shiftKey: true, altKey: true }))).toBe(false);
  });
});

describe("liveShortcutOf", () => {
  it("maps Ctrl+Shift+P to pause and Ctrl+Shift+M to mark, either case", () => {
    expect(liveShortcutOf(key("P", { shiftKey: true }))).toBe("pause");
    expect(liveShortcutOf(key("p", { shiftKey: true }))).toBe("pause");
    expect(liveShortcutOf(key("M", { shiftKey: true }))).toBe("mark");
  });
  it("needs Ctrl and Shift together and nothing else", () => {
    expect(liveShortcutOf(key("p"))).toBeNull();
    expect(liveShortcutOf(key("m"))).toBeNull();
    expect(liveShortcutOf({ key: "P", ctrlKey: false, shiftKey: true })).toBeNull();
    expect(liveShortcutOf(key("P", { shiftKey: true, altKey: true }))).toBeNull();
    expect(liveShortcutOf(key("P", { shiftKey: true, metaKey: true }))).toBeNull();
    expect(liveShortcutOf(key("K", { shiftKey: true }))).toBeNull();
  });
  it("leaves the section shortcuts alone", () => {
    expect(shortcutOf(key("P", { shiftKey: true }), order)).toBeNull();
  });
});
