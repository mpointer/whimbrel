// The Notes page (issue 1402): the list by topic, with search, and the note being written. What is saved, and when, is desk.ts's.

import { useEffect, useRef, useState } from "react";
import type { NoteSummaryView } from "../generated/types";
import { t, useL10n } from "../l10n";
import { shortDate, timeLabel } from "../library/rows";
import { WButton, WConfirmDialog, WEmptyState, WInlineConfirm, WNoticeBox } from "../system";
import { clientRetireDevice } from "../api";
import { removeDeviceConfirmLine } from "../topics/clientControlsModel";
import { firstLine, noteGroups, type Editor } from "./desk";
import { newNote, notesDesk, useDesk } from "./notes";
import { TopicLine } from "./TopicLine";
import "./notes.css";

const NEW_NOTE = "notes-new";
const TITLE_MAX = 60;

/** Today's notes by the time, older ones by the day. */
function when(ms: number, locale: string): string {
  const now = new Date();
  return new Date(ms).toDateString() === now.toDateString() ? timeLabel(ms, locale) : shortDate(ms, now, locale);
}

export function NoteRow({ note, selected, onOpen }: { note: NoteSummaryView; selected?: boolean; onOpen: () => void }) {
  const { locale } = useL10n();
  return (
    <button type="button" className={selected ? "topic-row topic-row--active" : "topic-row"} aria-current={selected ? "true" : undefined} onClick={onOpen}>
      <span className="row-title note-row-line">{note.title || t("Note")}</span>
      {note.preview ? <span className="muted small note-row-line">{note.preview}</span> : null}
      <span className="muted small">
        {when(note.editedMs, locale)}
        {note.conflictOf ? <span className="note-row-copy">{t("Conflict copy")}</span> : null}
      </span>
    </button>
  );
}

export function NotesView() {
  const desk = useDesk();
  useEffect(() => {
    void notesDesk.reload();
    const { editor } = notesDesk.snapshot();
    // Back on the page: the note may have changed on another computer meanwhile.
    if (editor?.id) void notesDesk.changedElsewhere([editor.id]);
    return () => void notesDesk.leavePage();
  }, []);

  const groups = noteGroups(desk.list ?? [], desk.topics);
  return (
    <div className="topics rt notes">
      <div className="topics-list">
        <div className="notes-tools">
          <WButton id={NEW_NOTE} variant="primary" onClick={() => newNote()}>
            {t("New note")}
          </WButton>
          <input
            className="input"
            type="search"
            value={desk.query}
            aria-label={t("Search notes")}
            placeholder={t("Search notes")}
            onChange={(e) => notesDesk.search(e.target.value)}
          />
        </div>
        {desk.deleted ? (
          <div className="notes-undo">
            <span role="status">{t("Note deleted")}</span>
            <WButton onClick={() => void notesDesk.undo()}>{t("Undo")}</WButton>
          </div>
        ) : null}
        <Waiting />
        <nav aria-label={t("Notes")}>
          {groups.map((g) => (
            <section key={g.topic?.key ?? ""}>
              <h2 className="section-label">{g.topic?.name ?? t("Unfiled")}</h2>
              <ul>
                {g.notes.map((n) => (
                  <li key={n.id}>
                    <NoteRow note={n} selected={n.id === desk.editor?.id} onOpen={() => void notesDesk.openNote(n.id)} />
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </nav>
        {desk.list && groups.length === 0 && desk.query.trim() ? <p className="muted">{t("No notes match your search")}</p> : null}
      </div>
      <section className="topics-page">
        {desk.editor ? (
          <NoteEditor key={desk.editor.serial} editor={desk.editor} />
        ) : desk.list && desk.list.length === 0 && !desk.query.trim() ? (
          <WEmptyState icon="notes" title={t("No notes yet")} titleLevel={2} actionLabel={t("New note")} onAction={() => newNote()} />
        ) : null}
      </section>
    </div>
  );
}

function NoteEditor({ editor }: { editor: Editor }) {
  const [asking, setAsking] = useState(false);
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => field.current?.focus(), []);
  const title = firstLine(editor.text);
  const named = title.length > TITLE_MAX ? `${title.slice(0, TITLE_MAX)}…` : title || t("Note");
  return (
    <article className="note-editor">
      <textarea
        ref={field}
        className="input note-text"
        value={editor.text}
        aria-label={t("Note")}
        placeholder={t("Write a note")}
        onChange={(e) => notesDesk.type(e.target.value)}
      />
      {editor.notice === "full" ? <WNoticeBox tone="error">{t("This note is full. Start a new note to keep writing.")}</WNoticeBox> : null}
      {editor.notice === "failed" ? <WNoticeBox tone="error">{t("This note could not be saved. Your text is still here.")}</WNoticeBox> : null}
      {editor.held ? <WNoticeBox tone="error">{t("Whimbrel stayed open because this note is not saved. If you close it again, the unsaved text is lost.")}</WNoticeBox> : null}
      {editor.notice === "savedAsNew" ? <WNoticeBox tone="info">{t("This note was deleted. Your text was saved as a new note.")}</WNoticeBox> : null}
      {editor.id ? <TopicLine editor={editor} /> : null}
      {editor.id || editor.text.trim() ? (
        <div className="toolbar">
          <WButton onClick={() => setAsking(true)}>{t("Delete note")}</WButton>
        </div>
      ) : null}
      {asking ? (
        <WConfirmDialog
          title={t('Delete "{title}"? It will be removed from all your computers.', { title: named })}
          confirmLabel={t("Delete note")}
          cancelLabel={t("Cancel")}
          onCancel={() => setAsking(false)}
          onConfirm={() => {
            setAsking(false);
            // The editor goes with the note: focus moves to a button that stays.
            void notesDesk.deleteOpen().then(() => requestAnimationFrame(() => document.getElementById(NEW_NOTE)?.focus()));
          }}
        />
      ) : null}
    </article>
  );
}

/** Only while sync is held back: which devices need an update, each with a way to stop waiting for one that is gone. */
function Waiting() {
  const { waiting } = useDesk();
  const { locale } = useL10n();
  const [asking, setAsking] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  if (waiting.length === 0) return null;
  const devices = new Intl.ListFormat(locale, { type: "conjunction" }).format(waiting.map((d) => d.name));
  return (
    <div className="notes-waiting">
      <p className="muted small">{t("Notes are not syncing yet. Update Whimbrel on {devices}.", { devices })}</p>
      {waiting.map((d) =>
        asking === d.id ? (
          <WInlineConfirm
            key={d.id}
            question={removeDeviceConfirmLine()}
            confirmLabel={t("Remove")}
            busy={busy}
            onCancel={() => setAsking(null)}
            onConfirm={() => {
              setBusy(true);
              // A device no longer listed is an answer too: the list is read again either way.
              void clientRetireDevice(d.id)
                .catch(() => null)
                .then(() => notesDesk.reload())
                .finally(() => {
                  setBusy(false);
                  setAsking(null);
                });
            }}
            returnFocusTo={`notes-wait-${d.id}`}
          />
        ) : (
          <div key={d.id} className="notes-waiting-device">
            {waiting.length > 1 ? <span className="small">{d.name}</span> : null}
            <WButton id={`notes-wait-${d.id}`} aria-label={`${t("Remove this device")}: ${d.name}`} onClick={() => setAsking(d.id)}>
              {t("Remove this device")}
            </WButton>
          </div>
        ),
      )}
    </div>
  );
}
