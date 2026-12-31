// The notes desk: the note being written, what is saved of it, a delete that can still be undone, and the list. No React and no DOM, and
// kept outside the components, so leaving the Notes page never drops text. The rules for saving are section 2 of
// docs/superpowers/plans/2026-12-27-notes-interface-contract.md: another computer can change a note while it is open here, and a person can
// type while a save is running.

import type { NoteResult, NoteSummaryView, NoteTextView, TopicListItemView, TopicRefView, WaitingDevice } from "../generated/types";

export const AUTOSAVE_MS = 1_500;
export const UNDO_MS = 10_000;
/** A save that failed is tried again by itself, for a database that was only busy. */
export const RETRY_MS = 10_000;
/** Core's limit, in Unicode scalar values. */
export const NOTE_LIMIT = 100_000;
/** Core suggests nothing for a shorter note. After that a suggestion is looked for again only once the note has changed by as many words: it may
 *  load the local model. */
export const SUGGEST_WORDS = 20;

export interface NotesBridge {
  create(body: string): Promise<NoteResult>;
  save(id: string, loaded: string, body: string): Promise<NoteResult>;
  get(id: string): Promise<NoteResult>;
  list(query: string | null): Promise<NoteSummaryView[]>;
  remove(id: string, seen: string): Promise<NoteResult>;
  editorClosed(id: string): Promise<void>;
  topics(id: string): Promise<TopicRefView[]>;
  allTopics(): Promise<TopicListItemView[]>;
  file(id: string, topicKey: string): Promise<NoteResult>;
  unfile(id: string, topicKey: string): Promise<NoteResult>;
  suggest(id: string): Promise<TopicRefView | null>;
  leaveUnfiled(id: string): Promise<NoteResult>;
  createTopic(id: string, name: string): Promise<NoteResult>;
  waiting(): Promise<WaitingDevice[]>;
  /** Tells the shell whether closing would lose something. */
  unsaved(unsaved: boolean): void;
}

/** Why the line under the editor speaks. */
export type Notice = "full" | "failed" | "savedAsNew" | null;

export interface Editor {
  /** Another number for each note opened: a new note keeps its own when its first save gives it an id. */
  serial: number;
  /** Null until the first save: an empty note that was never typed in is not kept. */
  id: string | null;
  text: string;
  /** The text the editor loaded or last saved: never what was typed since. */
  loaded: string;
  notice: Notice;
  /** The window was held open because this text could not be saved: the next close goes through. */
  held: boolean;
  topics: TopicRefView[];
  suggestion: TopicRefView | null;
}

/** What only the desk needs to know about the open note. */
interface Open extends Editor {
  /** A topic page's New note: filed there once it exists. */
  fileUnder: string | null;
  saving: Promise<boolean> | null;
  timer: ReturnType<typeof setTimeout> | null;
  /** Bumped by typing and by every answer, so an older read is not shown over newer text. */
  rev: number;
  deletedElsewhere: boolean;
  /** How many words the note had when a suggestion was last looked for. */
  askedAt: number | null;
}

export interface Deleted {
  id: string | null;
  /** The stored text the person deleted. */
  seen: string;
  text: string;
}

export interface DeskView {
  editor: Editor | null;
  list: NoteSummaryView[] | null;
  query: string;
  topics: TopicListItemView[];
  /** Deleted, with Undo still possible. */
  deleted: Deleted | null;
  waiting: WaitingDevice[];
  /** Bumped when a note could not be saved while the window was closing: the app shows the Notes page. */
  heldOpen: number;
}

const blank = (text: string) => text.trim() === "";
/** As core counts: scalar values, not UTF-16 units. */
export const noteLength = (text: string) => (text.length <= NOTE_LIMIT ? text.length : [...text].length);
const tooLong = (text: string) => text.length > NOTE_LIMIT && noteLength(text) > NOTE_LIMIT;

export class NotesDesk {
  private open: Open | null = null;
  private list: NoteSummaryView[] | null = null;
  private query = "";
  private topics: TopicListItemView[] = [];
  private pending: (Deleted & { timer: ReturnType<typeof setTimeout> }) | null = null;
  /** Deletes on their way to the database: hidden from the list until it answers. */
  private leaving = new Set<string>();
  private waiting: WaitingDevice[] = [];
  private heldOpen = 0;
  private told = false;
  private opening = 0;
  private serial = 0;
  private listing = 0;
  private listingTopics = 0;
  private listeners = new Set<() => void>();
  private view: DeskView;

  constructor(private readonly bridge: NotesBridge) {
    this.view = this.draw();
  }

  subscribe = (l: () => void): (() => void) => {
    this.listeners.add(l);
    return () => void this.listeners.delete(l);
  };
  snapshot = (): DeskView => this.view;

  private draw(): DeskView {
    const gone = (n: NoteSummaryView) => this.leaving.has(n.id) || this.pending?.id === n.id;
    const o = this.open;
    return {
      editor: o && { serial: o.serial, id: o.id, text: o.text, loaded: o.loaded, notice: o.notice, held: o.held, topics: o.topics, suggestion: o.suggestion },
      list: this.list && this.list.filter((n) => !gone(n)),
      query: this.query,
      topics: this.topics,
      deleted: this.pending && { id: this.pending.id, seen: this.pending.seen, text: this.pending.text },
      waiting: this.waiting,
      heldOpen: this.heldOpen,
    };
  }

  private changed(): void {
    // A held note was already reported and warned about: until more is typed it never holds the window again, its retries included.
    const o = this.open;
    const unsaved = this.pending !== null || this.leaving.size > 0 || (o !== null && !o.held && (this.dirty(o) || o.saving !== null));
    if (unsaved !== this.told) {
      this.told = unsaved;
      this.bridge.unsaved(unsaved);
    }
    this.view = this.draw();
    this.listeners.forEach((l) => l());
  }

  /** Something typed that is not stored. Only white space is never stored, and leaves the stored text as it is. */
  private dirty = (o: Open) => o.text !== o.loaded && !blank(o.text);

  // --- the editor ---------------------------------------------------------------------------------------------------

  private start(id: string | null, text: string, loaded: string, fileUnder: string | null = null): Open {
    const o: Open = { serial: ++this.serial, id, text, loaded, notice: null, held: false, topics: [], suggestion: null, fileUnder, saving: null, timer: null, rev: 0, deletedElsewhere: false, askedAt: null };
    this.open = o;
    this.changed();
    return o;
  }

  /** False when the note on screen could not be saved: it stays, with the reason. */
  async openNote(id: string): Promise<boolean> {
    if (this.open?.id === id) return true;
    // Deleted, with Undo still offered: opening it takes the delete back, or the note would go while it is on screen.
    if (this.pending?.id === id) {
      await this.undo();
      return (this.open as Open | null)?.id === id;
    }
    // Being deleted right now: there is nothing to open.
    if (this.leaving.has(id)) return false;
    const turn = ++this.opening;
    if (!(await this.closeEditor()) || turn !== this.opening) return false;
    const r = await this.bridge.get(id).catch(() => null);
    if (turn !== this.opening || r?.status !== "ok") {
      if (turn === this.opening) void this.readList();
      return false;
    }
    void this.readTopics(this.start(id, r.note.body, r.note.body));
    return true;
  }

  async newNote(fileUnder: string | null = null): Promise<boolean> {
    const turn = ++this.opening;
    if (!(await this.closeEditor()) || turn !== this.opening) return false;
    this.start(null, "", "", fileUnder);
    return true;
  }

  type(text: string): void {
    const o = this.open;
    if (!o || o.text === text) return;
    o.text = text;
    o.rev += 1;
    o.held = false;
    if (o.notice === "savedAsNew" || (o.notice === "full" && !tooLong(text))) o.notice = null;
    this.later(o, AUTOSAVE_MS);
    this.changed();
  }

  private later(o: Open, ms: number): void {
    if (o.timer) clearTimeout(o.timer);
    o.timer = setTimeout(() => {
      o.timer = null;
      void this.save(o);
    }, ms);
  }

  /** Saves until nothing typed is left unsaved. One save at a time: a second caller waits, then sees to what is left. */
  private async save(o: Open): Promise<boolean> {
    while (o.saving) await o.saving;
    while (this.dirty(o)) {
      o.saving = this.saveOnce(o).finally(() => {
        o.saving = null;
      });
      this.changed();
      const saved = await o.saving;
      this.changed();
      if (!saved) return false;
    }
    return true;
  }

  private async saveOnce(o: Open): Promise<boolean> {
    const sent = o.text;
    if (tooLong(sent)) {
      o.notice = "full";
      return false;
    }
    let r: NoteResult;
    try {
      r = o.id === null ? await this.bridge.create(sent) : await this.bridge.save(o.id, o.loaded, sent);
    } catch {
      o.notice = "failed";
      // Unless typing has set an earlier save already.
      if (!o.timer) this.later(o, RETRY_MS);
      return false;
    }
    o.rev += 1;
    switch (r.status) {
      case "ok":
      case "unchanged":
      case "conflict": {
        const made = o.id === null;
        o.id = r.note.id;
        o.loaded = sent;
        o.held = false;
        o.notice = o.deletedElsewhere ? "savedAsNew" : null;
        o.deletedElsewhere = false;
        if (made && o.fileUnder) {
          await this.bridge.file(o.id, o.fileUnder).catch(() => null);
          o.fileUnder = null;
        }
        void this.readTopics(o);
        void this.readList();
        return true;
      }
      case "newer":
        // Typed since: leave the editor and `loaded`; the next save answers `conflict` and keeps both texts.
        if (o.text === sent) o.text = o.loaded = r.note.body;
        return true;
      case "missing":
        // Deleted on another computer while open: what is on screen becomes a new note.
        o.id = null;
        o.loaded = "";
        o.deletedElsewhere = true;
        return true;
      case "purged":
        // Its client was deleted, which wins over every edit: not kept, not saved again.
        this.drop(o);
        void this.readList();
        return true;
      case "full":
        o.notice = "full";
        return false;
      default:
        o.notice = "failed";
        return false;
    }
  }

  private drop(o: Open): void {
    if (o.timer) clearTimeout(o.timer);
    o.timer = null;
    o.text = o.loaded;
    if (this.open === o) this.open = null;
    this.changed();
  }

  /** The Notes page is left: saved now and sent now, and still here on return. */
  async leavePage(): Promise<void> {
    const o = this.open;
    if (!o) return;
    if ((await this.save(o)) && o.id) await this.bridge.editorClosed(o.id).catch(() => {});
    if (this.open === o && o.id === null && blank(o.text)) this.drop(o);
  }

  private async closeEditor(): Promise<boolean> {
    const o = this.open;
    if (!o) return true;
    if (!(await this.save(o))) return false;
    if (this.open === o) this.drop(o);
    if (o.id) void this.bridge.editorClosed(o.id).catch(() => {});
    return true;
  }

  // --- deleting -------------------------------------------------------------------------------------------------------

  /** After the question was answered. The note leaves the screen now and the database when Undo ends. */
  async deleteOpen(): Promise<void> {
    const o = this.open;
    if (!o) return;
    // A text that can't be saved (too long) doesn't stop the delete; Undo brings it back as it was.
    await this.save(o);
    if (this.open !== o) return;
    await this.endUndo();
    const entry = { id: o.id, seen: o.loaded, text: o.text };
    this.pending = { ...entry, timer: setTimeout(() => void this.endUndo(), UNDO_MS) };
    this.drop(o);
  }

  async undo(): Promise<void> {
    const p = this.pending;
    if (!p) return;
    const turn = ++this.opening;
    // The delete waits while the note on screen is saved; if that fails, the deleted note is back in the list.
    clearTimeout(p.timer);
    this.pending = null;
    this.changed();
    const closed = await this.closeEditor();
    if (!closed || turn !== this.opening) {
      // Never stored, so the list can't bring it back: keep offering Undo.
      if (p.id === null || p.text !== p.seen) this.pending = { ...p, timer: setTimeout(() => void this.endUndo(), UNDO_MS) };
      this.changed();
      return;
    }
    const o = this.start(p.id, p.text, p.seen);
    if (this.dirty(o)) this.later(o, AUTOSAVE_MS);
    if (o.id) void this.readTopics(o);
  }

  private async endUndo(): Promise<void> {
    const p = this.pending;
    if (!p) return;
    clearTimeout(p.timer);
    this.pending = null;
    const id = p.id;
    if (id !== null) {
      this.leaving.add(id);
      // Changed on another computer, or the delete failed: the note is still there and comes back in the list.
      await this.bridge.remove(id, p.seen).catch(() => null);
      this.leaving.delete(id);
      void this.readList();
    }
    this.changed();
  }

  /** The window is closing or an update starts. False: a note could not be saved, so the page must stay. */
  async finish(): Promise<boolean> {
    const o = this.open;
    const saved = !o || (await this.save(o));
    await this.endUndo();
    if (o?.id) await this.bridge.editorClosed(o.id).catch(() => {});
    if (!saved) {
      this.heldOpen += 1;
      if (this.open) this.open.held = true;
      // Says that nothing is unsaved, so the shell lets the next try through, until more typing (see `changed`).
      this.changed();
    }
    return saved;
  }

  // --- the list and other computers ----------------------------------------------------------------------------------

  search(query: string): void {
    this.query = query;
    this.changed();
    void this.readList();
  }

  /** Everything the page draws: when it opens, after a topic change and after a sync round. */
  async reload(): Promise<void> {
    await Promise.all([this.readList(), this.readAllTopics()]);
  }

  /** After a save, a delete or a search. Not the topics: that read is slow on a large library and would queue ahead of the next save. */
  private async readList(): Promise<void> {
    const turn = ++this.listing;
    const [list, waiting] = await Promise.all([this.bridge.list(this.query.trim() || null).catch(() => null), this.bridge.waiting().catch(() => null)]);
    if (turn !== this.listing) return;
    this.list = list ?? this.list;
    this.waiting = waiting ?? this.waiting;
    this.changed();
  }

  private async readAllTopics(): Promise<void> {
    const turn = ++this.listingTopics;
    const topics = await this.bridge.allTopics().catch(() => null);
    if (turn !== this.listingTopics || !topics) return;
    this.topics = topics;
    this.changed();
  }

  /** A sync round changed or removed these notes. */
  async changedElsewhere(ids: string[]): Promise<void> {
    void this.reload();
    const o = this.open;
    if (o?.id && ids.includes(o.id)) await this.reread(o);
  }

  private async reread(o: Open): Promise<void> {
    for (;;) {
      // Something typed: the save sees to it, and keeps both texts.
      if (this.open !== o || !o.id || o.saving || o.text !== o.loaded) return;
      const rev = o.rev;
      const r = await this.bridge.get(o.id).catch(() => null);
      if (this.open !== o || !r) return;
      if (rev !== o.rev) continue;
      if (r.status === "ok") {
        o.text = o.loaded = r.note.body;
        o.rev += 1;
        this.changed();
        void this.readTopics(o);
      } else if (r.status === "missing" || r.status === "purged") {
        this.drop(o);
      }
      return;
    }
  }

  // --- topics ----------------------------------------------------------------------------------------------------------

  private async readTopics(o: Open): Promise<void> {
    const id = o.id;
    if (!id) return;
    const topics = await this.bridge.topics(id).catch(() => null);
    if (this.open !== o || o.id !== id || !topics) return;
    o.topics = topics;
    if (topics.length > 0) o.suggestion = null;
    this.changed();
    if (topics.length > 0) return;
    const words = o.text.split(/\s+/).filter(Boolean).length;
    if (words < SUGGEST_WORDS || (o.askedAt !== null && Math.abs(words - o.askedAt) < SUGGEST_WORDS)) return;
    o.askedAt = words;
    // Core answers none for a short note, and once "Leave unfiled" was chosen.
    const suggestion = await this.bridge.suggest(id).catch(() => null);
    if (this.open !== o || o.id !== id || o.askedAt !== words || o.topics.length > 0) return;
    o.suggestion = suggestion;
    this.changed();
  }

  /** The open note, saved, so it has an id to file. Null when there is nothing to file yet. */
  private async ready(): Promise<(Open & { id: string }) | null> {
    const o = this.open;
    if (!o || !(await this.save(o)) || this.open !== o || !o.id) return null;
    return o as Open & { id: string };
  }

  private async onTopics(work: (id: string) => Promise<NoteResult>): Promise<void> {
    const o = await this.ready();
    if (!o) return;
    const r = await work(o.id).catch(() => null);
    if (!r && this.open === o) o.notice = "failed";
    o.rev += 1;
    o.suggestion = null;
    // An answer still on its way is for before this choice.
    o.askedAt = -SUGGEST_WORDS;
    await this.readTopics(o);
    this.changed();
    void this.reload();
  }

  file = (topicKey: string) => this.onTopics((id) => this.bridge.file(id, topicKey));
  unfile = (topicKey: string) => this.onTopics((id) => this.bridge.unfile(id, topicKey));
  leaveUnfiled = () => this.onTopics((id) => this.bridge.leaveUnfiled(id));
  createTopic = (name: string) => this.onTopics((id) => this.bridge.createTopic(id, name));
}

// --- what the page draws ------------------------------------------------------------------------------------------------

export interface NoteGroup {
  /** Null: Unfiled. */
  topic: TopicRefView | null;
  notes: NoteSummaryView[];
}

/** Unfiled first, then a group for each topic, in the order of the Topics page. A note under two topics is in both. A note whose topics are
 *  not in the list shows as unfiled, so none is ever hidden. */
export function noteGroups(list: NoteSummaryView[], topics: TopicListItemView[]): NoteGroup[] {
  const known = new Set(topics.map((x) => x.topic.key));
  const groups: NoteGroup[] = [
    { topic: null, notes: list.filter((n) => !n.topicKeys.some((k) => known.has(k))) },
    ...topics.map((x) => ({ topic: x.topic, notes: list.filter((n) => n.topicKeys.includes(x.topic.key)) })),
  ];
  return groups.filter((g) => g.notes.length > 0);
}

const plain = (name: string) => name.trim().replace(/\s+/g, " ").toLocaleLowerCase();
/** The topic a new name would repeat, ignoring capitals and spaces, as core does. */
export const topicNamed = (name: string, topics: TopicListItemView[]): TopicRefView | null =>
  topics.find((x) => plain(x.topic.name) === plain(name))?.topic ?? null;
/** The topics a name typed in Choose matches. */
export const topicsMatching = (typed: string, topics: TopicListItemView[]): TopicRefView[] =>
  topics.map((x) => x.topic).filter((x) => plain(x.name).includes(plain(typed)));

/** The first line, as the delete question names the note. */
export const firstLine = (text: string): string => text.split("\n").map((l) => l.trim()).find((l) => l !== "") ?? "";

export type { NoteTextView };
