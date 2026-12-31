// "Show only this client" on the Today tab: its meetings and events stay, by the topic of each. Memory blocks have no
// topic, so the row's screen-work marks for today decide which of those stay.

import { useEffect, useState } from "react";
import { topicLookup, type DayBlock } from "../../api";
import type { MeetingRow, ScheduleView, ThreadRowView, TopicLookup, UpcomingView } from "../../generated/types";
import { dayOffset } from "./threadsModel";

const eventKey = (id: string) => `event-${id}`;
const meetingKey = (id: number) => `meeting-${id}`;

export interface TodayParts {
  schedule: ScheduleView | null;
  earlier: MeetingRow[];
  upcoming: UpcomingView | null;
  blocks: DayBlock[];
}

/** The parts for one client; `mine` holds the keys of the events and meetings that belong to it. The meeting being
 *  recorded (`recording`) stays whoever it is with, as on the Mac: a recording is never hidden. */
export function onlyClient(parts: TodayParts, mine: ReadonlySet<string>, row: ThreadRowView | undefined, now: number, recording: number | null = null): TodayParts {
  const held = (id: number) => id === recording || mine.has(meetingKey(id));
  const event = (e: { eventId: string; recordedMeetingId?: number | null }) => mine.has(eventKey(e.eventId)) || (e.recordedMeetingId != null && held(e.recordedMeetingId));
  const meeting = (m: MeetingRow) => held(m.id);
  const worked = (row?.marks ?? []).filter((m) => m.kind === "screen_work" && dayOffset(m.day, now) === 0).map((m) => m.atUnixMs);
  return {
    schedule: parts.schedule && { ...parts.schedule, events: parts.schedule.events.filter(event), earlierToday: parts.schedule.earlierToday.filter(meeting) },
    earlier: parts.earlier.filter(meeting),
    upcoming: parts.upcoming && { ...parts.upcoming, days: parts.upcoming.days.map((d) => ({ ...d, events: d.events.filter(event) })).filter((d) => d.events.length > 0) },
    blocks: parts.blocks.filter((b) => worked.some((at) => at >= b.start_unix_ms && at <= b.end_unix_ms)),
  };
}

const NONE: { topicId: number | null; mine: ReadonlySet<string> } = { topicId: null, mine: new Set() };

/** Which events and meetings belong to `topicId`. `waiting` until the first answer for that client, so that Today never
 *  shows an empty day it has not read; a lookup that fails calls `onFail`. */
export function useClientKeys(parts: TodayParts, topicId: number | null, onFail: () => void): { mine: ReadonlySet<string>; waiting: boolean } {
  const [found, setFound] = useState(NONE);
  const events = [...(parts.schedule?.events ?? []), ...(parts.upcoming?.days.flatMap((d) => d.events) ?? [])];
  const meetings = [...(parts.schedule?.earlierToday ?? []), ...parts.earlier];
  const wanted: [string, TopicLookup][] = [
    ...events.map((e): [string, TopicLookup] => [eventKey(e.eventId), { kind: "event", id: e.eventId, title: e.title }]),
    ...meetings.map((m): [string, TopicLookup] => [meetingKey(m.id), { kind: "meeting", id: m.id }]),
    ...events.flatMap((e): [string, TopicLookup][] => (e.recordedMeetingId != null ? [[meetingKey(e.recordedMeetingId), { kind: "meeting", id: e.recordedMeetingId }]] : [])),
  ];
  const asked = topicId == null ? "" : `${topicId}|${wanted.map(([k]) => k).join(",")}`;
  useEffect(() => {
    if (!asked) return setFound(NONE);
    let live = true;
    Promise.resolve()
      .then(() => topicLookup(wanted.map(([, item]) => item)))
      .then(
        (refs) => live && setFound({ topicId, mine: new Set(wanted.filter((_, i) => refs?.[i]?.topicId === topicId).map(([key]) => key)) }),
        () => live && onFail(),
      );
    return () => {
      live = false;
    };
    // `asked` names everything that is looked up.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked]);
  return { mine: found.mine, waiting: topicId != null && found.topicId !== topicId };
}
