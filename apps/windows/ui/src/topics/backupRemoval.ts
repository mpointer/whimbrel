// "Remove from backups too" on a client delete (backups phase 3, task c7). Pure, so each rule is a test: whether the box is
// offered, and what the receipt says afterwards. The words are the approved contract's (section 2).

import type { BackupCardView } from "../generated/types";
import { t } from "../l10n";

/** The box is offered when hosted backups are on for this PC and the server lets the account keep them (a paid plan or one in
 *  its 30 day grace): the server's own `access`, never a plan name. Anything unknown offers nothing. */
export function removalOffered(card: BackupCardView | null | undefined): boolean {
  const s = card?.status;
  return !!card && card.enabled && card.keyConfirmed && !!s && s.available && s.access !== "none";
}

export const removalCopy = {
  label: () => t("Remove from backups too"),
  helper: () => t("Deletes all your current backups and makes a new one tonight."),
  confirm: () => t("This deletes every backup you have, not only this client's. Older history is gone for good."),
  confirmButton: () => t("Delete and remove backups"),
  /** With no hosted backups: the honest line instead of the box. */
  olderBackups: () => t("Older backups may still hold this until they expire, up to a year."),
  queued: () => t("The client is deleted. Removing your backups is waiting and will happen when this computer can reach the server."),
  removed: () => t("Your backups were removed. A new backup is starting."),
};

/** The receipt's line about the backups, or null when none was asked for. */
export function removalReceiptLine(outcome: "removed" | "queued" | "none" | undefined): string | null {
  if (outcome === "queued") return removalCopy.queued();
  if (outcome === "removed") return removalCopy.removed();
  return null;
}
