// The note's body, its headings and how Whimbrel's own writing is marked (owner decision 2026-11-27): the sans body face at 15 px on a
// 24 px line in regular weight and the text colour; section headings 18 px semibold; a small sparkle beside the heading of a section
// Whimbrel wrote; no tint on its lines and no block-quote rule. The Mac's `NoteReadabilityTests` pins the same numbers.

import { readFileSync } from "node:fs";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { WNoteBlock } from ".";

const css = readFileSync(new URL("./system.css", import.meta.url), "utf8");
const rule = (selector: string): string => {
  const at = css.indexOf(`\n${selector} {`);
  expect(at, `${selector} rule`).toBeGreaterThan(-1);
  return css.slice(at, css.indexOf("}", at));
};

describe("the note's text", () => {
  it("is the sans body face at 15 px on a 24 px line, regular, in the text colour", () => {
    const block = rule(".w-note-block");
    expect(block).toMatch(/font-family: var\(--w-font-ui\)/);
    expect(block).toMatch(/font-size: 0\.9375rem/);
    expect(block).toMatch(/line-height: 1\.5rem/);
    expect(block).toMatch(/font-weight: 400/);
    expect(block).toMatch(/color: var\(--color-text-primary\)/);
    expect(block).not.toMatch(/--sx-font-reading|--w-color-ai-ink/);
  });

  it("has section headings at 18 px, semibold, in the text colour", () => {
    const heading = rule(".w-note-heading");
    expect(heading).toMatch(/font-size: 1\.125rem/);
    expect(heading).toMatch(/font-weight: 600/);
    expect(heading).toMatch(/color: var\(--color-text-primary\)/);
    expect(heading).not.toMatch(/uppercase/);
  });

  it("does not tint Whimbrel's lines or draw a block-quote rule beside them", () => {
    for (const selector of [".w-note-ai", ".w-action-ai"]) {
      const body = rule(selector);
      expect(body).not.toMatch(/border-left/);
      expect(body).not.toMatch(/--w-color-ai-ink/);
    }
    expect(css).not.toMatch(/\.w-note-heading\.w-note-ai/);
  });
});

describe("the sparkle", () => {
  const html = (node: JSX.Element) => renderToStaticMarkup(node);
  it("sits beside the heading of a section Whimbrel wrote, hidden from a screen reader, which is told in words", () => {
    const out = html(<WNoteBlock kind="heading" author="whimbrel" text="Summary" announceAi />);
    expect(out).toContain("w-note-spark");
    expect(out).toMatch(/<svg[^>]*aria-hidden="true"/);
    expect(out).toContain("Written by Whimbrel");
  });
  it("is not on a heading the person wrote, or on a line", () => {
    expect(html(<WNoteBlock kind="heading" author="you" text="Your notes" />)).not.toContain("w-note-spark");
    expect(html(<WNoteBlock kind="paragraph" author="whimbrel" text="A line." />)).not.toContain("w-note-spark");
  });
});
