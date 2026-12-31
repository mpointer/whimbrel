// The Clients tab on the made-up files (today is Wednesday, January 13, 2027).

import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientThreadsView } from "../../generated/types";
import made from "../../generated/clientThreads.json";
import { resetWorkWord } from "../../useWorkWord";
import { ClientThreadList, HomeTopBar } from "./ClientThreads";
import { lanePosition, lastTab, placeMarks, rememberPins, rememberTab, rowSentence, statusText, threadsWindow, withPeople } from "./threadsModel";

const read = made as unknown as ClientThreadsView;
const NOW = new Date(2027, 0, 13, 12).getTime();
const acme = read.rows[0];

/** The tests have no browser: a store in memory. */
const memory = () => {
  const kept = new Map<string, string>();
  return { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v), clear: () => kept.clear() };
};

const draw = (over: Partial<Parameters<typeof ClientThreadList>[0]> = {}) =>
  renderToStaticMarkup(<ClientThreadList read={read} failed={false} retry={vi.fn()} now={NOW} onOpenTarget={vi.fn()} only={null} onShowOnly={vi.fn()} briefFor={() => null} firstUse={() => <p>first use</p>} {...over} />);

beforeAll(() => {
  const store = memory();
  vi.stubGlobal("localStorage", store);
  vi.stubGlobal("window", { localStorage: store });
});
beforeEach(() => localStorage.clear());

describe("threads model", () => {
  it("reads from a week back to the end of the day a week ahead", () => {
    const { start, end } = threadsWindow(NOW);
    expect(start).toBe(new Date(2027, 0, 6).getTime());
    expect(end).toBe(new Date(2027, 0, 21).getTime() - 1);
  });

  it("writes a row as one sentence", () => {
    expect(statusText(acme, "en", NOW)).toBe("1 overdue");
    expect(rowSentence(acme, "en", NOW)).toMatch(/^Acme Co\. 1 overdue\. You owe 2, owed to you 1\. Next meeting .+\.$/);
  });

  it("has words for every status", () => {
    const as = (over: object) => statusText({ ...acme, ...over }, "en", NOW);
    expect(as({ status: "due_soon", dueDate: "2027-01-15" })).toBe("Due Fri");
    expect(as({ status: "due_soon", dueDate: null })).toBe("Due");
    expect(as({ status: "waiting" })).toBe("Waiting on them");
    expect(as({ status: "on_track" })).toBe("On track");
    expect(as({ status: "quiet", quietDays: 1, quietHereOnly: false })).toBe("Quiet 1 day");
    expect(as({ status: "quiet", quietDays: 14, quietHereOnly: false })).toBe("Quiet 14 days");
    expect(as({ status: "quiet", quietHereOnly: true })).toBe("Quiet on this computer");
  });

  it("names one or two people and counts the rest", () => {
    expect(withPeople([])).toBeNull();
    expect(withPeople(["Dana"])).toBe("with Dana");
    expect(withPeople(["Dana", "Lee", "Kim", "Ana"])).toBe("with Dana, Lee +2");
  });

  it("keeps the last contact, today and the next date when narrow", () => {
    const mark = (day: string, kind: "meeting" | "email" | "due" | "note") => ({ atUnixMs: 0, count: 1, day, kind, title: day });
    const placed = placeMarks([mark("2027-01-07", "meeting"), mark("2027-01-11", "email"), mark("2027-01-12", "note"), mark("2027-01-13", "note"), mark("2027-01-15", "due"), mark("2027-01-15", "meeting")], NOW);
    expect(placed.map((p) => p.narrow)).toEqual([false, true, false, true, true, false]);
    expect([lanePosition(0), lanePosition(-30), lanePosition(7)]).toEqual([50, 50 - 7 * 6.6, 50 + 7 * 6.6]);
  });

  it("opens on Clients the first time and then on the last tab", () => {
    expect(lastTab()).toBe("clients");
    rememberTab("today");
    expect(lastTab()).toBe("today");
  });
});

describe("Clients list, as drawn", () => {
  it("has the rows in the core's order, each read as one sentence, with the word at the end and a key", () => {
    const out = draw();
    const at = read.rows.slice(0, 8).map((r) => out.indexOf(`aria-label="${r.topic.name}. `));
    expect(at.every((i) => i >= 0)).toBe(true);
    expect([...at].sort((a, b) => a - b)).toEqual(at);
    expect(out).toContain(">Waiting on them<");
    expect(out).toContain("Screen work");
  });

  it("names each mark and says when one has no page", () => {
    const out = draw();
    expect(out).toContain('aria-label="Meeting: Weekly call, Wed, Jan 6"');
    expect(out).toMatch(/aria-label="Due: Send the revised scope[^"]*"[^>]*aria-disabled="true"/);
  });

  it("shows eight rows until Show all", () => {
    const rows = Array.from({ length: 10 }, (_, i) => ({ ...acme, topic: { topicId: i + 1, key: `k${i}`, name: `Made up ${i}` } }));
    const out = draw({ read: { namedTopics: 10, rows } });
    expect(out.match(/<li class="th-client"/g)).toHaveLength(8);
    expect(out).toContain("Show all");
  });

  it("puts a pinned row first", () => {
    rememberPins([read.rows[2].topic.key]);
    const out = draw();
    expect(out.indexOf(`aria-label="${read.rows[2].topic.name}. `)).toBeLessThan(out.indexOf(`aria-label="${read.rows[0].topic.name}. `));
  });

  it("says what could not be loaded", () => {
    expect(draw({ read: null, failed: true })).toContain("Clients could not be loaded.");
  });
});

it("draws first use, and no list, until a topic is named", () => {
  const out = draw({ read: { namedTopics: 0, rows: [] } });
  expect(out).toBe("<p>first use</p>");
});

describe("closing the list", () => {
  it("keeps the heading, the count and the overdue count, and hides the rows", () => {
    localStorage.setItem("whimbrel.home.closedSections", '["clients.threads"]');
    const out = draw();
    expect(out).toContain('aria-expanded="false"');
    expect(out).toMatch(/<div class="th-grid" hidden="">/);
    expect(out).toMatch(/th-overdue">\d+ overdue/);
    // One client chosen by name always shows.
    expect(draw({ only: acme.topic.topicId })).toContain('<div class="th-grid">');
  });
});

describe("the chosen word", () => {
  it("names the tab, the list, the load error and the kind", () => {
    resetWorkWord({ stored: { word: "account", one: "", many: "" } });
    const bar = renderToStaticMarkup(<HomeTopBar tab="clients" onTab={vi.fn()} onStartRecording={vi.fn()} startDisabled={false} onAsk={vi.fn()} onNewNote={null} />);
    expect(bar).toContain(">Accounts</button>");
    expect(bar).not.toContain("Clients");
    const list = draw();
    expect(list).toContain("Accounts and topics");
    expect(list).toContain("<small>Account</small>");
    expect(draw({ read: null, failed: true })).toContain("Accounts could not be loaded.");
    resetWorkWord();
    expect(draw()).toContain("Clients and topics");
  });
});
