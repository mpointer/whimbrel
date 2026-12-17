// What Memory & Privacy draws on its first page and on each page (issue 1338). The cards are stand-ins: this checks
// which cards each page holds, so a card the spec keeps on the first page (Memory, Never captured, Keeping data and
// Storage) cannot move behind a click without this failing. pages.test.ts checks the registry; this checks the screen.
import { describe, expect, it, vi } from "vitest";

vi.mock("./memory/top/MemoryCard", () => ({ MemoryCard: () => null }));
vi.mock("./memory/top/NeverCapturedCard", () => ({ NeverCapturedCard: () => null }));
vi.mock("./memory/top/YourDataCard", () => ({ YourDataCard: () => null }));
vi.mock("./memory/top/LeavesCard", () => ({ LeavesCard: () => null }));
vi.mock("./memory/bottom/RetentionKeepingCard", () => ({ RetentionKeepingCard: () => null }));
vi.mock("./memory/bottom/RedesignedStorageCard", () => ({ RedesignedStorageCard: () => null }));
vi.mock("./memory/bottom/LibraryEncryptionCard", () => ({ LibraryEncryptionCard: () => null }));
vi.mock("./memory/bottom/FilesKeptAsideCard", () => ({ FilesKeptAsideCard: () => null }));
vi.mock("./memory/bottom/HotkeyPanelCard", () => ({ HotkeyPanelCard: () => null }));
vi.mock("../PageList", () => ({ SectionPageList: () => null }));

import { MemorySection } from "./MemorySection";

interface El {
  type: unknown;
  props: { children?: unknown };
}
const isEl = (n: unknown): n is El => typeof n === "object" && n !== null && "type" in n && "props" in n;

/** The names of the components a page draws, in order, looking through fragments. */
function drawn(node: unknown): string[] {
  if (Array.isArray(node)) return node.flatMap(drawn);
  if (!isEl(node)) return [];
  if (typeof node.type === "function") return [(node.type as { name: string }).name];
  return drawn(node.props.children);
}

const at = (page: string | null) =>
  drawn(MemorySection({ page, onPage: () => {}, onSection: vi.fn(), onRetentionSaved: () => {}, onOpenAutomations: () => {} }));

describe("Memory & Privacy pages (issue 1338)", () => {
  it("keeps Memory, Never captured, What leaves this PC, Keeping data and Storage on the first page, then the page list", () => {
    expect(at(null)).toEqual(["MemoryCard", "NeverCapturedCard", "LeavesCard", "RetentionKeepingCard", "RedesignedStorageCard", "SectionPageList"]);
  });

  it("puts Your data, Library encryption and Files kept aside on the Your data page", () => {
    expect(at("capture.page.data")).toEqual(["YourDataCard", "LibraryEncryptionCard", "FilesKeptAsideCard"]);
  });

  it("puts the hotkey panel on its own page", () => {
    expect(at("capture.page.hotkey")).toEqual(["HotkeyPanelCard"]);
  });

  it("draws the first page for a page id it does not know", () => {
    expect(at("capture.page.gone")).toEqual(at(null));
  });
});
