import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { NoteResult, NoteSummaryView, NoteTextView, TopicListItemView } from "../generated/types";
import { AUTOSAVE_MS, NOTE_LIMIT, NotesDesk, RETRY_MS, UNDO_MS, firstLine, noteGroups, noteLength, topicNamed, topicsMatching, type NotesBridge } from "./desk";

const note = (id: string, body: string, conflictOf: string | null = null): NoteTextView => ({ id, body, createdMs: 1, editedMs: 1, authorDeviceId: "pc", conflictOf });

/** The database as `save_note_from` and `delete_note_if_unchanged` behave, with a gate to hold an answer back while a test types. */
class Fake implements NotesBridge {
  rows = new Map<string, NoteTextView>();
  purged = new Set<string>();
  filed: [string, string][] = [];
  calls: string[] = [];
  told: boolean[] = [];
  failing = false;
  suggestion: { topicId: number; key: string; name: string } | null = null;
  running = 0;
  most = 0;
  private n = 0;
  private gate: Promise<void> | null = null;
  private release: (() => void) | null = null;

  hold() {
    this.gate = new Promise((r) => (this.release = r));
  }
  async letGo() {
    this.release?.();
    this.gate = null;
    await settle();
  }
  /** The database answers at once; the answer reaches the page when the gate opens. */
  private async answer(r: NoteResult): Promise<NoteResult> {
    this.running += 1;
    this.most = Math.max(this.most, this.running);
    if (this.gate) await this.gate;
    this.running -= 1;
    return r;
  }
  private none = (id: string): NoteResult => ({ status: this.purged.has(id) ? "purged" : "missing" });

  create = async (body: string) => {
    this.calls.push(`create ${body}`);
    if (this.failing) throw new Error("busy");
    const made = note(`n${++this.n}`, body);
    this.rows.set(made.id, made);
    return this.answer({ status: "ok", note: made });
  };
  save = async (id: string, loaded: string, body: string) => {
    this.calls.push(`save ${id} ${body}`);
    if (this.failing) throw new Error("busy");
    const row = this.rows.get(id);
    if (!row) return this.answer(this.none(id));
    if (row.body === body) return this.answer({ status: "unchanged", note: row });
    if (body === loaded) return this.answer({ status: "newer", note: row });
    const saved = note(id, body);
    this.rows.set(id, saved);
    if (row.body === loaded) return this.answer({ status: "ok", note: saved });
    const copy = note(`copy${++this.n}`, row.body, id);
    this.rows.set(copy.id, copy);
    return this.answer({ status: "conflict", note: saved, copy });
  };
  get = async (id: string) => {
    const row = this.rows.get(id);
    return this.answer(row ? { status: "ok", note: row } : this.none(id));
  };
  list = async () => [...this.rows.values()].map((r) => summary(r.id, [], r.body));
  remove = async (id: string, seen: string) => {
    this.calls.push(`remove ${id}`);
    const row = this.rows.get(id);
    if (!row) return this.none(id);
    if (row.body !== seen) return { status: "changed", note: row } as NoteResult;
    this.rows.delete(id);
    return { status: "deleted" } as NoteResult;
  };
  editorClosed = async (id: string) => void this.calls.push(`closed ${id}`);
  topics = async (id: string) => this.filed.filter(([n]) => n === id).map(([, key]) => ({ topicId: 1, key, name: key }));
  allTopics = async () => [] as TopicListItemView[];
  file = async (id: string, key: string) => {
    this.filed.push([id, key]);
    return { status: "ok", note: this.rows.get(id)! } as NoteResult;
  };
  unfile = async (id: string, key: string) => {
    this.filed = this.filed.filter(([n, k]) => n !== id || k !== key);
    return { status: "ok", note: this.rows.get(id)! } as NoteResult;
  };
  suggested = 0;
  suggest = async () => {
    this.suggested += 1;
    return this.suggestion;
  };
  leaveUnfiled = async (id: string) => {
    this.suggestion = null;
    return { status: "ok", note: this.rows.get(id)! } as NoteResult;
  };
  createTopic = this.file;
  waiting = async () => [];
  unsaved = (u: boolean) => void this.told.push(u);
  bodies = () => [...this.rows.values()].map((r) => r.body).sort();
  saves = () => this.calls.filter((c) => /^(save|create)/.test(c));
}

const summary = (id: string, topicKeys: string[], title = id): NoteSummaryView => ({ id, title, preview: "", createdMs: 1, editedMs: 1, conflictOf: null, topicKeys });
const LONG = Array.from({ length: 20 }, (_, i) => `word${i}`).join(" ");
const settle = async () => {
  for (let i = 0; i < 40; i++) await Promise.resolve();
};
const wait = async (ms: number) => {
  await vi.advanceTimersByTimeAsync(ms);
  await settle();
};

let db: Fake;
let desk: NotesDesk;
const editor = () => desk.snapshot().editor;
async function opened(body = "one") {
  db.rows.set("a", note("a", body));
  await desk.openNote("a");
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers();
  db = new Fake();
  desk = new NotesDesk(db);
});
afterEach(() => void vi.useRealTimers());

describe("saving by itself", () => {
  it("saves a second and a half after typing stops, and keeps no note that was never typed in", async () => {
    await desk.newNote();
    desk.type("O");
    await wait(AUTOSAVE_MS - 1);
    desk.type("Offsite");
    await wait(AUTOSAVE_MS - 1);
    expect(db.saves()).toEqual([]);
    await wait(1);
    expect(db.saves()).toEqual(["create Offsite"]);
    desk.type("Offsite 2027");
    await wait(AUTOSAVE_MS);
    expect(db.saves()).toEqual(["create Offsite", "save n1 Offsite 2027"]);
    await desk.newNote();
    desk.type("  \n");
    await desk.leavePage();
    expect(db.bodies()).toEqual(["Offsite 2027"]);
    expect(editor()).toBeNull();
  });

  it("files a topic page's new note under that topic once it exists", async () => {
    await desk.newNote("offsite");
    desk.type("Venue");
    await wait(AUTOSAVE_MS);
    expect(db.filed).toEqual([["n1", "offsite"]]);
    expect(editor()?.topics.map((x) => x.key)).toEqual(["offsite"]);
  });

  it("saves at once when another note is opened or the page is left, and says the editor closed", async () => {
    await opened();
    desk.type("two");
    db.rows.set("b", note("b", "other"));
    await desk.openNote("b");
    expect(db.rows.get("a")?.body).toBe("two");
    expect(db.calls).toContain("closed a");
    desk.type("other, longer");
    await desk.leavePage();
    expect(db.rows.get("b")?.body).toBe("other, longer");
    expect(db.calls).toContain("closed b");
    expect(editor()?.text).toBe("other, longer");
  });
});

describe("typing while a save runs", () => {
  async function typedDuringSave(before?: () => void) {
    await opened();
    before?.();
    db.hold();
    desk.type("two");
    await wait(AUTOSAVE_MS);
    desk.type("two and more");
    await db.letGo();
  }

  it("saved: what was typed since is still unsaved, and is saved next", async () => {
    await typedDuringSave();
    await wait(AUTOSAVE_MS);
    expect(editor()).toMatchObject({ text: "two and more", loaded: "two and more" });
    expect(db.bodies()).toEqual(["two and more"]);
  });

  it("conflict: the typed text stays, the other text is the copy, and only one copy is made", async () => {
    await typedDuringSave(() => db.rows.set("a", note("a", "from the Mac")));
    await wait(AUTOSAVE_MS);
    expect(editor()).toMatchObject({ id: "a", text: "two and more" });
    expect(db.bodies()).toEqual(["from the Mac", "two and more"]);
  });

  it("unchanged: the same text arrived from the other computer", async () => {
    await typedDuringSave(() => db.rows.set("a", note("a", "two")));
    await wait(AUTOSAVE_MS);
    expect(db.bodies()).toEqual(["two and more"]);
  });

  it("missing: all of it becomes one new note, and the page says so", async () => {
    await typedDuringSave(() => db.rows.delete("a"));
    expect(editor()).toMatchObject({ id: "n1", text: "two and more", notice: "savedAsNew" });
    expect(db.bodies()).toEqual(["two and more"]);
  });

  it("purged: the editor closes and nothing is saved again", async () => {
    await typedDuringSave(() => {
      db.rows.delete("a");
      db.purged.add("a");
    });
    await wait(RETRY_MS + AUTOSAVE_MS);
    expect(editor()).toBeNull();
    expect(db.bodies()).toEqual([]);
  });

  it("newer: shown only if the editor still holds what was sent; otherwise both texts are kept", async () => {
    for (const typed of [false, true]) {
      db = new Fake();
      desk = new NotesDesk(db);
      await opened();
      const real = db.save;
      // Core answers `newer` when the text sent is the one loaded, once line ends are made the same.
      db.save = (id, loaded, body) => real(id, loaded, body.replace(" ~", ""));
      db.rows.set("a", note("a", "from the Mac"));
      db.hold();
      desk.type("one ~");
      await wait(AUTOSAVE_MS);
      if (typed) desk.type("one, typed");
      await db.letGo();
      await wait(AUTOSAVE_MS);
      expect(editor()?.text).toBe(typed ? "one, typed" : "from the Mac");
      expect(db.bodies()).toEqual(typed ? ["from the Mac", "one, typed"] : ["from the Mac"]);
    }
  });

  it("never runs two saves of a note at once", async () => {
    await typedDuringSave();
    db.hold();
    desk.type("three");
    const left = desk.leavePage();
    const done = desk.finish();
    await wait(AUTOSAVE_MS);
    await db.letGo();
    await Promise.all([left, done]);
    expect(db.most).toBe(1);
    expect(db.rows.get("a")?.body).toBe("three");
  });
});

describe("a save that can't be made", () => {
  it("keeps the text, says so, stays on the note and tries again by itself", async () => {
    await opened();
    db.failing = true;
    desk.type("two");
    await wait(AUTOSAVE_MS);
    expect(editor()).toMatchObject({ text: "two", notice: "failed" });
    expect(await desk.newNote()).toBe(false);
    expect(editor()?.text).toBe("two");
    db.failing = false;
    await wait(RETRY_MS);
    expect(editor()?.notice).toBeNull();
    expect(db.bodies()).toEqual(["two"]);
  });

  it("counts characters as core does, and a full note is never cut", async () => {
    const emoji = "😀".repeat(NOTE_LIMIT);
    expect(noteLength(emoji)).toBe(NOTE_LIMIT);
    await desk.newNote();
    desk.type(emoji);
    await wait(AUTOSAVE_MS);
    expect(editor()?.notice).toBeNull();
    desk.type(emoji + "x");
    await wait(AUTOSAVE_MS);
    expect(editor()).toMatchObject({ notice: "full", text: emoji + "x" });
    expect(db.saves()).toHaveLength(1);
    desk.type(emoji);
    expect(editor()?.notice).toBeNull();
  });
});

describe("a change from another computer", () => {
  it("is shown when nothing is typed here", async () => {
    await opened();
    db.rows.set("a", note("a", "from the Mac"));
    await desk.changedElsewhere(["a"]);
    expect(editor()).toMatchObject({ text: "from the Mac", loaded: "from the Mac" });
  });

  it("leaves typing alone, also typing that starts while the note is read", async () => {
    await opened();
    db.rows.set("a", note("a", "from the Mac"));
    db.hold();
    const read = desk.changedElsewhere(["a"]);
    await settle();
    desk.type("mine");
    await db.letGo();
    await read;
    expect(editor()?.text).toBe("mine");
    await wait(AUTOSAVE_MS);
    expect(db.bodies()).toEqual(["from the Mac", "mine"]);
  });

  it("does not put an older read over text saved since", async () => {
    await opened();
    db.hold();
    const read = desk.changedElsewhere(["a"]);
    await settle();
    desk.type("two");
    const release = db.letGo.bind(db);
    // The save is made and answered before the read comes back.
    const gate = (db as unknown as { gate: unknown }).gate;
    (db as unknown as { gate: unknown }).gate = null;
    await wait(AUTOSAVE_MS);
    expect(gate).not.toBeNull();
    await release();
    await read;
    expect(editor()).toMatchObject({ text: "two", loaded: "two" });
  });

  it("closes a note that was deleted there, when nothing is typed here", async () => {
    await opened();
    db.rows.delete("a");
    await desk.changedElsewhere(["a"]);
    expect(editor()).toBeNull();
  });
});

describe("deleting", () => {
  it("leaves the screen at once and the database when Undo ends", async () => {
    await opened();
    await desk.reload();
    await desk.deleteOpen();
    expect(editor()).toBeNull();
    expect(desk.snapshot().list).toEqual([]);
    expect(db.bodies()).toEqual(["one"]);
    await wait(UNDO_MS);
    expect(db.bodies()).toEqual([]);
    expect(desk.snapshot().deleted).toBeNull();
  });

  it("Undo brings the note back as it was, and nothing is deleted", async () => {
    await opened();
    desk.type("one more word");
    await desk.deleteOpen();
    await wait(UNDO_MS - 1);
    await desk.undo();
    await wait(UNDO_MS);
    expect(editor()).toMatchObject({ id: "a", text: "one more word" });
    expect(db.bodies()).toEqual(["one more word"]);
  });

  it("opening the note while Undo is offered takes the delete back", async () => {
    await opened();
    await desk.deleteOpen();
    await desk.leavePage();
    expect(await desk.openNote("a")).toBe(true);
    await wait(UNDO_MS);
    expect(editor()).toMatchObject({ id: "a", text: "one" });
    expect(desk.snapshot().deleted).toBeNull();
    expect(db.bodies()).toEqual(["one"]);
  });

  it("Undo brings back a text too long to save", async () => {
    await desk.newNote();
    const long = "x".repeat(NOTE_LIMIT + 1);
    desk.type(long);
    await desk.deleteOpen();
    await desk.undo();
    expect(editor()?.text).toBe(long);
  });

  it("keeps a note that changed on another computer during Undo", async () => {
    await opened();
    await desk.deleteOpen();
    db.rows.set("a", note("a", "from the Mac"));
    await wait(UNDO_MS);
    expect(db.bodies()).toEqual(["from the Mac"]);
    expect(desk.snapshot().list?.map((n) => n.id)).toEqual(["a"]);
  });

  it("a second delete ends the first one's Undo", async () => {
    await opened();
    db.rows.set("b", note("b", "other"));
    await desk.deleteOpen();
    await desk.openNote("b");
    await desk.deleteOpen();
    expect(db.bodies()).toEqual(["other"]);
    expect(desk.snapshot().deleted?.id).toBe("b");
  });
});

describe("the window closing", () => {
  it("saves the typing, makes the delete, and tells the shell when there is something to wait for", async () => {
    await opened();
    await desk.deleteOpen();
    await desk.newNote();
    desk.type("last words");
    expect(db.told).toEqual([true]);
    expect(await desk.finish()).toBe(true);
    expect(db.bodies()).toEqual(["last words"]);
    expect(db.told).toEqual([true, false]);
  });

  it("says when a note could not be saved, and asks again after more typing", async () => {
    await opened();
    db.failing = true;
    desk.type("two");
    expect(await desk.finish()).toBe(false);
    expect(desk.snapshot()).toMatchObject({ heldOpen: 1, editor: { text: "two", notice: "failed", held: true } });
    db.told = [];
    desk.type("two and more");
    expect(db.told).toEqual([true]);
    expect(editor()?.held).toBe(false);
  });

  it("lets the next close through: only typing reports a held note again, not a reload, a sync round or a retry", async () => {
    await opened();
    db.failing = true;
    desk.type("two");
    expect(await desk.finish()).toBe(false);
    expect(db.told.at(-1)).toBe(false);
    db.told = [];
    const tries = db.saves().length;
    await desk.reload();
    await desk.changedElsewhere(["another"]);
    await wait(RETRY_MS);
    expect(db.saves().length).toBeGreaterThan(tries);
    expect(editor()).toMatchObject({ text: "two", held: true });
    expect(db.told).toEqual([]);
    desk.type("two and more");
    expect(db.told).toEqual([true]);
  });
});

describe("what is read again", () => {
  it("reads the list after a save, and the topics only when the page opens, after a topic change and after a sync round", async () => {
    let topicReads = 0;
    let listReads = 0;
    const list = db.list;
    db.allTopics = async () => (topicReads++, []);
    db.list = async () => (listReads++, list());
    await opened();
    topicReads = listReads = 0;
    desk.type("two");
    await wait(AUTOSAVE_MS);
    expect([topicReads, listReads]).toEqual([0, 1]);
    await desk.file("offsite");
    await settle();
    expect(topicReads).toBe(1);
    await desk.changedElsewhere([]);
    await settle();
    expect(topicReads).toBe(2);
    await desk.reload();
    expect(topicReads).toBe(3);
  });
});

describe("topics", () => {
  it("offers a suggestion for an unfiled note, and none once it is filed or left unfiled", async () => {
    db.suggestion = { topicId: 1, key: "offsite", name: "Offsite" };
    await opened(LONG);
    expect(editor()?.suggestion?.key).toBe("offsite");
    await desk.file("offsite");
    expect(editor()).toMatchObject({ suggestion: null, topics: [{ key: "offsite" }] });
    await desk.unfile("offsite");
    await settle();
    await desk.leaveUnfiled();
    await settle();
    expect(editor()?.suggestion).toBeNull();
  });

  it("looks for a suggestion from twenty words on, and not after every save", async () => {
    await opened();
    expect(db.suggested).toBe(0);
    for (const [text, times] of [[LONG, 1], [LONG + " more", 1], [LONG + " " + LONG, 2]] as const) {
      desk.type(text);
      await wait(AUTOSAVE_MS);
      expect(db.suggested).toBe(times);
    }
  });

  it("files a new note's topic after its first save, also when that save is still running", async () => {
    await desk.newNote();
    db.hold();
    desk.type("Venue");
    await wait(AUTOSAVE_MS);
    const filed = desk.file("offsite");
    await db.letGo();
    await filed;
    expect(db.filed).toEqual([["n1", "offsite"]]);
  });

  it("drops a suggestion for a note no longer open", async () => {
    db.suggestion = { topicId: 1, key: "offsite", name: "Offsite" };
    let answer = (_: typeof db.suggestion) => {};
    db.suggest = () => new Promise((r) => (answer = r));
    await opened(LONG);
    db.suggest = async () => null;
    db.rows.set("b", note("b", "other"));
    await desk.openNote("b");
    answer({ topicId: 1, key: "offsite", name: "Offsite" });
    await settle();
    expect(editor()).toMatchObject({ id: "b", suggestion: null });
  });

  const topic = (key: string, name: string): TopicListItemView => ({ topic: { topicId: 1, key, name }, kind: null, nextMeetingUnixMs: null, openMine: 0 });
  const topics = [topic("x", "Offsite 2027"), topic("y", "Launch")];

  it("groups the list: Unfiled first, a note under two topics in both, and none hidden", () => {
    const groups = noteGroups([summary("1", ["y"]), summary("2", []), summary("3", ["x", "y"]), summary("4", ["gone"])], topics);
    expect(groups.map((g) => [g.topic?.name ?? null, g.notes.map((n) => n.id)])).toEqual([
      [null, ["2", "4"]],
      ["Offsite 2027", ["3"]],
      ["Launch", ["1", "3"]],
    ]);
  });

  it("knows a taken name whatever its capitals and spaces, and finds topics by part of a name", () => {
    expect(topicNamed(" offsite  2027 ", topics)?.key).toBe("x");
    expect(topicNamed("Offsite", topics)).toBeNull();
    expect(topicsMatching("off", topics).map((x) => x.key)).toEqual(["x"]);
    expect(firstLine("\n  Plan \nmore")).toBe("Plan");
  });
});
