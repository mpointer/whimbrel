// How many attendee chips share the first line, and how many wait behind "+N more": the Mac's `WAttendeeLine`, `WAttendeeCollapse`
// and `WAttendeePresentation` (AttendeeChips.swift) as pure rules, so the page measures and these decide.

export interface AttendeeFit {
  visible: number;
  hidden: number;
}

/** What a list of attendee chips draws. */
export type AttendeePresentation =
  /** Everything fits on one line: no toggle. */
  | { kind: "all" }
  /** One line of chips, then "+N more". */
  | { kind: "collapsed"; visible: number; hidden: number }
  /** Every chip, then "Show less". */
  | { kind: "expanded" };

/** Whether a chip of `width` fits on a line that stands at `used` (the end of the last chip plus its spacing) in `container`. */
const fits = (used: number, width: number, container: number): boolean => used + width <= container + 0.5;

/**
 * The chips that fit on one line with the "+N more" chip after them. A list that fits whole shows no "+N more". A chip wider
 * than the line is clamped to it (and truncates). With no room for even one chip beside the toggle, only the toggle shows.
 */
export function fitOneLine(chipWidths: number[], moreWidth: (hidden: number) => number, spacing: number, container: number): AttendeeFit {
  const total = chipWidths.length;
  if (total === 0) return { visible: 0, hidden: 0 };
  const widths = chipWidths.map((w) => Math.min(w, container));
  // `used[k]` is where the line stands after k chips.
  const used = [0];
  let prefix = 0;
  for (const width of widths) {
    if (!fits(used[prefix], width, container)) break;
    used.push(used[prefix] + width + spacing);
    prefix += 1;
  }
  if (prefix === total) return { visible: total, hidden: 0 };
  for (let visible = Math.min(prefix, total - 1); visible >= 0; visible -= 1) {
    const hidden = total - visible;
    if (fits(used[visible], Math.min(moreWidth(hidden), container), container)) return { visible, hidden };
  }
  return { visible: 0, hidden: total };
}

/**
 * The hidden counts whose "+N more" chip is measured. The chip's width follows its digits (and, in some languages, the plural
 * form), so each digit count is measured at its smallest, its largest and a second value, and the widest answers for the class.
 */
export function moreProbeCounts(total: number): number[] {
  if (total <= 1) return [];
  const counts = new Set<number>([total]);
  for (let low = 1; low <= total; low *= 10) {
    for (const count of [low, 2 * low, low * 10 - 1]) if (count <= total) counts.add(count);
  }
  return [...counts].sort((a, b) => a - b);
}

/** The width of the "+N more" chip for `hidden` names: the widest probe with the same number of digits (all probes when that
 *  class was not measured). */
export function moreWidth(hidden: number, probes: Map<number, number>): number {
  const digits = String(hidden).length;
  const all = [...probes.entries()];
  const sameClass = all.filter(([count]) => String(count).length === digits).map(([, width]) => width);
  return Math.max(0, ...(sameClass.length > 0 ? sameClass : all.map(([, width]) => width)));
}

/** What to draw for a measured list, given whether it was opened. Every list starts collapsed. */
export function presentationFor(fit: AttendeeFit, expanded: boolean): AttendeePresentation {
  if (fit.hidden <= 0) return { kind: "all" };
  return expanded ? { kind: "expanded" } : { kind: "collapsed", visible: fit.visible, hidden: fit.hidden };
}
