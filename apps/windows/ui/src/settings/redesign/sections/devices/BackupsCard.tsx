import { useCallback, useEffect, useRef, useState } from "react";
import { appStatus, backupBackUpNow, backupCard, backupCardNow, backupPause, backupResume, backupTestRestoreNow, backupTryAgain, checkForUpdates, openExternal, restoredLibraryView, restoreIndexingPercent, syncSignIn } from "../../../../api";
import type { BackupCardView } from "../../../../generated/types";
import { t } from "../../../../l10n";
import { WButton, WProgressLine, WSettingsCard, WSettingsNote, WSettingsStatusRow } from "../../../../system";
import type { SettingsSectionId } from "../../../settingsSections";
import { ConfirmKeyFlow } from "./ConfirmKeyFlow";
import { RecoveryKeyFlow } from "./RecoveryKeyFlow";
import { RestoreFlow } from "./RestoreFlow";
import { restoreCopy } from "./restoreModel";
import { testRestoreBlock } from "./testRestoreModel";
import { message } from "./useSyncStatus";
import { copyDetails, defaultFormat, makeBackupCard, type BackupButton, type BackupButtonId } from "./backupCardModel";

/** While a backup runs the bar moves every second; otherwise the card only needs to notice a change now and then. */
const RUNNING_POLL_MS = 1_000;
const IDLE_POLL_MS = 15_000;
const PRICING_URL = "https://whimbrelapp.com/pricing";

/** Backups: the state of the hosted backup, in words beside the colour, and the buttons that fit it. Shows nothing until
 *  sync is on (the Sync card above says so) and nothing on a build with no scheduler. */
export function BackupsCard({
  onSection,
  onNothing,
}: {
  onSection: (id: SettingsSectionId, anchor?: string) => void;
  /** Called when the status has come back and there is no card to show (its own page then has nothing on it). */
  onNothing?: () => void;
}) {
  const [view, setView] = useState<BackupCardView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [recovering, setRecovering] = useState(false);
  // Confirming or replacing the key on file (issue 1383).
  const [proving, setProving] = useState<"confirm" | "replace" | null>(null);
  // Restore over the library this computer has (backups phase 3, c4c).
  const [restoring, setRestoring] = useState(false);
  // A restored library is in use inside its 30 days (or going back): another restore over it is not offered.
  const [windowOpen, setWindowOpen] = useState(false);
  // How far a restored library's search index has got; null when nothing is being built (the line is then not shown).
  const [indexing, setIndexing] = useState<number | null>(null);
  const running = view?.run.kind === "running" || view?.testRestore.kind === "running";
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    // Opening the card reads the server's status when it is old; after that only the library is read.
    backupCard().then((v) => alive.current && setView(v), (e: unknown) => alive.current && setError(message(e)));
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    restoredLibraryView().then(
      (v) => alive.current && setWindowOpen(v?.shown?.kind === "choose" || v?.shown?.kind === "restartToGoBack"),
      () => {},
    );
  }, [restoring]);

  // Asks while a restored library is still being indexed, and stops asking once nothing is left to build.
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const look = () =>
      restoreIndexingPercent().then(
        (p) => {
          if (stopped || !alive.current) return;
          setIndexing(p);
          if (p !== null) timer = setTimeout(look, IDLE_POLL_MS);
        },
        () => {},
      );
    void look();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, []);

  useEffect(() => {
    const timer = setInterval(() => {
      backupCardNow().then((v) => alive.current && v && setView(v), () => {});
    }, running ? RUNNING_POLL_MS : IDLE_POLL_MS);
    return () => clearInterval(timer);
  }, [running]);

  const act = useCallback((f: () => Promise<BackupCardView | null>) => {
    setBusy(true);
    setError(null);
    f()
      .then((v) => alive.current && setView(v))
      .catch((e: unknown) => alive.current && setError(message(e)))
      .finally(() => alive.current && setBusy(false));
  }, []);

  const nothing = view != null && makeBackupCard(view) == null;
  useEffect(() => {
    if (nothing) onNothing?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nothing]);

  if (!view) return error ? <WSettingsCard id="devices.backups" title={t("Backups")} headingLevel={3} error={error} /> : null;
  const card = makeBackupCard(view);
  if (!card) return null;

  const press = (b: BackupButton) => {
    const handlers: Partial<Record<BackupButtonId, () => void>> = {
      backUpNow: () => act(backupBackUpNow),
      pause: () => act(backupPause),
      resume: () => act(backupResume),
      tryAgain: () => act(backupTryAgain),
      signIn: () => act(async () => (await syncSignIn(), backupCardNow())),
      updateWhimbrel: () => void checkForUpdates().catch((e: unknown) => setError(message(e))),
      seePlus: () => void openExternal(PRICING_URL).catch((e: unknown) => setError(message(e))),
      // Freeing space is the Storage card in Memory & Privacy.
      freeUpSpace: () => onSection("capture", "capture.storage"),
      saveRecoveryKey: () => setRecovering(true),
      confirmKey: () => setProving("confirm"),
      replaceKey: () => setProving("replace"),
      restore: () => setRestoring(true),
      copyDetails: () => {
        void appStatus()
          .then((s) => navigator.clipboard.writeText(copyDetails(view, s.version)))
          .then(() => {
            setCopied(true);
            setTimeout(() => alive.current && setCopied(false), 2_000);
          })
          .catch((e: unknown) => setError(message(e)));
      },
    };
    handlers[b.id]?.();
  };

  const buttons = card.buttons;
  const open = recovering || restoring || proving !== null;
  const test = open ? null : testRestoreBlock(view, defaultFormat());
  return (
    <WSettingsCard id="devices.backups" title={t("Backups")} headingLevel={3} error={error}>
      {card.statusText !== null ? (
        <WSettingsStatusRow label={t("Status")} live status={{ tone: card.tone, children: card.statusText }} description={card.line} />
      ) : (
        <div role="status" aria-live="polite">
          <WSettingsNote>{card.line}</WSettingsNote>
        </div>
      )}
      {card.progress !== null && <WProgressLine label={t("Backup progress")} value={card.progress} />}
      {indexing !== null && (
        <div role="status" aria-live="polite">
          <WSettingsNote>{restoreCopy.indexing(indexing)}</WSettingsNote>
        </div>
      )}
      {recovering && (
        <RecoveryKeyFlow
          onClose={() => setRecovering(false)}
          onSaved={() => {
            setRecovering(false);
            act(backupCard);
          }}
          onOpenLibraryKey={() => {
            setRecovering(false);
            onSection("capture", "capture.encryption");
          }}
        />
      )}
      {proving !== null && (
        <ConfirmKeyFlow
          replace={proving === "replace"}
          onClose={() => setProving(null)}
          onSaved={() => {
            setProving(null);
            act(backupCard);
          }}
          onOpenLibraryKey={() => {
            setProving(null);
            onSection("capture", "capture.encryption");
          }}
        />
      )}
      {restoring && <RestoreFlow existing onClose={() => setRestoring(false)} />}
      {test && (
        <div role="status" aria-live="polite">
          {test.statusText !== null ? (
            <WSettingsStatusRow label={t("Test restore")} live status={{ tone: test.tone, children: test.statusText }} description={test.line} />
          ) : (
            <WSettingsNote>{test.line}</WSettingsNote>
          )}
          <WButton variant="secondary" disabled={busy || !test.button.enabled} onClick={() => act(backupTestRestoreNow)}>
            {test.button.label}
          </WButton>
        </div>
      )}
      {!open && buttons.length > 0 && (
        <div className="w-setting-inline">
          {buttons.map((b) => (
            <div key={b.id}>
              <WButton variant={b.primary ? "primary" : "secondary"} disabled={busy || !b.enabled || (b.id === "restore" && windowOpen)} onClick={() => press(b)}>
                {b.id === "copyDetails" && copied ? t("Copied") : b.label}
              </WButton>
              {b.reason && <WSettingsNote>{b.reason}</WSettingsNote>}
            </div>
          ))}
        </div>
      )}
    </WSettingsCard>
  );
}
