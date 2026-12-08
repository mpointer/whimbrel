import { useEffect, useRef, useState } from "react";
import { backupRestoreEntry } from "../../../../api";
import type { SyncState } from "../../../../generated/types";
import { WButton, WSettingsCard } from "../../../../system";
import { RestoreFlow } from "./RestoreFlow";
import { restoreCopy as copy } from "./restoreModel";

/** The way into Restore my library, on a computer that is signed in but not yet approved (backups phase 3, task d3b).
 *  The shell decides whether to show it: it answers no in a build where the feature is off, when the account has no
 *  recovery key, and when the server cannot be reached, so a doubt never shows a button that cannot work. */
export function RestoreEntryCard({ state }: { state: SyncState | undefined }) {
  const [offered, setOffered] = useState(false);
  const [open, setOpen] = useState(false);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    if (state === undefined || state === "ready" || state === "notConfigured" || state === "notSignedIn" || state === "signingIn") {
      setOffered(false);
      return () => {
        alive.current = false;
      };
    }
    backupRestoreEntry().then(
      (yes) => alive.current && setOffered(yes),
      () => alive.current && setOffered(false),
    );
    return () => {
      alive.current = false;
    };
  }, [state]);

  if (!offered && !open) return null;
  return (
    <WSettingsCard id="devices.restore" title={copy.title()} headingLevel={3}>
      {open ? (
        <RestoreFlow onClose={() => setOpen(false)} />
      ) : (
        <div className="w-setting-inline">
          <WButton onClick={() => setOpen(true)}>{copy.title()}</WButton>
        </div>
      )}
    </WSettingsCard>
  );
}
