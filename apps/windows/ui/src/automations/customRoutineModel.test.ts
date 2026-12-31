import { describe, expect, it } from "vitest";
import type { CustomRoutine, RoutineView } from "../generated/types";
import { actionDetail, actionHeadline, canApprove, isEmailDraft, starterRoutines } from "./automationsModel";
import {
  customWhen,
  DEFAULT_SOURCES,
  draftOf,
  draftText,
  hostedNote,
  inputOf,
  limitNote,
  MAX_CUSTOM_ROUTINES,
  newDraft,
  problem,
  readLine,
  readsSentence,
  runNowMessage,
} from "./customRoutineModel";

const custom = (over: Partial<CustomRoutine> = {}): CustomRoutine => ({
  uid: "u1",
  instructions: "List what I promised.",
  cadence: { kind: "weekdays", days: [5, 1, 3] },
  sources: ["transcripts", "meetings"],
  window: "last_week",
  notify: true,
  propose_gmail_draft: false,
  updated_at_unix_ms: 1,
  ...over,
});

const row = (over: Partial<RoutineView> = {}): RoutineView => ({
  id: 9,
  name: "Promises",
  kind: "custom",
  schedule: "16:00",
  enabled: true,
  writes: false,
  autoApprove: false,
  lastRun: null,
  modelPref: "default",
  callsModel: true,
  runNow: true,
  custom: custom(),
  ...over,
});

describe("a new routine", () => {
  it("starts on, reading the four everyday sources, with captured notes and Gmail off and no draft", () => {
    const d = newDraft();
    expect(d.sources).toEqual(DEFAULT_SOURCES);
    expect(d.sources).not.toContain("captured_notes");
    expect(d.sources).not.toContain("gmail");
    expect(d.enabled && d.notify && !d.proposeDraft).toBe(true);
    expect(d.window).toBe("since_last_run");
  });

  it("needs a name, instructions and something to read before it can be saved", () => {
    const d = newDraft();
    expect(problem(d, false)).toBe("Give the routine a name.");
    expect(problem({ ...d, name: "x".repeat(61) }, false)).toBe("Use a shorter name.");
    expect(problem({ ...d, name: "Promises" }, false)).toBe("Say what the routine should do.");
    const ok = { ...d, name: "Promises", instructions: "List them." };
    expect(problem(ok, false)).toBeNull();
    expect(problem({ ...ok, instructions: "y".repeat(2001) }, false)).toBe("Use shorter instructions.");
    expect(problem({ ...ok, sources: [] }, false)).toBe("Pick at least one thing to read.");
    expect(problem({ ...ok, sources: ["gmail"] }, false)).toBe("Pick at least one thing to read.");
    expect(problem({ ...ok, cadence: "weekdays", days: [] }, false)).toBe("Pick at least one day.");
    expect(problem({ ...ok, time: "9" }, false)).toBe("Use a time like 08:30.");
    expect(problem({ ...ok, cadence: "after_meeting", time: "" }, false)).toBeNull();
  });
});

describe("what Save sends", () => {
  it("round-trips an existing routine, sorts the days and keeps a Gmail source only where it is offered", () => {
    const d = draftOf(row(), custom({ sources: ["gmail", "meetings"] }));
    expect(d.sources).toEqual(["meetings", "gmail"]);
    const sent = inputOf({ ...d, name: " Promises " }, true);
    expect(sent).toEqual({
      name: "Promises",
      instructions: "List what I promised.",
      cadence: { kind: "weekdays", days: [1, 3, 5] },
      schedule_hhmm: "16:00",
      sources: ["meetings", "gmail"],
      window: "last_week",
      notify: true,
      propose_gmail_draft: false,
      enabled: true,
    });
    expect(inputOf(d, false).sources).toEqual(["meetings"]);
  });
});

describe("the dialog's reads line", () => {
  it("says exactly what each run reads and how far back", () => {
    const d = { ...newDraft(), sources: ["meetings", "transcripts"] as const, window: "last_day" as const };
    expect(readsSentence({ ...d, sources: [...d.sources] }, false, "en-US")).toBe("Each run reads meetings and their summaries and transcripts, from the last day.");
    expect(readsSentence({ ...d, sources: ["calendar"], cadence: "after_meeting" }, false, "en-US")).toBe("Each run reads calendar events, for that meeting only.");
    expect(readsSentence({ ...d, sources: [] }, false, "en-US")).toBe("Pick at least one thing to read.");
  });

  it("names the hosted provider a run sends to, and says nothing when it stays on this PC", () => {
    const routing = { localOnly: false, preferredProvider: "anthropic" as const, customBaseUrl: "", customModel: "" };
    expect(hostedNote("default", routing)).toBe("This routine sends what it reads to Anthropic each time it runs.");
    expect(hostedNote("openai/gpt-x", routing)).toBe("This routine sends what it reads to OpenAI each time it runs.");
    expect(hostedNote("cheapest", routing)).toBe("This routine may send what it reads to a hosted AI provider each time it runs.");
    expect(hostedNote("ollama/llama", routing)).toBeNull();
    expect(hostedNote("default", { ...routing, preferredProvider: "ollama" })).toBeNull();
    const custom = { ...routing, preferredProvider: "custom" as const, customModel: "m" };
    expect(hostedNote("default", { ...custom, customBaseUrl: "http://localhost:8080" })).toBeNull();
    expect(hostedNote("default", { ...custom, customBaseUrl: "192.168.1.9:8080" })).toBe("This routine sends what it reads to your custom server each time it runs.");
    expect(hostedNote("openai/gpt-x", { ...routing, localOnly: true })).toBeNull();
    expect(hostedNote("default", null)).toBeNull();
  });
});

describe("the limit", () => {
  it("explains itself only once ten custom routines exist", () => {
    const nine = Array.from({ length: MAX_CUSTOM_ROUTINES - 1 }, () => ({ kind: "custom" as const }));
    expect(limitNote([...nine, { kind: "dailyBrief" }])).toBeNull();
    expect(limitNote([...nine, { kind: "custom" }])).toBe("You have 10 custom routines, the most allowed. Delete one to make another.");
  });
});

describe("rows and results", () => {
  it("say when a custom routine runs", () => {
    expect(customWhen({ kind: "daily" }, "09:00", "en-US")).toBe("Every day at 9:00 AM");
    expect(customWhen({ kind: "weekdays", days: [5, 1] }, "16:30", "en-US")).toBe("Mon and Fri at 4:30 PM");
    expect(customWhen({ kind: "weekly", day: 7 }, "08:00", "en-US")).toBe("Every Sunday at 8:00 AM");
    expect(customWhen({ kind: "after_meeting" }, "00:00", "en-US")).toBe("After each meeting");
  });

  it("list what a custom run read, and nothing for a built-in", () => {
    expect(readLine(["meetings", "captured_notes"], "en-US")).toBe("Read: meetings and their summaries and captured notes.");
    expect(readLine([], "en-US")).toBeNull();
  });

  it("say what Run now did", () => {
    expect(runNowMessage("Promises", { outcome: "ran", count: 1 }, "en-US")).toBe("Ran Promises. The result is in History.");
    expect(runNowMessage("Promises", { outcome: "ran", count: 0 }, "en-US")).toBe("Promises didn't run. The spend cap or a budget stopped it.");
    expect(runNowMessage("Promises", { outcome: "ran", count: 0, skipped: { reason: "budgetSpent", provider: "openai" } }, "en-US")).toBe(
      "Promises didn't run. Your monthly OpenAI budget is used up.",
    );
    expect(runNowMessage("Promises", { outcome: "recording" }, "en-US")).toBe("A meeting is recording. Routines wait until it ends.");
  });

  it("never offer a custom routine as a starter", () => {
    expect(starterRoutines([row({ enabled: false, unavailable: null })])).toEqual([]);
  });
});

describe("the email draft card", () => {
  const draft = { runId: 1, routineName: "Promises", ranAtUnixMs: 1, summary: "", accounts: [], account: null, blocked: null, action: { kind: "emailDraft" as const, to: "ana@example.com", subject: "The deck", body: "Here it is." } };

  it("shows the whole draft and never says send", () => {
    expect(isEmailDraft(draft)).toBe(true);
    expect(actionHeadline(draft.action)).toBe("Email draft");
    expect(actionHeadline(draft.action).toLowerCase()).not.toContain("send");
    expect(actionDetail(draft.action, "en-US")).toBe("Here it is.");
    expect(canApprove(draft)).toBe(true);
  });

  it("copies To, Subject and the body", () => {
    expect(draftText(draft.action)).toBe("To: ana@example.com\nSubject: The deck\n\nHere it is.");
  });
});
