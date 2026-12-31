import { useCallback, useEffect, useRef, useState } from "react";
import { meetingRecordContinue, meetingRegenerationConflict } from "../api";
import { describeError, isCommandError } from "../errors";
import { t, useL10n } from "../l10n";

const message = (e: unknown): string => (isCommandError(e) ? describeError(e) : String(e));

export interface Resume {
  /** Records `meetingId` again. With edits on its summary it asks first. */
  resume: (meetingId: number) => void;
  /** The meeting waiting for the answer about its edits. */
  asking: number | null;
  answer: (replaceEdits: boolean) => void;
  cancel: () => void;
  busy: boolean;
  error: string | null;
}

/** With edits on the summary, ask; without, start and keep nothing to choose. */
export function askOrStart(meetingId: number, edited: (id: number) => Promise<boolean>, ask: (id: number) => void, start: (id: number, replaceEdits: boolean) => void): Promise<void> {
  return edited(meetingId).then((yes) => (yes ? ask(meetingId) : start(meetingId, false)));
}

/** "Resume recording", for Today's card and the meeting's note. */
export function useResume(onStarted?: () => void): Resume {
  const [asking, setAsking] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const start = useCallback(
    (meetingId: number, replaceEdits: boolean) => {
      setAsking(null);
      setBusy(true);
      meetingRecordContinue(meetingId, replaceEdits)
        .then(() => onStarted?.())
        .catch((e: unknown) => setError(message(e)))
        .finally(() => setBusy(false));
    },
    [onStarted],
  );

  const resume = useCallback(
    (meetingId: number) => {
      setError(null);
      setBusy(true);
      askOrStart(
        meetingId,
        meetingRegenerationConflict,
        (id) => {
          setAsking(id);
          setBusy(false);
        },
        start,
      ).catch((e: unknown) => {
        setError(message(e));
        setBusy(false);
      });
    },
    [start],
  );

  return { resume, asking, answer: (replaceEdits) => asking != null && start(asking, replaceEdits), cancel: () => setAsking(null), busy, error };
}

export function ResumeChoices({ answer, cancel }: Pick<Resume, "answer" | "cancel">) {
  return (
    <div className="toolbar">
      <button className="mode" onClick={() => answer(false)}>
        {t("Keep my edits")}
      </button>
      <button className="mode mode--active" onClick={() => answer(true)}>
        {t("Replace with the new summary")}
      </button>
      <button className="mode" onClick={cancel}>
        {t("Cancel")}
      </button>
    </div>
  );
}

/** The question before resuming a meeting whose summary was edited. Nothing is changed until the new summary exists. */
export function ResumeQuestion({ resume }: { resume: Resume }) {
  const { t } = useL10n();
  const card = useRef<HTMLDivElement>(null);
  const open = resume.asking != null;
  useEffect(() => {
    if (open) card.current?.focus();
  }, [open]);
  if (!open) return null;
  return (
    <div className="card confirm" role="alertdialog" aria-label={t("Resume recording")} tabIndex={-1} ref={card}>
      <p>{t("You've edited this meeting. What should happen to your edits?")}</p>
      <ResumeChoices answer={resume.answer} cancel={resume.cancel} />
    </div>
  );
}
