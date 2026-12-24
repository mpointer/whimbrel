import { useEffect, useRef, useState } from "react";
import { backupRecoveryCancel, backupRecoveryChooseFile, backupRecoveryProve } from "../../../../api";
import type { RecoveryGiven } from "../../../../generated/types";
import { currentLocale, t } from "../../../../l10n";
import { WButton, WNotice, WSettingsNote, WTextField } from "../../../../system";
import { RecoveryKeyFlow } from "./RecoveryKeyFlow";
import { provedProblem, recoveryCopy as copy } from "./recoveryKeyModel";
import { canSubmitWords, restoreCopy, splitWords } from "./restoreModel";

/** Confirm key and Replace key, inside the Backups card (issue 1383). Both start with the key the person has now, typed or
 *  from its file. Confirming ends there; replacing goes on to the new words and the three-word check. What is typed is
 *  dropped as soon as the shell takes it, and on every way out. */
export function ConfirmKeyFlow({
  replace,
  onClose,
  onSaved,
  onOpenLibraryKey,
}: {
  replace: boolean;
  onClose: () => void;
  onSaved: () => void;
  onOpenLibraryKey: () => void;
}) {
  const [wordsText, setWordsText] = useState("");
  const [fileName, setFileName] = useState<string | null>(null);
  const [passphrase, setPassphrase] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [replacement, setReplacement] = useState<{ words: string[]; minPassphraseChars: number } | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      void backupRecoveryCancel();
    };
  }, []);

  const wipe = () => {
    setWordsText("");
    setPassphrase("");
  };

  if (replacement) {
    return <RecoveryKeyFlow replacement={replacement} onClose={onClose} onSaved={onSaved} onOpenLibraryKey={onOpenLibraryKey} />;
  }

  const words = splitWords(wordsText);
  const ready = !busy && (fileName !== null ? passphrase.length > 0 : canSubmitWords(words));

  const submit = () => {
    if (!ready) return;
    const given: RecoveryGiven = fileName !== null ? { kind: "file", passphrase } : { kind: "words", words };
    setBusy(true);
    setProblem(null);
    backupRecoveryProve(given, replace)
      .then((p) => {
        if (!alive.current) return;
        if (p.kind === "confirmed") {
          wipe();
          onSaved();
        } else if (p.kind === "newWords") {
          wipe();
          setReplacement({ words: p.words, minPassphraseChars: p.minPassphraseChars });
        } else if (p.kind === "closed") {
          wipe();
          onClose();
        } else {
          setProblem(provedProblem(p, Date.now(), currentLocale()));
        }
      })
      .catch(() => alive.current && setProblem(copy.notConfirmed()))
      .finally(() => alive.current && setBusy(false));
  };

  const chooseFile = () => {
    setProblem(null);
    backupRecoveryChooseFile().then(
      (r) => {
        if (!alive.current) return;
        if (r.kind === "chosen") {
          wipe();
          setFileName(r.name);
        } else if (r.kind === "unreadable") {
          setProblem(copy.fileUnreadable());
        }
      },
      () => alive.current && setProblem(copy.fileUnreadable()),
    );
  };

  return (
    <div className="recovery-flow">
      <h4>{replace ? copy.replaceKey() : copy.confirmKey()}</h4>
      <WSettingsNote>{replace ? copy.replaceIntro() : copy.confirmIntro()}</WSettingsNote>
      {fileName !== null ? (
        <>
          <WSettingsNote>{fileName}</WSettingsNote>
          <WTextField label={copy.filePassphrase()} type="password" value={passphrase} autoComplete="off" disabled={busy} onChange={setPassphrase} onEnter={submit} />
        </>
      ) : (
        <WTextField label={t("Recovery words")} value={wordsText} rows={4} autoComplete="off" disabled={busy} onChange={setWordsText} />
      )}
      {problem && <WNotice tone="error">{problem}</WNotice>}
      <div className="w-setting-inline">
        <WButton variant="primary" disabled={!ready} onClick={submit}>
          {busy ? copy.working() : replace ? restoreCopy.continue() : copy.confirmKey()}
        </WButton>
        {fileName !== null ? (
          <WButton
            disabled={busy}
            onClick={() => {
              wipe();
              setProblem(null);
              setFileName(null);
            }}
          >
            {restoreCopy.typeWords()}
          </WButton>
        ) : (
          <WButton disabled={busy} onClick={chooseFile}>
            {restoreCopy.openFile()}
          </WButton>
        )}
        <WButton
          disabled={busy}
          onClick={() => {
            wipe();
            onClose();
          }}
        >
          {copy.cancel()}
        </WButton>
      </div>
    </div>
  );
}
