import { describe, expect, it } from "vitest";
import type { ApprovalView, HostView, RoutineKind, RoutineView, RunView, TickProblemView } from "../generated/types";
import {
  accountLine,
  actionDetail,
  actionHeadline,
  autoApproveNote,
  canApprove,
  canChooseHost,
  canToggle,
  description,
  fastHostPoll,
  starterRoutines,
  starterWhen,
  formatRange,
  formatWhen,
  skipNoteText,
  skipReasonText,
  tickProblemText,
  hasModelPicker,
  hasSchedule,
  hostAny,
  lastRunLine,
  modelPrefValue,
  needsAccountPicker,
  noApprovals,
  noOtherDevices,
  outcomeLabel,
  routinesIntro,
  runHeading,
  scheduleChanged,
  unavailableNote,
  waitingLabel,
} from "./automationsModel";

const routine = (over: Partial<RoutineView> = {}): RoutineView => ({
  id: 1,
  name: "Daily Brief",
  kind: "dailyBrief",
  schedule: "08:30",
  enabled: true,
  writes: false,
  autoApprove: false,
  runNow: true,
  unavailable: null,
  lastRun: null,
  modelPref: "default",
  callsModel: true,
  ...over,
});

describe("model picker", () => {
  const options = [
    { value: "default", label: "Default (Ollama)" },
    { value: "cheapest", label: "Cheapest model you have" },
    { value: "anthropic/claude-haiku-4-5", label: "Anthropic (claude-haiku-4-5)" },
  ];

  it("shows the saved preference while it is still offered, else Default", () => {
    expect(modelPrefValue(routine({ modelPref: "cheapest" }), options)).toBe("cheapest");
    expect(modelPrefValue(routine({ modelPref: "google/gemini-2.5-pro" }), options)).toBe("default");
    expect(modelPrefValue(routine(), [])).toBe("default");
  });

  it("appears only on routines that call a model and can run here", () => {
    expect(hasModelPicker(routine())).toBe(true);
    expect(hasModelPicker(routine({ callsModel: false }))).toBe(false);
    expect(hasModelPicker(routine({ unavailable: "Connect Gmail first." }))).toBe(false);
  });
});

const run = (over: Partial<RunView> = {}): RunView => ({
  id: 1,
  routineId: 1,
  routineName: "Daily Brief",
  ranAtUnixMs: new Date(2026, 9, 8, 8, 31).getTime(),
  sources: [],
  outcome: "success",
  summary: "Yesterday you shipped the Profile.",
  ...over,
});

const LOCALE = "en-US";

const KINDS: RoutineKind[] = ["dailyBrief", "focusTime", "eodRecap", "weeklyDigest", "replyPriorities", "meetingPrep"];

describe("descriptions", () => {
  it("cover every routine", () => {
    for (const kind of KINDS) expect(description(kind).length, kind).toBeGreaterThan(20);
  });

  it("say that a write routine waits for approval, never that it acts on its own", () => {
    for (const kind of ["focusTime", "eodRecap", "weeklyDigest"] as const) {
      expect(description(kind), kind).toMatch(/until you approve it/);
    }
  });

  it("say what the model is shown wherever a routine calls one, including that a hosted model may see it", () => {
    for (const kind of ["dailyBrief", "eodRecap", "weeklyDigest"] as const) {
      expect(description(kind), kind).toMatch(/hosted model sees it unless Local-only is on/);
    }
    expect(description("dailyBrief")).toMatch(/captures and meeting summaries/);
  });
});

describe("times and outcomes", () => {
  it("formats a time in a fixed locale", () => {
    expect(formatWhen(new Date(2026, 9, 8, 8, 31).getTime(), LOCALE)).toBe("Oct 8, 8:31 AM");
    expect(formatWhen(new Date(2026, 9, 8, 17, 5).getTime(), LOCALE)).toBe("Oct 8, 5:05 PM");
  });

  it("names each outcome the way a person would", () => {
    expect(outcomeLabel("success")).toBe("Completed");
    expect(outcomeLabel("failed")).toBe("Failed");
    expect(outcomeLabel("pending")).toBe("Waiting for approval");
    expect(outcomeLabel("rejected")).toBe("Rejected");
  });

  it("says when a routine last ran and how it went, or that it never has", () => {
    expect(lastRunLine(routine(), LOCALE)).toBe("Never run");
    expect(lastRunLine(routine({ lastRun: run() }), LOCALE)).toBe("Last ran Oct 8, 8:31 AM: completed");
    expect(lastRunLine(routine({ lastRun: run({ outcome: "failed" }) }), LOCALE)).toBe("Last ran Oct 8, 8:31 AM: failed");
    expect(lastRunLine(routine({ lastRun: run({ outcome: "pending" }) }), LOCALE)).toMatch(/waiting for approval$/);
  });

  it("titles a history row with the routine and when", () => {
    expect(runHeading(run(), LOCALE)).toBe("Daily Brief, Oct 8, 8:31 AM");
  });

  it("adds where a run came from only when another device made it", () => {
    expect(runHeading(run({ originLabel: "Mike's MacBook Pro" }), LOCALE)).toBe("Daily Brief, Oct 8, 8:31 AM · from Mike's MacBook Pro");
    expect(runHeading(run({ originLabel: null }), LOCALE)).toBe("Daily Brief, Oct 8, 8:31 AM");
    expect(runHeading(run({ originLabel: undefined }), LOCALE)).toBe("Daily Brief, Oct 8, 8:31 AM");
    expect(runHeading(run({ originLabel: "" }), LOCALE)).toBe("Daily Brief, Oct 8, 8:31 AM");
  });
});

describe("what the controls allow", () => {
  it("lets a routine that can run be switched either way", () => {
    expect(canToggle(routine({ enabled: true }))).toBe(true);
    expect(canToggle(routine({ enabled: false }))).toBe(true);
  });

  it("will not let a routine that cannot run here be switched on, but lets one that somehow is on be switched off", () => {
    expect(canToggle(routine({ enabled: false, unavailable: "Not available on Windows yet." }))).toBe(false);
    expect(canToggle(routine({ enabled: true, unavailable: "Not available on Windows yet." }))).toBe(true);
  });

  it("treats a missing reason the same as no reason, so a routine is never locked by an absent field", () => {
    const missing = routine({ enabled: false, unavailable: undefined });
    expect(canToggle(missing)).toBe(true);
    expect(unavailableNote(missing)).toBeNull();
  });

  it("shows why a routine is unavailable, and nothing when it is not", () => {
    expect(unavailableNote(routine({ unavailable: "Needs Gmail connected, which Windows cannot do yet." }))).toBe("Needs Gmail connected, which Windows cannot do yet.");
    expect(unavailableNote(routine())).toBeNull();
  });

  it("gives every routine a time except Meeting Prep, which runs before each meeting", () => {
    for (const kind of KINDS) expect(hasSchedule({ kind }), kind).toBe(kind !== "meetingPrep");
  });

  it("saves a time only when it is a complete, different HH:MM", () => {
    expect(scheduleChanged("08:30", "07:05")).toBe(true);
    expect(scheduleChanged("08:30", "08:30")).toBe(false);
    for (const partial of ["", "7:05", "07:0", "ab:cd", "07:05:00"]) expect(scheduleChanged("08:30", partial), partial).toBe(false);
  });
});

// --- approvals ----------------------------------------------------------------------------------

const approval = (over: Partial<ApprovalView> = {}): ApprovalView => ({
  runId: 7,
  routineName: "Focus Time",
  ranAtUnixMs: 0,
  summary: "Focus 9 to 11",
  action: { kind: "createCalendarEvent", title: "Focus", startUnixMs: new Date(2026, 9, 8, 9, 0).getTime(), endUnixMs: new Date(2026, 9, 8, 11, 0).getTime() },
  accounts: ["me@example.com"],
  account: "me@example.com",
  blocked: null,
  ...over,
});

describe("what an approval says it will do", () => {
  it("names a calendar event and when it is", () => {
    const a = approval().action!;
    expect(actionHeadline(a)).toBe("Add “Focus” to your calendar");
    expect(actionDetail(a, LOCALE)).toBe("Thu, Oct 8, 9:00 AM to 11:00 AM");
  });

  it("names an email's recipient and subject, and shows the whole body", () => {
    const a = { kind: "sendEmail" as const, to: "me@example.com", subject: "Your day", body: "You shipped.\n\nThanks." };
    expect(actionHeadline(a)).toBe("Send “Your day” to me@example.com");
    expect(actionDetail(a, LOCALE)).toBe("You shipped.\n\nThanks.");
  });

  it("gives both days when an event crosses midnight", () => {
    const start = new Date(2026, 9, 8, 23, 0).getTime();
    const end = new Date(2026, 9, 9, 1, 0).getTime();
    expect(formatRange(start, end, LOCALE)).toBe("Thu, Oct 8, 11:00 PM to Fri, Oct 9, 1:00 AM");
  });
});

describe("when Approve is allowed", () => {
  it("allows a readable draft that has an account", () => {
    expect(canApprove(approval())).toBe(true);
  });

  it("does not allow a draft with no account to do it with, and says why", () => {
    const blocked = approval({ account: null, accounts: [], blocked: "Connect a Google Calendar account in Settings to approve this." });
    expect(canApprove(blocked)).toBe(false);
    expect(accountLine(blocked)).toBe("Connect a Google Calendar account in Settings to approve this.");
  });

  it("does not allow a draft that could not be read, and says it can still be rejected", () => {
    const unreadable = approval({ action: null });
    expect(canApprove(unreadable)).toBe(false);
    expect(accountLine(unreadable)).toMatch(/can reject it/);
  });

  it("treats missing fields like absent ones, so an approval is never locked by an omitted field", () => {
    const loose = approval({ blocked: undefined });
    expect(canApprove(loose)).toBe(true);
  });

  it("says which account will be used", () => {
    expect(accountLine(approval())).toBe("Using me@example.com");
  });

  it("offers a choice of account only when there is one to make", () => {
    expect(needsAccountPicker(approval({ accounts: ["a@x.com"] }))).toBe(false);
    expect(needsAccountPicker(approval({ accounts: ["a@x.com", "b@x.com"] }))).toBe(true);
    expect(needsAccountPicker(approval({ accounts: [] }))).toBe(false);
  });
});

describe("the waiting count and auto-approve wording", () => {
  it("says how many are waiting", () => {
    expect(waitingLabel(1)).toBe("1 waiting for approval");
    expect(waitingLabel(3)).toBe("3 waiting for approval");
    expect(noApprovals()).toMatch(/Nothing is waiting/);
  });

  it("says plainly what switching auto-approve on means, per routine", () => {
    expect(autoApproveNote("focusTime")).toBe("When on, this routine adds the event to your calendar without asking you first. You can still see what it did in History.");
    for (const kind of ["eodRecap", "weeklyDigest"] as const) expect(autoApproveNote(kind), kind).toMatch(/sends the email without asking you first/);
  });
});

// --- which device runs routines -------------------------------------------------------------------

const host = (over: Partial<HostView> = {}): HostView => ({ primaryDeviceId: "", selected: "", options: [], caption: null, ...over });

describe("the Routines run on picker", () => {
  it("starts with the Mac's wording for the default", () => {
    expect(hostAny()).toBe("Any device (default)");
  });

  it("offers a choice only when there is another device besides this PC", () => {
    expect(canChooseHost(host({ options: [] }))).toBe(false);
    expect(canChooseHost(host({ options: [{ id: "me", label: "This PC" }] }))).toBe(false);
    expect(canChooseHost(host({ options: [{ id: "me", label: "This PC" }, { id: "mac", label: "MacBook" }] }))).toBe(true);
  });

  it("says routines run on this PC unless another device is chosen", () => {
    const here = /^Routines run on this PC while Whimbrel is running\. A routine that would send/;
    expect(routinesIntro(null)).toMatch(here);
    expect(routinesIntro(host({ selected: "", caption: null }))).toMatch(here);
    expect(routinesIntro(host({ selected: "", caption: "Each device runs its own." }))).toMatch(here);
    expect(routinesIntro(host({ selected: "me", caption: null }))).toMatch(here);
    expect(routinesIntro(host({ selected: "mac", caption: "Routines run on MacBook." }))).toBe(
      "A routine that would send or add something waits for your approval first, unless you turn on approving it automatically for that routine.",
    );
  });

  it("says when there is nobody else to choose", () => {
    expect(noOtherDevices()).toMatch(/other devices appear here once sync is set up/);
  });

  it("re-checks soon only while there is nothing to choose, for the page's first minute", () => {
    const one = host({ options: [{ id: "me", label: "This PC" }] });
    const two = host({ options: [{ id: "me", label: "This PC" }, { id: "mac", label: "MacBook" }] });
    expect(fastHostPoll(null, 0)).toBe(true);
    expect(fastHostPoll(one, 5_000)).toBe(true);
    expect(fastHostPoll(two, 5_000)).toBe(false);
    expect(fastHostPoll(one, 60_000)).toBe(false);
  });
});

describe("starter routines (P2)", () => {
  it("offers the routines that are off and can run here, and nothing else", () => {
    const off = routine({ id: 2, enabled: false });
    const on = routine({ id: 3, enabled: true });
    const cannot = routine({ id: 4, enabled: false, unavailable: "Connect Gmail first." });
    expect(starterRoutines([off, on, cannot]).map((r) => r.id)).toEqual([2]);
  });

  it("says when each runs", () => {
    expect(starterWhen(routine({ kind: "dailyBrief", schedule: "16:00" }), "en-US")).toBe("Every day at 4:00 PM");
    expect(starterWhen(routine({ kind: "meetingPrep" }))).toBe("Before each calendar meeting");
  });
});

describe("why scheduled routines haven't run (#1274)", () => {
  const since = new Date(2026, 11, 9, 17, 2).getTime();
  const line = (kind: TickProblemView["kind"]) => tickProblemText({ kind, sinceUnixMs: since }, LOCALE);
  it("says routines are paused, since the first missed check", () => {
    expect(line("paused")).toBe("Scheduled routines haven't run since Dec 9, 5:02 PM. Routines are paused while a client's items are deleted. If this lasts, quit and reopen Whimbrel.");
  });
  it("says the check failed and that it tries again", () => {
    expect(line("failed")).toBe("Scheduled routines haven't run since Dec 9, 5:02 PM. Whimbrel couldn't check which routines are due. It tries again every minute.");
  });
  it("says the database didn't open, with no time", () => {
    expect(line("noStore")).toBe("Scheduled routines can't run because Whimbrel's database didn't open. Quit and reopen Whimbrel.");
  });
  it("adds what the database said when it refused the check (#1273)", () => {
    expect(tickProblemText({ kind: "failed", sinceUnixMs: since, databaseDetail: "database is locked." }, LOCALE)).toBe(
      "Scheduled routines haven't run since Dec 9, 5:02 PM. Whimbrel couldn't check which routines are due. The database said: database is locked. It tries again every minute.",
    );
    expect(tickProblemText({ kind: "failed", sinceUnixMs: since, databaseDetail: " " }, LOCALE)).toBe(line("failed"));
  });
});

describe("why a due routine was skipped (#1273)", () => {
  const at = new Date(2026, 11, 9, 9, 0).getTime();
  it("says each reason in the approved words", () => {
    expect(skipReasonText({ reason: "spendCap", resetAtUnixMs: new Date(2026, 11, 9, 19, 0).getTime() }, LOCALE)).toBe(
      "Today's AI spending limit is reached. It resets at Dec 9, 7:00 PM.",
    );
    expect(skipReasonText({ reason: "budgetSpent", provider: "openai" }, LOCALE)).toBe("Your monthly OpenAI budget is used up.");
    expect(skipReasonText({ reason: "noModelAnswered", failures: [{ kind: "other", provider: "openai", status: 500 }, { kind: "no_provider_configured" }] }, LOCALE)).toBe(
      "No AI provider is set up. Add one in Settings → AI.",
    );
    expect(skipReasonText({ reason: "noModelAnswered", failures: [] }, LOCALE)).toBe(
      "No model provider could answer. Check that Ollama is running or that a hosted provider has a key in Settings.",
    );
    expect(skipReasonText({ reason: "lastRunUnreadable", detail: "database is locked" }, LOCALE)).toBe(
      "Whimbrel couldn't read this routine's last run. The database said: database is locked",
    );
    expect(skipReasonText({ reason: "lastRunUnreadable", detail: "" }, LOCALE)).toBe("Whimbrel couldn't read this routine's last run.");
    expect(skipReasonText({ reason: "notSaved", detail: "disk I/O error" }, LOCALE)).toBe("The answer couldn't be saved. The database said: disk I/O error");
    expect(skipReasonText({ reason: "notSaved", detail: "" }, LOCALE)).toBe("The answer couldn't be saved.");
  });
  it("puts when and why on the routine's row", () => {
    expect(skipNoteText({ sinceUnixMs: at, why: { reason: "budgetSpent", provider: "openai" } }, LOCALE)).toBe(
      "Didn't run at Dec 9, 9:00 AM. Your monthly OpenAI budget is used up.",
    );
  });
});
