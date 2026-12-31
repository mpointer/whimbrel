// The next meeting, or the recording in progress, at the top of the Clients tab. Nothing when no meeting is left today.

import type { ClientThreadsView } from "../../generated/types";
import { useL10n } from "../../l10n";
import { timeLabel } from "../../library/rows";
import { WButton } from "../../system";
import type { ScheduleState } from "../useSchedule";
import { soonLabel, type Hero } from "./homeModel";
import { withPeople } from "./threadsModel";

export function NextMeetingLine({
  hero,
  read,
  sched,
  onOpenMeeting,
  onOpenPrep,
}: {
  hero: Hero;
  read: ClientThreadsView | null;
  sched: ScheduleState;
  onOpenMeeting: (id: number) => void;
  onOpenPrep: (key: string) => void;
}) {
  const { t, locale } = useL10n();
  if (hero.kind === "live") {
    const id = hero.meetingId;
    return (
      <section className="th-next" aria-labelledby="th-next-title">
        <div>
          <h2 id="th-next-title">{hero.title}</h2>
          <p>{t("In progress")}</p>
        </div>
        {id != null ? (
          <div className="th-next-actions">
            <WButton onClick={() => onOpenMeeting(id)}>{t("Open")}</WButton>
          </div>
        ) : null}
      </section>
    );
  }
  if (hero.kind !== "next") return null;
  const e = hero.event;
  const row = read?.rows.find((r) => r.nextMeeting?.eventId === e.eventId);
  const when = [t("Today, {time}", { time: timeLabel(e.startUnixMs, locale) }), soonLabel(e.startUnixMs, sched.now), withPeople(e.attendees)].filter(Boolean).join(" \u00b7 ");
  const prepKey = e.prepKey;
  return (
    <section className="th-next" aria-labelledby="th-next-title">
      <div>
        <h2 id="th-next-title">{t("Next: {title}", { title: e.title })}</h2>
        <p>{when}</p>
        {row ? (
          <p>
            {t("You owe {count}", { count: row.youOwe })}, {t("Owed to you {count}", { count: row.owedToYou })}
            {row.overdue > 0 ? (
              <>
                {" "}
                <b className="th-overdue">{t("{count} overdue", { count: row.overdue })}</b>
              </>
            ) : null}
          </p>
        ) : null}
      </div>
      <div className="th-next-actions">
        {prepKey ? <WButton onClick={() => onOpenPrep(prepKey)}>{t("Open brief")}</WButton> : null}
        {!sched.schedule?.recording ? <WButton onClick={() => sched.start(e.eventId)}>{sched.starting === e.eventId ? t("Starting\u2026") : t("Start")}</WButton> : null}
      </div>
    </section>
  );
}
