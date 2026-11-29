import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { SummaryMarkdown } from "./SummaryMarkdown";

const html = (text: string, ai = true) => renderToStaticMarkup(<SummaryMarkdown text={text} ai={ai} />);

describe("the summary drawn as headings and bullets", () => {
  const text = "## Pricing\n- Up to **$12** a seat\n  - From March\n- Keep the free tier\n\n### Hiring\n- Two engineers";

  it("draws a heading per topic, bullets and nested bullets, with the numbers inline", () => {
    const out = html(text);
    expect(out.match(/<h4 class="th-fin-topic">/g)).toHaveLength(2);
    expect(out).toContain("<h4 class=\"th-fin-topic\">Pricing</h4>");
    expect(out).toMatch(/<ul>\s*<li>Up to <strong>\$12<\/strong> a seat\s*<ul>\s*<li>From March<\/li>\s*<\/ul>\s*<\/li>/);
    expect(out).not.toContain("<h1");
    expect(out).not.toContain("<h2");
    expect(out).not.toContain("<h3");
  });

  it("emits no raw HTML, no script, no image and no live link from the model's text", () => {
    const out = html("## Notes\n- <script>alert(1)</script> and <b onclick=\"x()\">bold</b>\n- ![pic](https://x.test/a.png) [site](javascript:alert(1)) [ok](https://x.test/p)");
    expect(out).not.toMatch(/<script|<b[ >]|<img|<a[ >]|href=|\bonclick="/i);
    expect(out).toContain("alert(1)");
    expect(out).toContain("https://x.test/p");
  });

  it("says who wrote it to a screen reader and is not tinted or ruled", () => {
    expect(html(text, true)).toContain("Written by Whimbrel");
    expect(html(text, false)).not.toContain("Written by Whimbrel");
    expect(html(text, true)).not.toContain("w-note-ai");
  });
});
