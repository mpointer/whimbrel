// "Recent notes" under the client threads (issue 1403): the notes edited last, as on the Mac. Only with notes on.

import { useEffect, useState } from "react";
import { noteList } from "../../api";
import type { NoteSummaryView } from "../../generated/types";
import { useL10n } from "../../l10n";
import { openNote, useDesk, useNotesOn } from "../../notes/notes";
import { FoldButton, NOTES_SECTION, useClosedSections } from "./closedSections";
import { shortDay } from "./threadsModel";

const SHOWN = 5;

export function recentNotes(notes: NoteSummaryView[], only: string | null, deleted: string | null = null): NoteSummaryView[] {
  return notes
    .filter((n) => n.id !== deleted && (only == null || n.topicKeys.includes(only)))
    .sort((a, b) => b.editedMs - a.editedMs)
    .slice(0, SHOWN);
}

/** `only` is the chosen client's topic key; `changed` the notes desk's list, new after every save, delete and sync round.
 *  A read that fails keeps what was read before. */
export function RecentNotes({ only, now, changed }: { only: string | null; now: number; changed: unknown }) {
  const { t, locale } = useL10n();
  const on = useNotesOn();
  // A note whose delete can still be undone is gone as far as the person can tell.
  const deleted = useDesk().deleted?.id ?? null;
  const [notes, setNotes] = useState<NoteSummaryView[]>([]);
  const folds = useClosedSections();
  const closed = folds.isClosed(NOTES_SECTION);
  useEffect(() => {
    if (!on) return;
    let live = true;
    const load = () =>
      void noteList(null).then(
        (read) => live && setNotes(read),
        () => {},
      );
    load();
    window.addEventListener("focus", load);
    return () => {
      live = false;
      window.removeEventListener("focus", load);
    };
  }, [on, changed]);
  const shown = on ? recentNotes(notes, only, deleted) : [];
  if (shown.length === 0) return null;
  const day = (ms: number) => (new Date(ms).toDateString() === new Date(now).toDateString() ? t("Today") : shortDay(new Date(ms), locale));
  return (
    <section className="th-recent-notes" aria-labelledby="th-notes-head">
      <h2 id="th-notes-head" className="th-clients-head">
        <FoldButton words={t("Recent notes")} closed={closed} count={shown.length} onToggle={() => folds.toggle(NOTES_SECTION)} />
      </h2>
      <ul hidden={closed}>
        {shown.map((n) => (
          <li key={n.id}>
            <button type="button" onClick={() => openNote(n.id)}>
              <span>{n.title || t("Note")}</span>
              <small>{day(n.editedMs)}</small>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
