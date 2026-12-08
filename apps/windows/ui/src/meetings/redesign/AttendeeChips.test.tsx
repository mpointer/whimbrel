import { readFileSync } from "node:fs";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { AttendeeChips, AttendeeChipsView } from "./AttendeeChips";
import finishedNote from "./FinishedNote.tsx?raw";

const people = Array.from({ length: 80 }, (_, i) => `Person${i + 1} Name`);
const noop = () => {};
const catalog = readFileSync(new URL("../../l10n/Localizable.xcstrings", import.meta.url), "utf8");

describe("the attendee chips", () => {
  it("draws one line then +N more with the whole list a click away", () => {
    const html = renderToStaticMarkup(<AttendeeChipsView people={people} presentation={{ kind: "collapsed", visible: 3, hidden: 77 }} onToggle={noop} />);
    expect(html).toContain("Person1 Name");
    expect(html).toContain("Person3 Name");
    expect(html).not.toContain("Person4 Name");
    expect(html).toContain("+77 more");
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain('aria-label="Show all 80 participants"');
  });

  it("opens to everyone with Show less", () => {
    const html = renderToStaticMarkup(<AttendeeChipsView people={people} presentation={{ kind: "expanded" }} onToggle={noop} />);
    expect(html).toContain("Person80 Name");
    expect(html).toContain("Show less");
    expect(html).toContain('aria-expanded="true"');
    expect(html).not.toContain("more<");
  });

  it("shows a short list with no toggle", () => {
    const html = renderToStaticMarkup(<AttendeeChipsView people={["Ana", "Ben"]} presentation={{ kind: "all" }} onToggle={noop} />);
    expect(html).toContain("Ana");
    expect(html).toContain("Ben");
    expect(html).not.toContain("<button");
  });

  it("draws no chip before the first measure, only the hidden copy it measures", () => {
    const html = renderToStaticMarkup(<AttendeeChips people={people} />);
    expect(html).toContain("th-fin-people-pending");
    expect(html).not.toContain("th-fin-people\"");
    expect(html).toContain('aria-hidden="true"');
    expect(html).toContain('data-more="80"');
  });

  it("draws nothing for no attendees", () => {
    expect(renderToStaticMarkup(<AttendeeChips people={[]} />)).toBe("");
  });

  it("sits under the summary, not in the header above it", () => {
    expect(finishedNote).not.toContain('<p className="th-fin-attendees">{view.attendees.join(", ")}</p>');
    const summary = finishedNote.indexOf('<WNoteBlock kind="heading" author="whimbrel" text={t("Summary")} />');
    const people = finishedNote.indexOf("<AttendeeChips people={view.attendees} />");
    const decisions = finishedNote.indexOf('text={t("Decisions")}');
    expect(summary).toBeGreaterThan(-1);
    expect(people).toBeGreaterThan(summary);
    expect(decisions).toBeGreaterThan(people);
  });

  it("has the Mac's strings and their translations in the catalog", () => {
    const strings = JSON.parse(catalog).strings;
    for (const key of ["+{count} more", "Show less", "Show all {count} participants"]) {
      expect(strings[key], key).toBeDefined();
      expect(Object.keys(strings[key].localizations)).toEqual(expect.arrayContaining(["de", "es", "fr"]));
    }
  });
});

describe("the note's reading face", () => {
  const css = readFileSync(new URL("./finishedNote.css", import.meta.url), "utf8");
  it("is the app's sans under every skin, as on the Mac", () => {
    expect(css).toMatch(/--sx-font-reading: var\(--w-font-ui\);/);
    expect(css).not.toMatch(/--sx-font-reading: var\(--w-font-reading\)/);
  });
});
