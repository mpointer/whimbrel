// The Clients tab of Home: the tabs and two buttons at the top of both tabs, the next meeting line, and one row per
// client or topic on a two week lane (docs/ui-redesign/mockups/client-threads).

import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { clientThreads, clientThreadsEnabled } from "../../api";
import type { ClientThreadsView, ThreadMarkView, ThreadRowView } from "../../generated/types";
import { useL10n } from "../../l10n";
import { refreshWorkWord, useWorkWord } from "../../useWorkWord";
import { manyTitle, workHeading, workLoadError, type WorkWord } from "../../workWord";
import type { Selection } from "../../library/Detail";
import { openTopic } from "../../topics/TopicChip";
import { WButton, WErrorState, WIcon, WLoadingState } from "../../system";
import { openNote, useNotesOn } from "../../notes/notes";
import { ClientOpened } from "./ClientOpened";
import { FoldButton, THREADS_SECTION, useClosedSections } from "./closedSections";
import {
  arrowStep,
  kindLabel,
  lanePosition,
  markKindName,
  markName,
  MARK_KINDS,
  pinnedFirst,
  pinnedKeys,
  placeMarks,
  rememberPins,
  rowSentence,
  shortDay,
  statusText,
  threadsWindow,
  VISIBLE_ROWS,
  type HomeTab,
} from "./threadsModel";

// Kept between visits, so Home draws what it had last while it reads again.
let lastEnabled = false;
let lastRead: ClientThreadsView | null = null;

/** Whether the client threads switch is on. On since 0.9.103; off, Home is as it was. */
export function useClientThreadsEnabled(): boolean {
  const [on, setOn] = useState(lastEnabled);
  useEffect(() => {
    let live = true;
    Promise.resolve()
      .then(clientThreadsEnabled)
      .then(
      (value) => {
        lastEnabled = value === true;
        if (live) setOn(lastEnabled);
      },
      () => {},
    );
    return () => {
      live = false;
    };
  }, []);
  return on;
}

export function HomeTopBar({
  tab,
  onTab,
  onStartRecording,
  startDisabled,
  onAsk,
  onNewNote,
}: {
  tab: HomeTab;
  onTab: (tab: HomeTab) => void;
  onStartRecording: () => void;
  startDisabled: boolean;
  onAsk: () => void;
  /** Null while notes are off. */
  onNewNote: (() => void) | null;
}) {
  const { t } = useL10n();
  const clients = manyTitle(useWorkWord(true));
  const tabs: [HomeTab, string][] = [
    ["clients", clients],
    ["today", t("Today")],
  ];
  const keys = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const other = tab === "clients" ? "today" : "clients";
    onTab(other);
    e.currentTarget.querySelector<HTMLButtonElement>(`[data-tab="${other}"]`)?.focus();
  };
  return (
    <div className="th-top">
      <div className="th-tabs" role="tablist" aria-label={`${clients}, ${t("Today")}`} onKeyDown={keys}>
        {tabs.map(([id, label]) => (
          <button key={id} type="button" role="tab" data-tab={id} aria-selected={tab === id} tabIndex={tab === id ? 0 : -1} onClick={() => onTab(id)}>
            {label}
          </button>
        ))}
      </div>
      <div className="th-top-actions">
        <WButton disabled={startDisabled} onClick={onStartRecording}>
          {t("Start recording")}
        </WButton>
        <WButton onClick={onAsk}>{t("Ask about this window")}</WButton>
        {onNewNote ? <WButton onClick={onNewNote}>{t("New note")}</WButton> : null}
      </div>
    </div>
  );
}

const SHAPES: Record<ThreadMarkView["kind"], React.ReactNode> = {
  meeting: <circle cx="9" cy="9" r="6" fill="var(--color-background-card)" stroke="currentColor" strokeWidth="2.5" />,
  screen_work: <rect x="3" y="5" width="12" height="8" rx="2" fill="currentColor" />,
  email: (
    <>
      <rect x="2" y="4" width="14" height="10" rx="1.5" fill="var(--color-background-card)" stroke="currentColor" strokeWidth="2" />
      <path d="M3 5.5l6 4.5 6-4.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
    </>
  ),
  note: (
    <>
      <path d="M4 2h7l4 4v10H4z" fill="var(--color-background-card)" stroke="currentColor" strokeWidth="2" />
      <path d="M7 9h5M7 12h5" stroke="currentColor" strokeWidth="1.6" />
    </>
  ),
  next_meeting: (
    <>
      <circle cx="9" cy="9" r="7.5" fill="currentColor" />
      <circle cx="9" cy="9" r="2.6" fill="var(--color-background-card)" />
    </>
  ),
  due: (
    <>
      <path d="M9 0l9 9-9 9-9-9z" fill="currentColor" />
      <path d="M9 4.6v5M9 12.2v1.6" stroke="var(--color-background-card)" strokeWidth="2.2" />
    </>
  ),
};

export const MarkShape = ({ kind }: { kind: ThreadMarkView["kind"] }) => (
  <svg viewBox="0 0 18 18" aria-hidden="true" focusable="false">
    {SHAPES[kind]}
  </svg>
);

const isRightToLeft = (el: Element) => getComputedStyle(el).direction === "rtl";

function Row({
  row,
  word,
  now,
  open,
  pinned,
  onToggle,
  onPin,
  onOpenTarget,
  onShowOnly,
  briefFor,
  onChanged,
}: {
  row: ThreadRowView;
  word: WorkWord;
  now: number;
  open: boolean;
  pinned: boolean;
  onToggle: () => void;
  onPin: () => void;
  onOpenTarget: (target: Selection) => void;
  onShowOnly: () => void;
  briefFor: (eventId: string) => (() => void) | null;
  onChanged: () => void;
}) {
  const { t, locale } = useL10n();
  const main = useRef<HTMLButtonElement>(null);
  const marks = useRef<(HTMLButtonElement | null)[]>([]);
  const [menu, setMenu] = useState(false);
  // With notes off a note leaves no trace, its mark included.
  const notesOn = useNotesOn();
  const placed = placeMarks(notesOn ? row.marks : row.marks.filter((m) => m.kind !== "note"), now);
  const kind = kindLabel(row.kind, word);
  const openPage = () => openTopic(row.topic.topicId);

  // One click anywhere on the row opens or closes it; the second click of a double-click does nothing, so the row
  // stays as the first left it while the page opens.
  const click = (e: MouseEvent) => {
    if (e.detail < 2) onToggle();
  };
  const keys = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      if (document.activeElement !== main.current) main.current?.focus();
      else if (open) onToggle();
      return;
    }
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const step = arrowStep(e.key, isRightToLeft(e.currentTarget));
    const at = marks.current.indexOf(document.activeElement as HTMLButtonElement);
    // Marks the narrow window hides take no focus, so go on until one does.
    for (let i = at < 0 ? (step > 0 ? 0 : placed.length - 1) : at + step; i >= 0 && i < placed.length; i += step) {
      marks.current[i]?.focus();
      if (document.activeElement === marks.current[i]) return;
    }
  };
  const tone = (mark: ThreadMarkView) => (mark.kind === "due" ? (mark.tone ?? "later") : undefined);

  return (
    <li className="th-client" data-status={row.status}>
      {/* The pointer target is the whole row; the keyboard and a screen reader use the name button. */}
      <div
        className="th-client-row"
        onKeyDown={keys}
        onClick={click}
        onDoubleClick={openPage}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu(true);
        }}
      >
        <button ref={main} type="button" className="th-client-name" aria-expanded={open} aria-label={rowSentence(row, locale, now)}>
          <WIcon name="chevron" size={14} />
          <span>
            <span className="th-client-title">{row.topic.name}</span>
            {kind ? <small>{kind}</small> : null}
            {row.excluded ? <small className="th-client-badge">{t("Not sent to hosted AI")}</small> : null}
          </span>
        </button>
        <div className="th-lane">
          <i className="th-lane-today" />
          {placed.map((p, i) => (
            <button
              key={`${p.mark.kind}-${p.mark.day}-${i}`}
              ref={(el) => {
                marks.current[i] = el;
              }}
              type="button"
              tabIndex={-1}
              className="th-mark"
              data-kind={p.mark.kind}
              data-tone={tone(p.mark)}
              data-narrow={p.narrow}
              style={{ insetInlineStart: `calc(${lanePosition(p.offset)}% + ${p.nudge * 24}px)` }}
              aria-label={markName(p.mark, locale)}
              title={markName(p.mark, locale)}
              aria-disabled={p.mark.open || p.mark.noteId ? undefined : true}
              onClick={(e) => {
                // A mark keeps its own click.
                e.stopPropagation();
                if (p.mark.noteId) openNote(p.mark.noteId);
                else if (p.mark.open) onOpenTarget(p.mark.open);
              }}
              onDoubleClick={(e) => e.stopPropagation()}
            >
              <MarkShape kind={p.mark.kind} />
              {p.mark.count > 1 ? <span className="th-mark-count">{p.mark.count}</span> : null}
            </button>
          ))}
        </div>
        <span className="th-client-status" data-status={row.status}>
          {statusText(row, locale, now)}
        </span>
      </div>
      {menu ? (
        <div
          className="th-client-menu"
          role="menu"
          onBlur={(e) => !e.currentTarget.contains(e.relatedTarget) && setMenu(false)}
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            setMenu(false);
            main.current?.focus();
          }}
        >
          <button
            type="button"
            role="menuitem"
            autoFocus
            onClick={() => {
              setMenu(false);
              onPin();
              main.current?.focus();
            }}
          >
            {pinned ? t("Unpin") : t("Pin to top")}
          </button>
        </div>
      ) : null}
      {open ? (
        // Escape anywhere inside, with no date or reason panel open, closes the row and returns to it.
        <div
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            main.current?.focus();
            onToggle();
          }}
        >
          <ClientOpened row={row} now={now} actions={{ onOpenTarget, onOpenPage: openPage, onShowOnly, briefFor, onChanged }} />
        </div>
      ) : null}
    </li>
  );
}

/** `changed` is anything Today reads again for (its schedule: each minute, on focus, after a calendar round and a recording). */
export function useClientThreads(
  now: number,
  changed: unknown,
  wanted: boolean,
): { read: ClientThreadsView | null; failed: boolean; retry: () => void } {
  const [read, setRead] = useState(lastRead);
  const [failed, setFailed] = useState(false);
  const clock = useRef(now);
  clock.current = now;
  const asked = useRef(0);
  const load = useCallback(() => {
    // Two reads can overlap: only the newest answer counts.
    const mine = ++asked.current;
    refreshWorkWord();
    const { start, end } = threadsWindow(clock.current);
    clientThreads(start, end).then(
      (next) => {
        if (mine !== asked.current) return;
        lastRead = next;
        setRead(next);
        setFailed(false);
      },
      () => mine === asked.current && setFailed(true),
    );
  }, []);
  const day = new Date(now).toDateString();
  useEffect(() => {
    if (!wanted) return;
    load();
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, [load, day, changed, wanted]);
  return { read, failed, retry: load };
}

export function ClientThreadList({
  read,
  failed,
  retry,
  now,
  onOpenTarget,
  only,
  onShowOnly,
  briefFor,
  firstUse,
}: {
  read: ClientThreadsView | null;
  failed: boolean;
  retry: () => void;
  now: number;
  onOpenTarget: (target: Selection) => void;
  /** The one client shown, or null for everyone. */
  only: number | null;
  onShowOnly: (row: ThreadRowView) => void;
  briefFor: (eventId: string) => (() => void) | null;
  /** Takes the place of the list until a topic is named; it calls `onNamed` when the person names one. */
  firstUse: (onNamed: () => void) => ReactNode;
}) {
  const { t, locale } = useL10n();
  const [openId, setOpenId] = useState<number | null>(only);
  const [all, setAll] = useState(false);
  const [pins, setPins] = useState(pinnedKeys);
  const word = useWorkWord(true);
  const notesOn = useNotesOn();
  const folds = useClosedSections();
  // The first topic named here brings the list: the keyboard goes to its heading. A topic that comes in by sync moves nothing.
  const heading = useRef<HTMLHeadingElement>(null);
  const namedHere = useRef(false);
  const hasList = read != null && read.namedTopics > 0;
  useEffect(() => {
    if (!hasList || !namedHere.current) return;
    namedHere.current = false;
    heading.current?.querySelector("button")?.focus();
  }, [hasList]);
  if (!read) {
    return failed ? <WErrorState title={workLoadError(word)} onAction={retry} /> : <WLoadingState title={t("Loading…")} />;
  }
  if (read.namedTopics === 0) {
    const onNamed = () => {
      namedHere.current = true;
      retry();
    };
    return <>{firstUse(onNamed)}</>;
  }
  const rows = pinnedFirst(only == null ? read.rows : read.rows.filter((r) => r.topic.topicId === only), pins);
  const shown = all ? rows : rows.slice(0, VISIBLE_ROWS);
  const overdue = read.rows.reduce((n, r) => n + r.overdue, 0);
  const togglePin = (key: string) => {
    const next = pins.includes(key) ? pins.filter((k) => k !== key) : [...pins, key];
    rememberPins(next);
    setPins(next);
  };
  // One client chosen with "Show only this client" always shows.
  const closed = only == null && folds.isClosed(THREADS_SECTION);
  const edge = (offset: number) => {
    const d = new Date(now);
    d.setDate(d.getDate() + offset);
    return shortDay(d, locale);
  };
  return (
    <section className="th-clients" aria-labelledby="th-clients-head">
      <h2 ref={heading} id="th-clients-head" className="th-clients-head">
        {only == null ? <FoldButton words={workHeading(word)} closed={closed} onToggle={() => folds.toggle(THREADS_SECTION)} /> : workHeading(word)}
        <small>
          {only != null ? (rows[0]?.topic.name ?? "") : t("{count} open", { count: read.rows.length })}
          {only == null && overdue > 0 ? (
            <>
              {", "}
              <b className="th-overdue">{t("{count} overdue", { count: overdue })}</b>
            </>
          ) : null}
        </small>
      </h2>
      {failed ? (
        <p role="alert" className="th-quiet">
          {workLoadError(word)}
        </p>
      ) : null}
      <div className="th-grid" hidden={closed}>
        <div className="th-grid-head" aria-hidden="true">
          <span>{t("Name")}</span>
          <span className="th-lane-head">
            <span title={edge(-7)}>{t("Last week")}</span>
            <b>{t("Today")}</b>
            <span title={edge(7)}>{t("Next week")}</span>
          </span>
          <span>{t("Status")}</span>
        </div>
        <ul>
          {shown.map((row) => (
            <Row
              key={row.topic.topicId}
              row={row}
              word={word}
              now={now}
              open={openId === row.topic.topicId}
              pinned={pins.includes(row.topic.key)}
              onToggle={() => setOpenId((id) => (id === row.topic.topicId ? null : row.topic.topicId))}
              onPin={() => togglePin(row.topic.key)}
              onOpenTarget={onOpenTarget}
              onShowOnly={() => onShowOnly(row)}
              briefFor={briefFor}
              onChanged={retry}
            />
          ))}
        </ul>
      </div>
      {!closed && rows.length > VISIBLE_ROWS ? (
        <WButton variant="quiet" aria-expanded={all} onClick={() => setAll(!all)}>
          {all ? t("Show less") : t("Show all")}
        </WButton>
      ) : null}
      <div className="th-key" hidden={closed}>
        {MARK_KINDS.filter((kind) => notesOn || kind !== "note").map((kind) => (
          <span key={kind}>
            <MarkShape kind={kind} />
            {markKindName(kind)}
          </span>
        ))}
      </div>
    </section>
  );
}

/** For tests: forget what was read. */
export function resetClientThreadsCache(): void {
  lastEnabled = false;
  lastRead = null;
}
