// One client, opened below its row: what you owe and what is owed to you, with the step actions, then the next meeting,
// the last contact and the way to its page.

import { useCallback, useEffect, useRef, useState } from "react";
import { clientThreadDetail, topicStepAction } from "../../api";
import type { ClientThreadDetailView, StepActionInput, ThreadItemView, ThreadRowView } from "../../generated/types";
import { useL10n } from "../../l10n";
import { useWorkWord } from "../../useWorkWord";
import { showOnlyTitle, workLoadError } from "../../workWord";
import type { Selection } from "../../library/Detail";
import { WButton } from "../../system";
import { localDate, shortDay } from "./threadsModel";

export interface OpenedActions {
  onOpenTarget: (target: Selection) => void;
  onOpenPage: () => void;
  onShowOnly: () => void;
  /** Opens a meeting brief by the event's key, when that event has one. */
  briefFor: (eventId: string) => (() => void) | null;
  /** The list reads again, so the row's counts and word follow a change. */
  onChanged: () => void;
}

export function ClientOpened({ row, now, actions }: { row: ThreadRowView; now: number; actions: OpenedActions }) {
  const { t, locale } = useL10n();
  const word = useWorkWord(true);
  const [read, setRead] = useState<ClientThreadDetailView | null>(null);
  const [failed, setFailed] = useState(false);
  const [actionFailed, setActionFailed] = useState(false);
  const asked = useRef(0);
  const load = useCallback(() => {
    const mine = ++asked.current;
    clientThreadDetail(row.topic.topicId).then(
      (next) => {
        if (mine !== asked.current) return;
        setRead(next);
        // Null: the topic is gone. Say so rather than load forever.
        setFailed(next == null);
      },
      () => mine === asked.current && setFailed(true),
    );
  }, [row.topic.topicId]);
  // `row` is a new object each time the list is read, so the items follow it.
  useEffect(load, [load, row]);
  // Confirm removes its own button, and the item may move: focus stays on that item's "Change date".
  const list = useRef<HTMLDivElement>(null);
  const confirmed = useRef<string | null>(null);
  // Only until the person does something else: a later read must not pull focus, or the page, back to the item.
  useEffect(() => {
    const forget = () => {
      confirmed.current = null;
    };
    document.addEventListener("pointerdown", forget, true);
    document.addEventListener("keydown", forget, true);
    return () => {
      document.removeEventListener("pointerdown", forget, true);
      document.removeEventListener("keydown", forget, true);
    };
  }, []);
  useEffect(() => {
    const key = confirmed.current;
    if (!key || (document.activeElement && document.activeElement !== document.body)) return;
    [...(list.current?.querySelectorAll<HTMLElement>("li[data-key]") ?? [])].find((li) => li.dataset.key === key)?.querySelector<HTMLElement>(".th-item-toggle")?.focus();
  }, [read]);

  const act = (key: string, action: StepActionInput, from?: HTMLElement) => {
    setActionFailed(false);
    // Done and Dismiss remove the item: focus goes to the next one, or the one before, or the row's name.
    const item = action.action === "done" || action.action === "dismiss" ? from?.closest("li") : null;
    const after = item?.nextElementSibling ?? item?.previousElementSibling;
    const target =
      action.action === "confirm"
        ? from?.closest("li")?.querySelector<HTMLElement>(".th-item-toggle")
        : (after?.querySelector<HTMLElement>(".th-item-actions button") ?? item?.closest(".th-client")?.querySelector<HTMLElement>(".th-client-name"));
    confirmed.current = action.action === "confirm" ? key : null;
    topicStepAction(key, action).then(
      (ok) => {
        if (!ok) return setActionFailed(true);
        target?.focus();
        load();
        actions.onChanged();
      },
      () => setActionFailed(true),
    );
  };

  // The newest read of the row: the detail's own once it has landed.
  const r = read?.row ?? row;
  const day = (ms: number) => {
    const date = new Date(ms);
    return date.toDateString() === new Date(now).toDateString() ? t("Today") : shortDay(date, locale);
  };
  const next = r.nextMeeting;
  const brief = next?.eventId ? actions.briefFor(next.eventId) : null;
  const facts = [
    r.lastContactUnixMs != null
      ? t("Last contact {day}", { day: day(r.lastContactUnixMs) })
      : r.lastActivityUnixMs != null
        ? t("Last activity {day}", { day: day(r.lastActivityUnixMs) })
        : null,
    r.toReview > 0 ? t("{count} more to review.", { count: r.toReview }) : null,
  ].filter(Boolean);

  const column = (title: string, items: ThreadItemView[]) => (
    <div>
      <h3>{title}</h3>
      {items.length === 0 ? (
        <p className="th-quiet">{t("Nothing open.")}</p>
      ) : (
        <ul>
          {items.map((item) => (
            <Item key={item.key} item={item} act={act} onOpenTarget={actions.onOpenTarget} />
          ))}
        </ul>
      )}
    </div>
  );

  return (
    <div ref={list} className="th-client-detail">
      {failed && !read ? <p role="alert">{workLoadError(word)}</p> : null}
      {actionFailed ? <p role="alert">{t("Could not update that step.")}</p> : null}
      {read ? (
        <div className="th-owed">
          {column(t("You owe"), read.youOwe)}
          {column(t("Owed to you"), read.owedToYou)}
        </div>
      ) : failed ? null : (
        <p role="status">{t("Loading…")}</p>
      )}
      {next ? (
        <p className="th-opened-next">
          <span>
            {t("Next: {title}", { title: next.title })} · {day(next.startUnixMs)}, {new Date(next.startUnixMs).toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" })}
          </span>
          {brief ? (
            <WButton variant="quiet" onClick={brief}>
              {t("Open brief")}
            </WButton>
          ) : null}
        </p>
      ) : null}
      {facts.length ? <p className="th-quiet">{facts.join(" · ")}</p> : null}
      <div className="th-opened-actions">
        <WButton onClick={actions.onOpenPage}>{t("Open page")}</WButton>
        <WButton onClick={actions.onShowOnly}>{showOnlyTitle(word, row.topic.name)}</WButton>
      </div>
    </div>
  );
}

function Item({ item, act, onOpenTarget }: { item: ThreadItemView; act: (key: string, action: StepActionInput, from?: HTMLElement) => void; onOpenTarget: (target: Selection) => void }) {
  const { t, locale } = useL10n();
  const [panel, setPanel] = useState<"date" | "dismiss" | null>(null);
  const [date, setDate] = useState("");
  const opener = useRef<HTMLElement | null>(null);
  const due = item.dueDate && item.dueState !== "none" ? shortDay(localDate(item.dueDate), locale) : null;
  const dateText = !due
    ? t("No date")
    : item.dueState === "overdue"
      ? t("Overdue, was due {day}", { day: due })
      : item.direction === "owed"
        ? t("Expected {day}", { day: due })
        : t("Due {day}", { day: due });
  const open = (which: "date" | "dismiss", from: HTMLElement) => {
    opener.current = from;
    setDate(item.dueDate ?? "");
    setPanel((p) => (p === which ? null : which));
  };
  const close = () => {
    setPanel(null);
    opener.current?.focus();
  };
  // A date is set by writing the step again with it; the words stay as they are.
  const setDue = (dueDate: string | null) => {
    act(item.key, { action: "edit", text: item.text, dueDate });
    close();
  };
  const named = (label: string) => `${label}, ${item.text}`;
  return (
    <li
      data-key={item.key}
      data-tone={item.dueState}
      onKeyDown={(e) => {
        if (e.key === "Escape" && panel) {
          e.stopPropagation();
          close();
        }
      }}
    >
      <span className="th-item-text">{item.text}</span>
      <span className="th-item-facts">
        <b>{dateText}</b>
        {item.dueState === "check" ? <span>{t("Check date")}</span> : null}
        {item.open ? (
          <button type="button" className="th-item-source" onClick={() => onOpenTarget(item.open!)}>
            {item.sourceTitle}
          </button>
        ) : item.sourceTitle ? (
          <span>{item.sourceTitle}</span>
        ) : null}
      </span>
      <span className="th-item-actions">
        <WButton variant="quiet" aria-label={named(t("Done"))} onClick={(e) => act(item.key, { action: "done" }, e.currentTarget)}>
          {t("Done")}
        </WButton>
        <button type="button" className="th-item-toggle" aria-expanded={panel === "date"} aria-label={named(t("Change date"))} onClick={(e) => open("date", e.currentTarget)}>
          {t("Change date")}
        </button>
        {item.dueState === "check" ? (
          <WButton variant="quiet" aria-label={named(t("Confirm"))} onClick={(e) => act(item.key, { action: "confirm", confirmed: true }, e.currentTarget)}>
            {t("Confirm")}
          </WButton>
        ) : null}
        <button type="button" className="th-item-toggle" aria-expanded={panel === "dismiss"} aria-label={named(t("Dismiss"))} onClick={(e) => open("dismiss", e.currentTarget)}>
          {t("Dismiss")}
        </button>
      </span>
      {panel === "date" ? (
        <span className="th-item-panel">
          <input type="date" aria-label={named(t("Change date"))} value={date} autoFocus onChange={(e) => setDate(e.target.value)} />
          <WButton disabled={!date} onClick={() => setDue(date)}>
            {t("Change date")}
          </WButton>
          <WButton variant="quiet" onClick={() => setDue(null)}>
            {t("No date")}
          </WButton>
          <WButton variant="quiet" onClick={close}>
            {t("Cancel")}
          </WButton>
        </span>
      ) : null}
      {panel === "dismiss" ? (
        <span className="th-item-panel">
          {(
            [
              ["not_mine", t("Not mine")],
              ["not_task", t("Not a task")],
            ] as const
          ).map(([reason, label], i) => (
            <button
              key={reason}
              type="button"
              className="th-item-toggle"
              autoFocus={i === 0}
              onClick={(e) => {
                close();
                act(item.key, { action: "dismiss", reason }, e.currentTarget);
              }}
            >
              {label}
            </button>
          ))}
          <WButton variant="quiet" onClick={close}>
            {t("Cancel")}
          </WButton>
        </span>
      ) : null}
    </li>
  );
}
