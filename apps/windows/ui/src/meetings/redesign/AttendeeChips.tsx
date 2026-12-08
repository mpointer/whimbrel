// The people in a meeting as chips: one line, then "+N more", which opens the whole list in place; "Show less" closes it again
// (the Mac's `WAttendeeChips`). The chips are measured once by an invisible copy, the rules in attendeeLine.ts decide how many share
// the line, and only those are drawn. Until the first measure only a line's height is drawn, so a long list is never drawn whole
// and then cut back.

import { useLayoutEffect, useRef, useState } from "react";
import { useL10n } from "../../l10n";
import { WSpeakerChip } from "../../system";
import { fitOneLine, moreProbeCounts, moreWidth, presentationFor, type AttendeeFit, type AttendeePresentation } from "./attendeeLine";

/** What the page draws for an already-measured list. */
export function AttendeeChipsView({
  people,
  presentation,
  onToggle,
}: {
  people: string[];
  presentation: AttendeePresentation;
  onToggle: () => void;
}) {
  const { t } = useL10n();
  const shown = presentation.kind === "collapsed" ? people.slice(0, presentation.visible) : people;
  return (
    <div className="th-fin-people">
      {shown.map((name, i) => (
        <WSpeakerChip key={`${i}-${name}`} name={name} size="small" />
      ))}
      {presentation.kind === "collapsed" ? (
        <button type="button" className="th-fin-people-more" aria-expanded={false} aria-label={t("Show all {count} participants", { count: people.length })} onClick={onToggle}>
          {t("+{count} more", { count: presentation.hidden })}
        </button>
      ) : presentation.kind === "expanded" ? (
        <button type="button" className="th-fin-people-more" aria-expanded={true} onClick={onToggle}>
          {t("Show less")}
        </button>
      ) : null}
    </div>
  );
}

export function AttendeeChips({ people }: { people: string[] }) {
  const { t, lang } = useL10n();
  const listRef = useRef<HTMLDivElement>(null);
  const probeRef = useRef<HTMLDivElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [fit, setFit] = useState<AttendeeFit | null>(null);
  const names = people.join("\u0000");

  useLayoutEffect(() => {
    const list = listRef.current;
    const probe = probeRef.current;
    if (!list || !probe) return;
    const measure = () => {
      const container = list.getBoundingClientRect().width;
      if (!(container > 0)) return;
      const gap = parseFloat(getComputedStyle(list).columnGap);
      const spacing = Number.isFinite(gap) ? gap : 6;
      const chips: number[] = [];
      const probes = new Map<number, number>();
      for (const el of Array.from(probe.children) as HTMLElement[]) {
        const width = el.getBoundingClientRect().width;
        if (el.dataset.more) probes.set(Number(el.dataset.more), width);
        else chips.push(width);
      }
      const next = fitOneLine(chips, (hidden) => moreWidth(hidden, probes), spacing, container);
      setFit((was) => (was && was.visible === next.visible && was.hidden === next.hidden ? was : next));
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(list);
    return () => observer?.disconnect();
  }, [names, lang]);

  if (people.length === 0) return null;
  return (
    <div className="th-fin-people-wrap" ref={listRef}>
      {fit ? <AttendeeChipsView people={people} presentation={presentationFor(fit, expanded)} onToggle={() => setExpanded((v) => !v)} /> : <div className="th-fin-people-pending" />}
      <div className="th-fin-people-probe" ref={probeRef} aria-hidden="true">
        {people.map((name, i) => (
          <WSpeakerChip key={`${i}-${name}`} name={name} size="small" />
        ))}
        {moreProbeCounts(people.length).map((count) => (
          <span key={`more-${count}`} className="th-fin-people-more" data-more={count}>
            {t("+{count} more", { count })}
          </span>
        ))}
      </div>
    </div>
  );
}
