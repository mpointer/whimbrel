import type { SectionProps } from "../types";
import { BackupsCard } from "./devices/BackupsCard";
import { DevicesListCard } from "./devices/DevicesListCard";
import { PhoneCard } from "./devices/PhoneCard";
import { RestoreEntryCard } from "./devices/RestoreEntryCard";
import { SyncStatusCard } from "./devices/SyncStatusCard";
import { TellAFriendCard } from "./devices/TellAFriendCard";
import { useSyncStatus } from "./devices/useSyncStatus";

/** Sync & Devices: sync (turn on, approve, the way past the device limit), the devices on the account, the phone beta, and Tell a friend (a copied message, no account needed). Same commands as the old Sync card. */
export function DevicesSection({ onSection }: SectionProps) {
  const sync = useSyncStatus();
  const ready = sync.view?.state === "ready";
  return (
    <>
      <SyncStatusCard sync={sync} />
      <RestoreEntryCard state={sync.view?.state} />
      {ready && <BackupsCard onSection={onSection} />}
      {ready && <DevicesListCard />}
      <PhoneCard ready={ready} />
      <TellAFriendCard />
    </>
  );
}
