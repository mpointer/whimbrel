// The app's one notes desk, joined to the shell, and whether notes show at all. Off in every release until notes are finished on every
// system: then there is no sidebar item, no shortcut, no topic section and no word of notes.

import { useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  noteCreate,
  noteCreateTopicAndFile,
  noteDelete,
  noteEditorClosed,
  noteFile,
  noteGet,
  noteLeaveUnfiled,
  noteList,
  noteSave,
  notesEnabled,
  notesSavedNow,
  notesUnsaved,
  noteSuggestTopic,
  notesWaitingDevices,
  noteTopics,
  noteUnfile,
  topicsPageList,
} from "../api";
import { setSaver } from "./beforeLeaving";
import { NotesDesk, type DeskView } from "./desk";

export const notesDesk = new NotesDesk({
  create: noteCreate,
  save: noteSave,
  get: noteGet,
  list: noteList,
  remove: noteDelete,
  editorClosed: noteEditorClosed,
  topics: noteTopics,
  allTopics: topicsPageList,
  file: noteFile,
  unfile: noteUnfile,
  suggest: noteSuggestTopic,
  leaveUnfiled: noteLeaveUnfiled,
  createTopic: noteCreateTopicAndFile,
  waiting: notesWaitingDevices,
  unsaved: (unsaved) => void notesUnsaved(unsaved).catch(() => {}),
});

let on = false;
const listeners = new Set<() => void>();
const setOn = (next: boolean) => {
  on = next;
  listeners.forEach((l) => l());
};
export const useNotesOn = (): boolean => useSyncExternalStore((l) => (listeners.add(l), () => listeners.delete(l)), () => on, () => on);
export const useDesk = (): DeskView => useSyncExternalStore(notesDesk.subscribe, notesDesk.snapshot, notesDesk.snapshot);

/** Bumped when something asks for the Notes page to be shown (a citation, New note, a note that could not be saved on closing). */
let request = 0;
const requests = new Set<() => void>();
const show = () => {
  request += 1;
  requests.forEach((l) => l());
};
export const useNotesRequest = (): number => useSyncExternalStore((l) => (requests.add(l), () => requests.delete(l)), () => request, () => request);

/** Shows the Notes page on this note. */
export function openNote(id: string): void {
  show();
  void notesDesk.openNote(id);
}

/** Shows the Notes page on an empty note, filed under `topicKey` as soon as something is typed. */
export function newNote(topicKey: string | null = null): void {
  show();
  void notesDesk.newNote(topicKey);
}

/** Called once by the main window. Reads the switch and, when it is on, listens to the shell. */
export function startNotes(): () => void {
  let live = true;
  const stops: Promise<() => void>[] = [];
  notesEnabled().then(
    (enabled) => {
      if (!live || enabled !== true) return;
      setOn(true);
      setSaver(() => finish());
      stops.push(
        listen<number>("notes-save-now", (event) => void finish().then((saved) => notesSavedNow(event.payload, saved)).catch(() => {})),
        listen<string[]>("notes-changed", (event) => void notesDesk.changedElsewhere(event.payload)),
      );
    },
    () => {},
  );
  return () => {
    live = false;
    setOn(false);
    setSaver(null);
    stops.forEach((s) => void s.then((stop) => stop()));
  };
}

async function finish(): Promise<boolean> {
  const saved = await notesDesk.finish();
  if (!saved) show();
  return saved;
}
