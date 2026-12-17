import { useEffect, useState } from "react";
import { backupCard } from "../../../api";
import { type PageLive, SectionPageList } from "../PageList";
import type { SectionProps } from "../types";
import { AwayDeviceLine } from "./devices/AwayDeviceLine";
import { makeBackupCard } from "./devices/backupCardModel";
import { BackupsCard } from "./devices/BackupsCard";
import { DevicesListCard } from "./devices/DevicesListCard";
import { PhoneCard, usePhoneState, type PhoneState } from "./devices/PhoneCard";
import { RestoreEntryCard } from "./devices/RestoreEntryCard";
import { SyncStatusCard } from "./devices/SyncStatusCard";
import { TellAFriendCard } from "./devices/TellAFriendCard";
import { message, useSyncStatus } from "./devices/useSyncStatus";

/** Sync & Devices. The first page keeps sync (turn on, approve, the way past the device limit), the devices on the
 *  account and a connected phone. Then the pages: the phone beta (only while it shows the beta card), Backups (only
 *  while there is a backups card, listed with its status line) and Tell a friend (issue 1338). Same commands as the old
 *  Sync card. */
export function DevicesSection({ page, onPage, onSection }: SectionProps) {
  const sync = useSyncStatus();
  const ready = sync.view?.state === "ready";
  const phone = usePhoneState(ready);

  // A page this section does not have right now (a phone that is connected, sync not ready for Backups) shows the first
  // page instead: a search for the phone card lands there once a phone is connected.
  const gone = (page === "devices.page.phone" && phone === "connected") || (page === "devices.page.backups" && sync.view != null && !ready);
  useEffect(() => {
    if (gone) onPage(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [gone]);

  if (!gone) {
    switch (page) {
      case "devices.page.phone":
        return <PhoneCard state={phone} />;
      case "devices.page.backups":
        // A search for Backups with no backups card to show goes back to the first page, as the hidden row does.
        return ready ? <BackupsCard onSection={onSection} onNothing={() => onPage(null)} /> : null;
      case "devices.page.friend":
        return <TellAFriendCard />;
    }
  }
  return (
    <>
      <SyncStatusCard sync={sync} />
      <RestoreEntryCard state={sync.view?.state} />
      {ready && <DevicesListCard />}
      {ready && <AwayDeviceLine />}
      {phone === "connected" && <PhoneCard state={phone} />}
      <DevicesPageList ready={ready} phone={phone} onPage={onPage} />
    </>
  );
}

/** The page list. The phone row is there only while the phone card is the beta card. The Backups row is there only
 *  while there is a backups card, and says the card's own status line (read with the card's own command), so a backup
 *  that needs attention (or a read that failed) shows on the first page. */
function DevicesPageList({ ready, phone, onPage }: { ready: boolean; phone: PhoneState; onPage: (id: string) => void }) {
  const [backups, setBackups] = useState<PageLive>(null);
  useEffect(() => {
    if (!ready) {
      setBackups(null);
      return;
    }
    let alive = true;
    backupCard().then(
      (v) => {
        if (!alive) return;
        const c = v ? makeBackupCard(v) : null;
        setBackups(c?.line ? { text: c.line, tone: c.tone === "warning" || c.tone === "problem" ? c.tone : undefined } : null);
      },
      // A failed read is listed with its reason, as the card shows it, not hidden.
      (e: unknown) => alive && setBackups({ text: message(e), tone: "problem" }),
    );
    return () => {
      alive = false;
    };
  }, [ready]);
  const hidden = [...(phone === "beta" ? [] : ["devices.page.phone"]), ...(backups ? [] : ["devices.page.backups"])];
  return <SectionPageList section="devices" onPage={onPage} hidden={hidden} live={{ "devices.page.backups": backups }} />;
}
