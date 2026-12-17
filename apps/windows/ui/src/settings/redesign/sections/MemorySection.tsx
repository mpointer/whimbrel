import { SectionPageList } from "../PageList";
import type { SectionProps } from "../types";
import { FilesKeptAsideCard } from "./memory/bottom/FilesKeptAsideCard";
import { HotkeyPanelCard } from "./memory/bottom/HotkeyPanelCard";
import { LibraryEncryptionCard } from "./memory/bottom/LibraryEncryptionCard";
import { RedesignedStorageCard } from "./memory/bottom/RedesignedStorageCard";
import { RetentionKeepingCard } from "./memory/bottom/RetentionKeepingCard";
import { MemoryCard } from "./memory/top/MemoryCard";
import { NeverCapturedCard } from "./memory/top/NeverCapturedCard";
import { LeavesCard } from "./memory/top/LeavesCard";
import { YourDataCard } from "./memory/top/YourDataCard";

/** Memory & Privacy. The first page keeps what the spec never puts behind a click: Memory, Never captured, What leaves
 *  this PC (issue 1349), and the
 *  retention controls (Keeping data, then Storage with Free up space). The recording notice and reminders stay in
 *  Meetings. Then the pages: Your data (counts, Obsidian export, the Local-only line, Delete everything, Library
 *  encryption, Files kept aside while there are files) and Hotkey panel (issue 1338). */
export function MemorySection({ page, onPage, onSection, onRetentionSaved }: SectionProps) {
  switch (page) {
    case "capture.page.data":
      return (
        <>
          <YourDataCard onOpenAi={() => onSection("ai", "ai.localOnly")} />
          <LibraryEncryptionCard />
          <FilesKeptAsideCard />
        </>
      );
    case "capture.page.hotkey":
      return <HotkeyPanelCard />;
    default:
      return (
        <>
          <MemoryCard />
          <NeverCapturedCard />
          <LeavesCard />
          <RetentionKeepingCard onSaved={onRetentionSaved} />
          <RedesignedStorageCard />
          <SectionPageList section="capture" onPage={onPage} />
        </>
      );
  }
}
