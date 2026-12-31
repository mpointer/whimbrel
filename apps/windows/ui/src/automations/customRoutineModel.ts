import { t } from "../l10n";
import { customOnThisPc, customSetUp } from "../settings/customServer";
import { skipReasonText } from "./automationsModel";
import type {
  ActionView,
  CustomCadence,
  CustomRoutine,
  CustomSource,
  CustomWindow,
  Provider,
  RoutineView,
  RoutingSettings,
  RunNowView,
} from "../generated/types";

// Custom routines (docs/superpowers/specs/2026-11-29-custom-routines-design.md): what the New routine dialog
// says and decides, apart from the component. The Mac's WhimbrelUI CustomRoutines model says the same words.

/** Core's limit (`memory::custom_routine::MAX_CUSTOM_ROUTINES`). Core enforces it; the screen explains it. */
export const MAX_CUSTOM_ROUTINES = 10;
export const MAX_NAME = 60;
export const MAX_INSTRUCTIONS = 2000;

/** Every source, in the order the dialog lists them. */
export const SOURCES: readonly CustomSource[] = ["meetings", "transcripts", "calendar", "routine_results", "captured_notes", "gmail"];
/** A new routine reads these; captured notes and Gmail stay off unless chosen (owner decision 5). */
export const DEFAULT_SOURCES: readonly CustomSource[] = ["meetings", "transcripts", "calendar", "routine_results"];

export type CadenceKind = CustomCadence["kind"];

/** What the dialog edits. `days` is ISO weekday numbers (1 Monday to 7 Sunday); `day` is the weekly one. */
export interface CustomDraft {
  name: string;
  instructions: string;
  cadence: CadenceKind;
  days: number[];
  day: number;
  time: string;
  sources: CustomSource[];
  window: CustomWindow;
  notify: boolean;
  proposeDraft: boolean;
  enabled: boolean;
}

/** What `routine_custom_save` takes (core `CustomRoutineInput`, snake_case on the wire). */
export interface CustomRoutineInput {
  name: string;
  instructions: string;
  cadence: CustomCadence;
  schedule_hhmm: string;
  sources: CustomSource[];
  window: CustomWindow;
  notify: boolean;
  propose_gmail_draft: boolean;
  enabled: boolean;
}

export function newDraft(): CustomDraft {
  return {
    name: "",
    instructions: "",
    cadence: "daily",
    days: [1, 2, 3, 4, 5],
    day: 5,
    time: "09:00",
    sources: [...DEFAULT_SOURCES],
    window: "since_last_run",
    notify: true,
    proposeDraft: false,
    enabled: true,
  };
}

/** The dialog opened on an existing custom routine. */
export function draftOf(routine: Pick<RoutineView, "name" | "schedule" | "enabled">, custom: CustomRoutine): CustomDraft {
  const base = newDraft();
  const c = custom.cadence;
  return {
    name: routine.name,
    instructions: custom.instructions,
    cadence: c.kind,
    days: c.kind === "weekdays" ? [...c.days] : base.days,
    day: c.kind === "weekly" ? c.day : base.day,
    time: /^\d{2}:\d{2}$/.test(routine.schedule) ? routine.schedule : base.time,
    sources: SOURCES.filter((s) => custom.sources.includes(s)),
    window: custom.window,
    notify: custom.notify,
    proposeDraft: custom.propose_gmail_draft,
    enabled: routine.enabled,
  };
}

export function cadenceOf(d: Pick<CustomDraft, "cadence" | "days" | "day">): CustomCadence {
  switch (d.cadence) {
    case "daily":
      return { kind: "daily" };
    case "weekdays":
      return { kind: "weekdays", days: [...d.days].sort((a, b) => a - b) };
    case "weekly":
      return { kind: "weekly", day: d.day };
    case "after_meeting":
      return { kind: "after_meeting" };
  }
}

/** What Save sends. Gmail is dropped when it cannot be offered, so a hidden box can never be on. */
export function inputOf(d: CustomDraft, gmailOffered: boolean): CustomRoutineInput {
  return {
    name: d.name.trim(),
    instructions: d.instructions.trim(),
    cadence: cadenceOf(d),
    schedule_hhmm: d.time,
    sources: d.sources.filter((s) => gmailOffered || s !== "gmail"),
    window: d.window,
    notify: d.notify,
    propose_gmail_draft: d.proposeDraft,
    enabled: d.enabled,
  };
}

/** Why Save cannot be pressed yet, or null. Core checks the same rules and has the last word. */
export function problem(d: CustomDraft, gmailOffered: boolean): string | null {
  if (d.name.trim() === "") return t("Give the routine a name.");
  if ([...d.name.trim()].length > MAX_NAME) return t("Use a shorter name.");
  if (d.instructions.trim() === "") return t("Say what the routine should do.");
  if ([...d.instructions.trim()].length > MAX_INSTRUCTIONS) return t("Use shorter instructions.");
  if (d.cadence !== "after_meeting" && !/^\d{2}:\d{2}$/.test(d.time)) return t("Use a time like 08:30.");
  if (d.cadence === "weekdays" && d.days.length === 0) return t("Pick at least one day.");
  if (inputOf(d, gmailOffered).sources.length === 0) return t("Pick at least one thing to read.");
  return null;
}

/** The checkbox label for a source. */
export function sourceLabel(s: CustomSource): string {
  switch (s) {
    case "meetings":
      return t("Meetings and their summaries");
    case "transcripts":
      return t("Transcripts");
    case "calendar":
      return t("Calendar events");
    case "routine_results":
      return t("Past routine results");
    case "captured_notes":
      return t("Captured notes (screen activity)");
    case "gmail":
      return t("Gmail threads");
  }
}

/** A source inside a sentence ("Each run reads meetings and their summaries, ..."). */
export function sourceInSentence(s: CustomSource): string {
  switch (s) {
    case "meetings":
      return t("meetings and their summaries");
    case "transcripts":
      return t("transcripts");
    case "calendar":
      return t("calendar events");
    case "routine_results":
      return t("past routine results");
    case "captured_notes":
      return t("captured notes");
    case "gmail":
      return t("Gmail threads");
  }
}

export function windowLabel(w: CustomWindow): string {
  switch (w) {
    case "since_last_run":
      return t("Since the last run");
    case "last_day":
      return t("The last day");
    case "last_week":
      return t("The last 7 days");
  }
}

function windowInSentence(d: Pick<CustomDraft, "cadence" | "window">): string {
  if (d.cadence === "after_meeting") return t("for that meeting only");
  switch (d.window) {
    case "since_last_run":
      return t("since the last run");
    case "last_day":
      return t("from the last day");
    case "last_week":
      return t("from the last 7 days");
  }
}

const list = (items: string[], locale: string): string => new Intl.ListFormat(locale, { style: "long", type: "conjunction" }).format(items);

/** The line at the bottom of the dialog: exactly what each run reads. */
export function readsSentence(d: CustomDraft, gmailOffered: boolean, locale: string): string {
  const sources = inputOf(d, gmailOffered).sources;
  if (sources.length === 0) return t("Pick at least one thing to read.");
  return t("Each run reads {sources}, {window}.", { sources: list(sources.map(sourceInSentence), locale), window: windowInSentence(d) });
}

/** "Read: meetings and their summaries and transcripts." under a custom run's result; null for a built-in. */
export function readLine(sources: readonly CustomSource[], locale: string): string | null {
  if (sources.length === 0) return null;
  return t("Read: {sources}.", { sources: list(sources.map(sourceInSentence), locale) });
}

// The custom server has its own sentence in `hostedNote`.
const PROVIDER_NAMES: Record<Exclude<Provider, "custom">, string> = {
  ollama: "Ollama",
  anthropic: "Anthropic",
  openai: "OpenAI",
  google: "Google",
  openrouter: "OpenRouter",
  whimbrel: "Whimbrel AI",
};

/**
 * The hosted-model note for a routine on `modelPref` ("default", "cheapest" or "<provider>/<model>"), or null
 * when what it reads stays on this PC (Local-only, or Ollama). "Cheapest" can land on any provider with a key, so
 * that note names none.
 */
export function hostedNote(modelPref: string, routing: Pick<RoutingSettings, "localOnly" | "preferredProvider" | "customBaseUrl" | "customModel"> | null): string | null {
  if (!routing || routing.localOnly) return null;
  if (modelPref === "cheapest") return t("This routine may send what it reads to a hosted AI provider each time it runs.");
  const provider = (modelPref === "default" || !modelPref.includes("/") ? routing.preferredProvider : modelPref.split("/")[0]) as Provider;
  // Not set up: Ollama runs it.
  if (provider === "custom") return !customSetUp(routing) || customOnThisPc(routing) ? null : t("This routine sends what it reads to your custom server each time it runs.");
  if (provider === "ollama" || !(provider in PROVIDER_NAMES)) return null;
  return t("This routine sends what it reads to {provider} each time it runs.", { provider: PROVIDER_NAMES[provider] });
}

/** The New routine button's note at the limit, or null while another can be made. */
export function limitNote(routines: readonly Pick<RoutineView, "kind">[]): string | null {
  const count = routines.filter((r) => r.kind === "custom").length;
  return count >= MAX_CUSTOM_ROUTINES
    ? t("You have {max} custom routines, the most allowed. Delete one to make another.", { max: String(MAX_CUSTOM_ROUTINES) })
    : null;
}

const weekdayName = (iso: number, locale: string, style: "long" | "short"): string =>
  // 2026-01-05 is a Monday, so ISO day n is January 4 + n.
  new Intl.DateTimeFormat(locale, { weekday: style }).format(new Date(2026, 0, 4 + iso));

/** Weekday choices for the dialog, Monday first. */
export const WEEKDAYS: readonly number[] = [1, 2, 3, 4, 5, 6, 7];
export const weekdayLabel = (iso: number, locale: string): string => weekdayName(iso, locale, "long");
export const weekdayShort = (iso: number, locale: string): string => weekdayName(iso, locale, "short");

function clock(hhmm: string, locale: string): string {
  const [h, m] = hhmm.split(":").map(Number);
  return Number.isFinite(h) && Number.isFinite(m) ? new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(new Date(2026, 0, 1, h, m)) : hhmm;
}

/** When a custom routine runs, for its row. */
export function customWhen(cadence: CustomCadence, schedule: string, locale: string): string {
  const time = clock(schedule, locale);
  switch (cadence.kind) {
    case "daily":
      return t("Every day at {time}", { time });
    case "weekdays":
      return t("{days} at {time}", { days: list([...cadence.days].sort((a, b) => a - b).map((d) => weekdayShort(d, locale)), locale), time });
    case "weekly":
      return t("Every {day} at {time}", { day: weekdayLabel(cadence.day, locale), time });
    case "after_meeting":
      return t("After each meeting");
  }
}

/** What Run now did, in words. */
export function runNowMessage(name: string, result: RunNowView, locale: string): string {
  switch (result.outcome) {
    case "ran":
      if (result.count > 0) return t("Ran {name}. The result is in History.", { name });
      return result.skipped
        ? t("{name} didn't run. {reason}", { name, reason: skipReasonText(result.skipped, locale) })
        : t("{name} didn't run. The spend cap or a budget stopped it.", { name });
    case "recording":
      return t("A meeting is recording. Routines wait until it ends.");
    case "notRunnable":
      return t("This routine runs before each meeting, not on demand.");
  }
}

// --- the email draft card --------------------------------------------------------------------------------

type EmailDraft = Extract<ActionView, { kind: "emailDraft" }>;

/** What Copy puts on the clipboard. */
export function draftText(draft: Pick<EmailDraft, "to" | "subject" | "body">): string {
  return `${t("To: {to}", { to: draft.to })}\n${t("Subject: {subject}", { subject: draft.subject })}\n\n${draft.body}`;
}
