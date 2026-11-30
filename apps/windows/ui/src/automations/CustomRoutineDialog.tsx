import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { describeError, isCommandError } from "../errors";
import type { CustomRoutine, CustomSource, CustomWindow, RoutineView } from "../generated/types";
import { useL10n } from "../l10n";
import { DIALOG_FOCUSABLE, dialogEnterAction, trapTabTarget, WButton, WNoticeBox } from "../system";
import {
  draftOf,
  inputOf,
  MAX_INSTRUCTIONS,
  MAX_NAME,
  newDraft,
  problem,
  readsSentence,
  sourceLabel,
  SOURCES,
  WEEKDAYS,
  weekdayLabel,
  windowLabel,
  type CadenceKind,
  type CustomDraft,
  type CustomRoutineInput,
} from "./customRoutineModel";

const WINDOWS: readonly CustomWindow[] = ["since_last_run", "last_day", "last_week"];
const CADENCES: readonly CadenceKind[] = ["daily", "weekdays", "weekly", "after_meeting"];

/**
 * New routine / Edit routine (custom routines design): name, instructions, when it runs, what it reads, how far
 * back, and the email draft option. The bottom always says what each run reads, and the hosted-model note when the
 * routine's model is hosted. A modal dialog: focus starts in Name, Tab stays inside, Escape cancels.
 */
export function CustomRoutineDialog(props: {
  /** The routine being edited, or null for a new one. */
  editing: { routine: RoutineView; custom: CustomRoutine } | null;
  /** What `hostedNote` says for this routine's model, or null when what it reads stays on this PC. */
  hosted: string | null;
  onSave: (input: CustomRoutineInput) => Promise<void>;
  onCancel: () => void;
}) {
  const { t, locale } = useL10n();
  const id = useId();
  const box = useRef<HTMLDivElement>(null);
  const [draft, setDraft] = useState<CustomDraft>(() => (props.editing ? draftOf(props.editing.routine, props.editing.custom) : newDraft()));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Windows does not read Gmail mail, so a new routine is not offered it; one made on a Mac that reads it keeps it.
  const gmailOffered = props.editing?.custom.sources.includes("gmail") ?? false;
  const shownSources = SOURCES.filter((s) => s !== "gmail" || gmailOffered);
  const why = problem(draft, gmailOffered);
  const set = (patch: Partial<CustomDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const toggleSource = (s: CustomSource, on: boolean) => set({ sources: on ? SOURCES.filter((x) => x === s || draft.sources.includes(x)) : draft.sources.filter((x) => x !== s) });
  const toggleDay = (d: number, on: boolean) => set({ days: on ? [...draft.days, d] : draft.days.filter((x) => x !== d) });
  const title = props.editing ? t("Edit routine") : t("New routine");

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    box.current?.querySelector<HTMLElement>("[data-initial]")?.focus({ preventScroll: true });
    return () => before?.focus?.();
  }, []);

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      props.onCancel();
    } else if (e.key === "Tab") {
      const items = [...(box.current?.querySelectorAll<HTMLElement>(DIALOG_FOCUSABLE) ?? [])];
      const target = trapTabTarget(items, document.activeElement, box.current, e.shiftKey);
      if (target) {
        e.preventDefault();
        target.focus();
      }
    } else if (e.key === "Enter") {
      const el = e.target as HTMLElement;
      if (el.tagName !== "TEXTAREA" && dialogEnterAction({ tag: el.tagName ?? "", type: (el as HTMLInputElement).type, role: el.getAttribute?.("role") ?? undefined }) === "swallow") {
        e.preventDefault();
        e.stopPropagation();
      }
    }
  };

  const save = () => {
    if (why || saving) return;
    setSaving(true);
    setError(null);
    props.onSave(inputOf(draft, gmailOffered)).then(
      () => setSaving(false),
      (e: unknown) => {
        setSaving(false);
        setError(isCommandError(e) ? describeError(e) : String(e));
      },
    );
  };

  return (
    <div className="w-dialog-scrim">
      <div ref={box} className="w-dialog custom-routine-dialog" role="dialog" aria-modal="true" aria-labelledby={`${id}-t`} tabIndex={-1} onKeyDown={onKeyDown}>
        <h2 className="w-dialog-title" id={`${id}-t`}>
          {title}
        </h2>
        <div className="custom-routine-body stack-sm">
          <label className="field">
            <span>{t("Name")}</span>
            <input data-initial className="input" value={draft.name} maxLength={MAX_NAME} onChange={(e) => set({ name: e.target.value })} />
          </label>
          <label className="field">
            <span>{t("Instructions")}</span>
            <textarea
              className="input"
              rows={5}
              value={draft.instructions}
              maxLength={MAX_INSTRUCTIONS}
              placeholder={t("For example: list every task I agreed to do this week, with who asked and when it is due.")}
              onChange={(e) => set({ instructions: e.target.value })}
            />
          </label>

          <fieldset className="custom-routine-group">
            <legend>{t("When it runs")}</legend>
            <select className="input" aria-label={t("When it runs")} value={draft.cadence} onChange={(e) => set({ cadence: e.target.value as CadenceKind })}>
              {CADENCES.map((c) => (
                <option key={c} value={c}>
                  {cadenceLabel(c, t)}
                </option>
              ))}
            </select>
            {draft.cadence === "weekdays" && (
              <div className="custom-routine-days" role="group" aria-label={t("Days")}>
                {WEEKDAYS.map((d) => (
                  <label key={d} className="toggle">
                    <input type="checkbox" checked={draft.days.includes(d)} onChange={(e) => toggleDay(d, e.target.checked)} />
                    {weekdayLabel(d, locale)}
                  </label>
                ))}
              </div>
            )}
            {draft.cadence === "weekly" && (
              <select className="input" aria-label={t("Day")} value={draft.day} onChange={(e) => set({ day: Number(e.target.value) })}>
                {WEEKDAYS.map((d) => (
                  <option key={d} value={d}>
                    {weekdayLabel(d, locale)}
                  </option>
                ))}
              </select>
            )}
            {draft.cadence !== "after_meeting" && (
              <label className="field routine-time">
                <span>{t("At")}</span>
                <input className="input" type="time" value={draft.time} onChange={(e) => set({ time: e.target.value })} />
              </label>
            )}
          </fieldset>

          <fieldset className="custom-routine-group">
            <legend>{t("What it reads")}</legend>
            {shownSources.map((s) => (
              <label key={s} className="toggle">
                <input type="checkbox" checked={draft.sources.includes(s)} onChange={(e) => toggleSource(s, e.target.checked)} />
                {sourceLabel(s)}
              </label>
            ))}
          </fieldset>

          {draft.cadence === "after_meeting" ? (
            <p className="muted small">{t("Reads that meeting only.")}</p>
          ) : (
            <label className="field">
              <span>{t("How far back")}</span>
              <select className="input" value={draft.window} onChange={(e) => set({ window: e.target.value as CustomWindow })}>
                {WINDOWS.map((w) => (
                  <option key={w} value={w}>
                    {windowLabel(w)}
                  </option>
                ))}
              </select>
            </label>
          )}

          <label className="toggle">
            <input type="checkbox" checked={draft.proposeDraft} onChange={(e) => set({ proposeDraft: e.target.checked })} />
            {t("Propose an email draft")}
          </label>
          {draft.proposeDraft && <p className="muted small">{t("Each draft waits in Needs your approval. You open it in Gmail and send it yourself. Whimbrel never sends it.")}</p>}

          <p className="small custom-routine-reads" aria-live="polite">
            {readsSentence(draft, gmailOffered, locale)}
          </p>
          {props.hosted && <p className="small">{props.hosted}</p>}
          {error && <WNoticeBox tone="error">{error}</WNoticeBox>}
          {why && !error && <p className="muted small">{why}</p>}
        </div>
        <div className="w-dialog-actions">
          <WButton onClick={props.onCancel}>{t("Cancel")}</WButton>
          <WButton variant="primary" disabled={why != null || saving} onClick={save}>
            {saving ? t("Working…") : t("Save routine")}
          </WButton>
        </div>
      </div>
    </div>
  );
}

function cadenceLabel(c: CadenceKind, t: (key: string) => string): string {
  switch (c) {
    case "daily":
      return t("Every day");
    case "weekdays":
      return t("On chosen days");
    case "weekly":
      return t("Once a week");
    case "after_meeting":
      return t("After each meeting");
  }
}
