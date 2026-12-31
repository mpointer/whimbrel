// A topic page's Notes section: its notes, newest edit first, and New note, already filed there.

import { useEffect, useState } from "react";
import { topicNotes } from "../api";
import type { TopicNotesView, TopicRefView } from "../generated/types";
import { t } from "../l10n";
import { WButton } from "../system";
import { NoteRow } from "./NotesView";
import { newNote, openNote, useDesk, useNotesOn } from "./notes";
import "./notes.css";

const FIRST = 20;
const ALL = 1_000;

export function TopicNotes({ topic }: { topic: TopicRefView }) {
  return useNotesOn() ? <Section topic={topic} /> : null;
}

function Section({ topic }: { topic: TopicRefView }) {
  const [view, setView] = useState<TopicNotesView>({ notes: [], total: 0 });
  const [limit, setLimit] = useState(FIRST);
  // The desk's list is read again after each save, delete and sync round: so is this one.
  const { list, deleted } = useDesk();
  useEffect(() => {
    let live = true;
    topicNotes(topic.topicId, limit).then((v) => live && setView(v), () => {});
    return () => {
      live = false;
    };
  }, [topic.topicId, limit, list]);
  const more = limit === FIRST && view.notes.length < view.total;
  const notes = view.notes.filter((n) => n.id !== deleted?.id);
  return (
    <section className="field">
      <h3 className="section-label">{t("Notes")}</h3>
      {notes.length > 0 ? (
        <ul className="topic-notes">
          {notes.map((n) => (
            <li key={n.id}>
              <NoteRow note={n} onOpen={() => openNote(n.id)} />
            </li>
          ))}
        </ul>
      ) : null}
      <div className="toolbar">
        <WButton onClick={() => newNote(topic.key)}>{t("New note")}</WButton>
        {more ? <WButton onClick={() => setLimit(ALL)}>{t("More")}</WButton> : null}
      </div>
    </section>
  );
}
