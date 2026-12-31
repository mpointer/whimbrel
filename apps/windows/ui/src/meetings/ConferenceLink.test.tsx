// A meeting link opens in the person's browser; a plain anchor would replace the app's own page with Zoom or Meet.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { openExternal } from "../api";
import { ConferenceLink } from "./ConferenceLink";
import workspaceSource from "./Workspace.tsx?raw";
import finishedNoteSource from "./redesign/FinishedNote.tsx?raw";

vi.mock("../api", () => ({ openExternal: vi.fn(() => Promise.resolve()) }));

const URL = "https://meet.google.com/abc-defg-hij";

describe("a meeting's join link", () => {
  beforeEach(() => vi.mocked(openExternal).mockClear());

  const press = (handler: "onClick" | "onAuxClick", button = 0) => {
    const link = ConferenceLink({ url: URL });
    const preventDefault = vi.fn();
    (link.props as Record<string, ((e: unknown) => void) | undefined>)[handler]?.({ preventDefault, button });
    return preventDefault;
  };

  it("opens in the browser and leaves the window where it is", () => {
    const preventDefault = press("onClick");
    expect(preventDefault).toHaveBeenCalled();
    expect(openExternal).toHaveBeenCalledWith(URL);
  });

  it("opens a middle click in the browser too, and leaves a right click alone", () => {
    expect(press("onAuxClick", 1)).toHaveBeenCalled();
    expect(openExternal).toHaveBeenCalledWith(URL);
    vi.mocked(openExternal).mockClear();
    expect(press("onAuxClick", 2)).not.toHaveBeenCalled();
    expect(openExternal).not.toHaveBeenCalled();
  });

  it.each([
    ["Workspace", workspaceSource],
    ["FinishedNote", finishedNoteSource],
  ])("is what %s draws", (_name, source) => {
    expect(source).toContain("<ConferenceLink url={view.conferenceLink} />");
    expect(source).not.toContain("href={view.conferenceLink}");
  });
});
