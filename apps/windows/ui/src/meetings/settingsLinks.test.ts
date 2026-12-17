import { describe, expect, it } from "vitest";
import { pageFor } from "../settings/redesign/pages";
import app from "../App.tsx?raw";
import workspace from "./Workspace.tsx?raw";
import finishedNote from "./redesign/FinishedNote.tsx?raw";

describe("buttons in a meeting that open Settings", () => {
  it("Sign in to Whimbrel opens the AI page that holds Whimbrel AI", () => {
    expect(workspace).toContain('onClick={() => onOpenSettings("ai.whimbrelAI")}');
    expect(pageFor("ai", "ai.whimbrelAI")).toBe("ai.page.providers");
  });

  it("Choose a model opens the AI page that holds Preferred provider", () => {
    expect(finishedNote).toContain('onChooseModel={() => onOpenSettings?.("ai.provider")}');
    expect(pageFor("ai", "ai.provider")).toBe("ai.page.tasks");
  });

  it("the Meetings tab hands the setting on to Settings", () => {
    expect(app).toContain('onOpenSettings={(anchor) => openSettings("ai", anchor)}');
  });
});
