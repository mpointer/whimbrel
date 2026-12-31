import { useEffect, useRef, useState } from "react";
import { backupRecoveryAsk, backupRecoveryBegin, backupRecoveryCancel, backupRecoveryConfirm, backupRecoveryCopy, backupRecoverySaveFile } from "../../../../api";
import { t } from "../../../../l10n";
import { PrintPortal, WordsGrid, WordsQr } from "../../../../launch/RecoveryWords";
import { WButton, WNotice, WSettingsNote, WTextField } from "../../../../system";
import { afterBegin, afterConfirm, canCheck, fileState, recoveryCopy as copy, type RecoveryLine, type RecoveryStep } from "./recoveryKeyModel";

/** The Recovery screen and the three-word check, inside the Backups card (backups phase 3, task d2). Two named parts: this
 *  PC's library key (a way to its own screen) and the account recovery key with its words, QR, copy, file and print. The
 *  words live in the shell; this component holds them only while the screen is open and drops them on every way out. */
export function RecoveryKeyFlow({
  onClose,
  onSaved,
  onOpenLibraryKey,
  replacement,
}: {
  onClose: () => void;
  onSaved: () => void;
  onOpenLibraryKey: () => void;
  /** Replacing a key (issue 1383): the new words, already made. The screen around this one opened the shell's session and
   *  closes it. */
  replacement?: { words: string[]; minPassphraseChars: number };
}) {
  const [step, setStep] = useState<RecoveryStep | null>(replacement ? "words" : null);
  const [message, setMessage] = useState<string | null>(null);
  const [words, setWords] = useState<string[]>(replacement?.words ?? []);
  const [minChars, setMinChars] = useState(replacement?.minPassphraseChars ?? 12);
  const [positions, setPositions] = useState<number[]>([]);
  const [typed, setTyped] = useState<string[]>(["", "", ""]);
  const [line, setLine] = useState<RecoveryLine>(null);
  const [copied, setCopied] = useState(false);
  const [passphrase, setPassphrase] = useState("");
  const [confirmation, setConfirmation] = useState("");
  const [fileNote, setFileNote] = useState<"saved" | "failed" | null>(null);
  const alive = useRef(true);

  const wipe = () => {
    setWords([]);
    setPositions([]);
    setTyped(["", "", ""]);
    setPassphrase("");
    setConfirmation("");
  };

  useEffect(() => {
    alive.current = true;
    if (replacement) {
      return () => {
        alive.current = false;
      };
    }
    // This run's own flag: a second run of the effect (React's dev double mount) must not accept the first one's words,
    // because the shell's key is the one the LAST begin made.
    let current = true;
    backupRecoveryBegin()
      .then((b) => {
        if (!current) return;
        const next = afterBegin(b);
        setStep(next.step);
        setMessage(next.text);
        if (b.kind === "words") {
          setWords(b.words);
          setMinChars(b.minPassphraseChars);
        }
      })
      .catch(() => {
        if (!current) return;
        setStep("unavailable");
        setMessage(copy.unreachable());
      });
    return () => {
      // Every way out (Cancel, leaving Settings, a finished save) drops the words here and in the shell.
      current = false;
      alive.current = false;
      void backupRecoveryCancel();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const cancel = () => {
    wipe();
    onClose();
  };

  const goToCheck = () => {
    void backupRecoveryAsk().then((p) => {
      if (!alive.current || !p || p.length !== 3) return;
      setPositions(p);
      setTyped(["", "", ""]);
      setLine(null);
      setStep("check");
    });
  };

  const showWordsAgain = () => {
    setLine(null);
    setStep("words");
  };

  const check = () => {
    if (!canCheck(typed, step ?? "words")) return;
    setStep("saving");
    setLine(null);
    backupRecoveryConfirm(typed)
      .then((c) => {
        if (!alive.current) return;
        const next = afterConfirm(c, replacement !== undefined);
        if (next.done) {
          wipe();
          onSaved();
          return;
        }
        setStep(next.step);
        setLine(next.line);
        if (next.step !== "check") {
          wipe();
          setMessage(next.step === "alreadySaved" ? copy.alreadySaved() : next.step === "noSyncKey" ? copy.noSyncKey() : copy.notSaved());
        }
      })
      .catch(() => {
        if (!alive.current) return;
        setStep("check");
        setLine({ kind: "failure", text: copy.notSaved() });
      });
  };

  const copyWords = () => {
    void backupRecoveryCopy().then((ok) => {
      if (!alive.current || !ok) return;
      setCopied(true);
      setTimeout(() => alive.current && setCopied(false), 2_000);
    });
  };

  const saveFile = () => {
    setFileNote(null);
    void backupRecoverySaveFile(passphrase).then((r) => {
      if (!alive.current) return;
      if (r.kind === "saved") setFileNote("saved");
      else if (r.kind !== "cancelled") setFileNote("failed");
    });
  };

  if (step === null) return null;

  if (step === "alreadySaved" || step === "noSyncKey" || step === "unavailable") {
    return (
      <div className="recovery-flow">
        <h4>{copy.title()}</h4>
        <WSettingsNote>{message}</WSettingsNote>
        <div className="w-setting-inline">
          <WButton onClick={cancel}>{copy.close()}</WButton>
        </div>
      </div>
    );
  }

  if (step === "check" || step === "saving") {
    const saving = step === "saving";
    return (
      <div className="recovery-flow">
        <h4>{copy.title()}</h4>
        <WSettingsNote>{copy.checkPrompt(positions)}</WSettingsNote>
        {positions.map((p, i) => (
          <WTextField
            key={p}
            label={copy.wordField(p)}
            value={typed[i] ?? ""}
            disabled={saving}
            autoComplete="off"
            onChange={(v) => {
              setTyped((old) => old.map((w, j) => (j === i ? v : w)));
              setLine((l) => (l?.kind === "wrong" ? null : l));
            }}
            onEnter={check}
          />
        ))}
        {line && <WNotice tone="error">{line.text}</WNotice>}
        <div className="w-setting-inline">
          <WButton variant="primary" disabled={!canCheck(typed, step) || saving} onClick={check}>
            {saving ? copy.working() : copy.check()}
          </WButton>
          <WButton disabled={saving} onClick={showWordsAgain}>
            {copy.showWordsAgain()}
          </WButton>
          <WButton disabled={saving} onClick={cancel}>
            {copy.cancel()}
          </WButton>
        </div>
      </div>
    );
  }

  const file = fileState(passphrase, confirmation, minChars);
  return (
    <div className="recovery-flow">
      <h4>{copy.title()}</h4>
      {/* Not while replacing: that is only about the account key. */}
      {!replacement && (
        <section aria-labelledby="recovery-library-key">
          <h5 id="recovery-library-key">{copy.libraryKeyTitle()}</h5>
          <WSettingsNote>{copy.libraryKeyHelp()}</WSettingsNote>
          <WButton link onClick={onOpenLibraryKey}>
            {copy.openLibraryKey()}
          </WButton>
        </section>
      )}
      <section aria-labelledby="recovery-account-key">
        <h5 id="recovery-account-key">{copy.accountKeyTitle()}</h5>
        <WSettingsNote>{copy.accountKeyHelp()}</WSettingsNote>
        <WordsGrid words={words} />
        <WordsQr words={words} px={140} />
        <div className="w-setting-inline">
          <WButton onClick={copyWords}>{copy.copyWords()}</WButton>
          <WButton onClick={() => window.print()}>{copy.printQr()}</WButton>
          <span role="status" aria-live="polite">
            {copied ? copy.copied() : ""}
          </span>
        </div>
        <h5>{copy.saveAsFile()}</h5>
        <WTextField label={copy.filePassphrase()} type="password" value={passphrase} autoComplete="off" onChange={setPassphrase} />
        <WTextField
          label={copy.fileConfirm()}
          type="password"
          value={confirmation}
          autoComplete="off"
          error={file.mismatch ? t("The two passphrases do not match.") : null}
          onChange={setConfirmation}
        />
        <WSettingsNote>{copy.fileNote()}</WSettingsNote>
        <div className="w-setting-inline">
          <WButton disabled={!file.canSave} onClick={saveFile}>
            {copy.saveFile()}
          </WButton>
          <span role="status" aria-live="polite">
            {fileNote === "saved" ? copy.fileSaved() : fileNote === "failed" ? copy.fileFailed() : ""}
          </span>
        </div>
      </section>
      {replacement && <WNotice tone="warning">{copy.replaceWarning()}</WNotice>}
      <WNotice tone="warning">{copy.warning()}</WNotice>
      <div className="w-setting-inline">
        <WButton variant="primary" disabled={words.length === 0} onClick={goToCheck}>
          {copy.next()}
        </WButton>
        <WButton onClick={cancel}>{copy.cancel()}</WButton>
      </div>
      <PrintPortal
        words={words}
        copy={{
          notice: copy.accountKeyHelp(),
          footer: copy.warning(),
        }}
      />
    </div>
  );
}
