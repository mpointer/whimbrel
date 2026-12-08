import { describe, expect, it } from "vitest";
import type { BackupCardView } from "../generated/types";
import { removalCopy, removalOffered, removalReceiptLine } from "./backupRemoval";

const card = (over: Partial<BackupCardView> = {}, access = "full", available = true): BackupCardView =>
  ({
    enabled: true,
    keyConfirmed: true,
    status: { available, access, eligible: true, bytesStored: 0, hardCapBytes: 1, hardCapReached: false, softCapReached: false, reconfirmNeeded: false },
    ...over,
  }) as BackupCardView;

describe("when the box is offered", () => {
  it("is offered for a plan with backups and for one that only restores", () => {
    expect(removalOffered(card())).toBe(true);
    expect(removalOffered(card({}, "restore_only"))).toBe(true);
  });

  it("is not offered when backups are off, the key is not saved, the server says none or nothing is known", () => {
    expect(removalOffered(card({ enabled: false }))).toBe(false);
    expect(removalOffered(card({ keyConfirmed: false }))).toBe(false);
    expect(removalOffered(card({}, "none"))).toBe(false);
    expect(removalOffered(card({}, "full", false))).toBe(false);
    expect(removalOffered(card({ status: null }))).toBe(false);
    expect(removalOffered(null)).toBe(false);
    expect(removalOffered(undefined)).toBe(false);
  });
});

describe("the words", () => {
  it("are the contract's", () => {
    expect(removalCopy.label()).toBe("Remove from backups too");
    expect(removalCopy.helper()).toBe("Deletes all your current backups and makes a new one tonight.");
    expect(removalCopy.confirm()).toBe("This deletes every backup you have, not only this client's. Older history is gone for good.");
    expect(removalCopy.confirmButton()).toBe("Delete and remove backups");
    expect(removalCopy.olderBackups()).toBe("Older backups may still hold this until they expire, up to a year.");
  });

  it("the receipt says queued, removed, or nothing", () => {
    expect(removalReceiptLine("queued")).toBe("The client is deleted. Removing your backups is waiting and will happen when this computer can reach the server.");
    expect(removalReceiptLine("removed")).toBe("Your backups were removed. A new backup is starting.");
    expect(removalReceiptLine("none")).toBeNull();
    expect(removalReceiptLine(undefined)).toBeNull();
  });
});
