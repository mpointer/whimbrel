import { describe, expect, it } from "vitest";
import made from "../../generated/clientThreads.json";
import type { ClientThreadsView } from "../../generated/types";
import { onlyClient, type TodayParts } from "./useOnlyClient";

// The made-up files: today is Wednesday, January 13, 2027.
const NOW = new Date(2027, 0, 13, 12).getTime();
const row = (made as unknown as ClientThreadsView).rows[0];

describe("Today for one client", () => {
  const event = (eventId: string) => ({ eventId, title: eventId, startUnixMs: NOW, endUnixMs: NOW + 1, attendees: [], recordedMeetingId: null, actionItemCount: 0, hasSummary: false, resumable: false });
  const meeting = (id: number) => ({ id, title: `m${id}`, tsUnixMs: NOW }) as TodayParts["earlier"][number];
  const worked = NOW - 3_600_000;
  const parts: TodayParts = {
    schedule: { events: [event("mine"), event("other")], earlierToday: [meeting(1), meeting(2)], recording: false },
    earlier: [meeting(3), meeting(4)],
    upcoming: { days: [{ date: "2027-01-14", tomorrow: true, events: [event("other")] }] },
    blocks: [
      { start_unix_ms: worked - 1000, end_unix_ms: worked + 1000, apps: [], more_apps: 0 },
      { start_unix_ms: 0, end_unix_ms: 1000, apps: [], more_apps: 0 },
    ],
  };
  const withWork = { ...row, marks: [{ atUnixMs: worked, count: 1, day: "2027-01-13", kind: "screen_work" as const, title: "Pricing sheet" }] };

  it("keeps its events and meetings, and the screen work of its marks today", () => {
    const only = onlyClient(parts, new Set(["event-mine", "meeting-2", "meeting-3"]), withWork, NOW);
    expect(only.schedule?.events.map((e) => e.eventId)).toEqual(["mine"]);
    expect(only.schedule?.earlierToday.map((m) => m.id)).toEqual([2]);
    expect(only.earlier.map((m) => m.id)).toEqual([3]);
    expect(only.upcoming?.days).toEqual([]);
    expect(only.blocks).toEqual([parts.blocks[0]]);
  });

  it("keeps the meeting being recorded, whoever it is with", () => {
    const only = onlyClient(parts, new Set(), withWork, NOW, 2);
    expect(only.schedule?.earlierToday.map((m) => m.id)).toEqual([2]);
  });
});
