import { useCallback, useEffect, useRef, useState } from "react";
import { backupRestoreChooseFile, backupRestoreDo, backupRestoreView } from "../../../../api";
import type { RestoreAction, View } from "../../../../generated/types";
import { currentLocale, t } from "../../../../l10n";
import { WButton, WNotice, WProgressLine, WSettingsNote, WTextField } from "../../../../system";
import { defaultFormat } from "./backupCardModel";
import {
  canSubmitWords,
  downloadingLine,
  failureText,
  isBusy,
  lockedLine,
  noticeText,
  pickerCanRestore,
  problemText,
  restoreCopy as copy,
  rowText,
  splitWords,
} from "./restoreModel";

/** Restore my library on a new computer (backups phase 3, task d3b). The shell holds the state: the words, the file text,
 *  the passphrase and the keys never come back in a view. This component keeps what is typed only while a field is on
 *  screen and drops it on every step change and every way out. It stops at "Restore is ready"; "Restart now" relaunches and the launch switches. */
export function RestoreFlow({ onClose, existing = false }: { onClose: () => void; existing?: boolean }) {
  const [view, setView] = useState<View | null>(null);
  const [wordsText, setWordsText] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [fileName, setFileName] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const alive = useRef(true);
  // The cards pass a new `onClose` on every draw, and Settings draws every 2 seconds: read it when it is needed, so it is
  // never a reason to send again.
  const close = useRef(onClose);
  close.current = onClose;
  const format = defaultFormat();
  const locale = currentLocale();

  const wipe = useCallback(() => {
    setWordsText("");
    setPassphrase("");
  }, []);

  const send = useCallback(
    async (action: RestoreAction) => {
      setPending(true);
      try {
        const r = await backupRestoreDo(action, existing);
        if (!alive.current) return;
        if (!r.enabled || !r.view) {
          wipe();
          close.current();
          return;
        }
        setView(r.view);
      } catch {
        // The shell did not answer: nothing was sent that this screen can undo, so the next view says where things stand.
      } finally {
        if (alive.current) setPending(false);
      }
    },
    [wipe, existing],
  );

  // Once, when the screen appears: "open" goes back to the first step and asks the server for a challenge, and an account
  // gets only a few of those in 10 minutes.
  useEffect(() => {
    alive.current = true;
    void send({ kind: "open" });
    return () => {
      alive.current = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A restore blocks its own call, so progress is read on the side while it runs.
  const busy = view !== null && isBusy(view);
  useEffect(() => {
    if (!busy) return;
    const timer = setInterval(() => {
      backupRestoreView(existing).then(
        (r) => alive.current && r.view && setView((old) => (old && isBusy(old) ? r.view! : old)),
        () => {},
      );
    }, 1_000);
    return () => clearInterval(timer);
  }, [busy, existing]);

  // What was typed is dropped as soon as the step moves past the key fields (a typo keeps it, so 24 words are not retyped).
  const stepKind = view?.step.kind;
  useEffect(() => {
    if (stepKind && stepKind !== "words" && stepKind !== "filePassphrase" && stepKind !== "choose") wipe();
  }, [stepKind, wipe]);

  const leave = () => {
    wipe();
    // Over a library the enrolment has signed this computer in under a new identity: leaving without restoring is how
    // sync starts again, so it settles the old identity instead of only closing the screen.
    const held = existing && view?.held === true && view.step.kind !== "ready";
    void backupRestoreDo({ kind: held ? "continueWithoutRestore" : "close" }, existing).finally(onClose);
  };

  const chooseFile = () => {
    void backupRestoreChooseFile(existing).then((r) => {
      if (!alive.current) return;
      if (r.kind === "chosen") {
        setFileName(r.name);
        setPassphrase("");
        setView(r.view);
      }
    });
  };

  if (view === null) return null;
  const step = view.step;
  const problem = problemText(view.problem);

  if (step.kind === "choose") {
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        {view.otherComputers && <WSettingsNote>{copy.approveElsewhere()}</WSettingsNote>}
        <div className="w-setting-inline">
          <WButton variant={view.otherComputers ? "secondary" : "primary"} disabled={pending} onClick={() => void send({ kind: "chooseWords" })}>
            {copy.typeWords()}
          </WButton>
          <WButton disabled={pending} onClick={chooseFile}>
            {copy.openFile()}
          </WButton>
          <WButton disabled={pending} onClick={() => void send({ kind: "chooseNoKey" })}>
            {copy.noKey()}
          </WButton>
          <WButton disabled={pending} onClick={leave}>
            {copy.cancel()}
          </WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "words") {
    const words = splitWords(wordsText);
    return (
      <div className="restore-flow">
        <h4>{copy.typeWords()}</h4>
        <WTextField
          label={t("Recovery words")}
          value={wordsText}
          rows={4}
          autoComplete="off"
          disabled={pending}
          onChange={setWordsText}
        />
        {problem && <WNotice tone="error">{problem}</WNotice>}
        <div className="w-setting-inline">
          <WButton
            variant="primary"
            disabled={pending || !canSubmitWords(words)}
            onClick={() => {
              void send({ kind: "submitWords", words });
            }}
          >
            {copy.continue()}
          </WButton>
          <WButton
            disabled={pending}
            onClick={() => {
              wipe();
              void send({ kind: "back" });
            }}
          >
            {copy.back()}
          </WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "filePassphrase") {
    return (
      <div className="restore-flow">
        <h4>{copy.openFile()}</h4>
        {fileName && <WSettingsNote>{fileName}</WSettingsNote>}
        <WTextField label={copy.filePassphrase()} type="password" value={passphrase} autoComplete="off" disabled={pending} onChange={setPassphrase} />
        {problem && <WNotice tone="error">{problem}</WNotice>}
        <div className="w-setting-inline">
          <WButton
            variant="primary"
            disabled={pending || passphrase.length === 0}
            onClick={() => {
              void send({ kind: "submitFile", passphrase });
            }}
          >
            {copy.continue()}
          </WButton>
          <WButton
            disabled={pending}
            onClick={() => {
              wipe();
              void send({ kind: "back" });
            }}
          >
            {copy.back()}
          </WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "signOutNotice") {
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        <WNotice tone="warning">{copy.signOutNotice()}</WNotice>
        <div className="w-setting-inline">
          <WButton variant="primary" disabled={pending} onClick={() => void send({ kind: "continue" })}>
            {copy.continue()}
          </WButton>
          <WButton disabled={pending} onClick={() => void send({ kind: "cancelNotice" })}>
            {copy.cancel()}
          </WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "noKey") {
    return (
      <div className="restore-flow">
        <h4>{copy.noKey()}</h4>
        <WNotice tone="warning">{copy.lostKeyWarning()}</WNotice>
        <div className="w-setting-inline">
          <WButton onClick={() => void send({ kind: "back" })}>{copy.back()}</WButton>
          <WButton onClick={leave}>{copy.close()}</WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "locked") {
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        <WNotice tone="error">{lockedLine(step.untilMs, locale)}</WNotice>
        <div className="w-setting-inline">
          <WButton onClick={leave}>{copy.close()}</WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "working" || step.kind === "checking") {
    return (
      <div className="restore-flow" role="status" aria-live="polite">
        <h4>{copy.title()}</h4>
        <WSettingsNote>{step.kind === "checking" ? copy.checking() : copy.working()}</WSettingsNote>
        {step.kind === "checking" && (
          <div className="w-setting-inline">
            <WButton onClick={() => void backupRestoreDo({ kind: "stop" }, existing)}>{copy.stop()}</WButton>
          </div>
        )}
      </div>
    );
  }

  if (step.kind === "downloading") {
    const fraction = step.totalBytes > 0 ? step.doneBytes / step.totalBytes : 0;
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        <WProgressLine label={downloadingLine(step.doneBytes, step.totalBytes, locale)} value={fraction} />
        <div className="w-setting-inline">
          <WButton onClick={() => void backupRestoreDo({ kind: "stop" }, existing)}>{copy.stop()}</WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "noBackups") {
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        <WSettingsNote>{copy.noBackups()}</WSettingsNote>
        <div className="w-setting-inline">
          <WButton variant="primary" disabled={pending} onClick={() => void send({ kind: "continueWithoutRestore" }).then(onClose)}>
            {copy.continue()}
          </WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "picker") {
    const notice = noticeText(view.pickerNotice);
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        <ul role="radiogroup" aria-label={copy.title()} className="restore-rows">
          {view.rows.map((r) => (
            <li key={r.id}>
              <label>
                <input type="radio" name="restore-row" checked={view.selected === r.id} onChange={() => void send({ kind: "select", id: r.id })} />
                {rowText(r, format)}
              </label>
            </li>
          ))}
        </ul>
        {notice && <WNotice tone="warning">{notice}</WNotice>}
        <div className="w-setting-inline">
          <WButton variant="primary" disabled={pending || !pickerCanRestore(view)} onClick={() => void send({ kind: "restore" })}>
            {copy.restore()}
          </WButton>
          <WButton disabled={pending} onClick={() => void send({ kind: "continueWithoutRestore" }).then(onClose)}>
            {copy.cancel()}
          </WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "confirmGoBack") {
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        <WNotice tone="warning">{copy.confirmGoBack()}</WNotice>
        <div className="w-setting-inline">
          <WButton variant="primary" disabled={pending} onClick={() => void send({ kind: "confirmGoBack" })}>
            {copy.restore()}
          </WButton>
          <WButton disabled={pending} onClick={() => void send({ kind: "cancelGoBack" })}>
            {copy.cancel()}
          </WButton>
        </div>
      </div>
    );
  }

  if (step.kind === "ready") {
    return (
      <div className="restore-flow">
        <h4>{copy.title()}</h4>
        <WNotice tone="ok">{copy.ready()}</WNotice>
        {problem && <WNotice tone="warning">{problem}</WNotice>}
        <div className="w-setting-inline">
          <WButton variant="primary" disabled={pending || view.problem?.kind === "recording"} onClick={() => void send({ kind: "restart" })}>
            {copy.restartNow()}
          </WButton>
          <WButton onClick={onClose}>{copy.later()}</WButton>
        </div>
      </div>
    );
  }

  // failed
  return (
    <div className="restore-flow">
      <h4>{copy.title()}</h4>
      <WNotice tone="error">{failureText(step.failure, locale)}</WNotice>
      <div className="w-setting-inline">
        {(step.failure.kind === "interrupted" || step.failure.kind === "snapshotFailed") && (
          <WButton variant="primary" disabled={pending} onClick={() => void send({ kind: "tryAgain" })}>
            {copy.tryAgain()}
          </WButton>
        )}
        <WButton onClick={leave}>{copy.close()}</WButton>
      </div>
    </div>
  );
}
