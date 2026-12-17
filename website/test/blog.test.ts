import { describe, expect, it } from "vitest";
import { createExecutionContext, env, waitOnExecutionContext } from "cloudflare:test";
import { handle, type Env } from "../src/app";
// @ts-expect-error: a plain .mjs build script with no type declarations
import { sanitize } from "../scripts/fetch-blog.mjs";
import posts from "../site/data/blog.json";

// Any article will do: the snapshot changes with Soro, so the page tests use its first one.
const post = posts[0];

async function get(url: string, method = "GET") {
  const ctx = createExecutionContext();
  const res = await handle(new Request(url, { method, redirect: "manual" }), { ASSETS: env.ASSETS, DB: env.DB, UPDATES_URL: "https://updates.test" } as Env, ctx);
  await waitOnExecutionContext(ctx);
  return res;
}

describe("blog", () => {
  it("301s an old ?post= address to the article's own page", async () => {
    const res = await get("https://whimbrelapp.com/blog/?post=record-zoom-meetings-without-bot");
    expect(res.status).toBe(301);
    expect(res.headers.get("location")).toBe("https://whimbrelapp.com/blog/record-zoom-meetings-without-bot/");
  });

  it("does not redirect a ?post= value that is not a slug, or a non-read request", async () => {
    expect((await get("https://whimbrelapp.com/blog/?post=..%2Fadmin")).status).not.toBe(301);
    expect((await get("https://whimbrelapp.com/blog/?post=Record%20Zoom")).status).not.toBe(301);
    expect((await get("https://whimbrelapp.com/blog/?post=record-zoom-meetings-without-bot", "POST")).status).not.toBe(301);
  });

  it("serves each article as its own page with the article in the HTML", async () => {
    const res = await get(`https://whimbrelapp.com/blog/${post.slug}/`);
    expect(res.status).toBe(200);
    const html = await res.text();
    expect(html).toContain(`<link rel="canonical" href="https://whimbrelapp.com/blog/${post.slug}/">`);
    expect(html).toMatch(/<h1>[^<]+<\/h1>/);
    expect(html).toContain('"@type":"BlogPosting"');
    expect(html).not.toContain("trysoro");
  });

  it("lists every article on /blog/ without the Soro script", async () => {
    const html = await (await get("https://whimbrelapp.com/blog/")).text();
    for (const p of posts) expect(html).toContain(`href="/blog/${p.slug}/"`);
    expect(html).not.toContain("trysoro");
  });
});

describe("sanitize (scripts/fetch-blog.mjs)", () => {
  it("keeps article markup, makes site links relative and drops anything else", () => {
    const out = sanitize(
      '<h1 class="x">Title</h1><p style="c" onclick="evil()">Hi <a href="https://whimbrelapp.com/download/">get it</a> <a href="javascript:alert(1)">x</a></p><script>alert(1)</script><iframe src="https://x"></iframe><div><img src="https://cdn.test/a.png"><img src="http://cdn.test/b.png"></div>',
    );
    expect(out).toBe('<h2>Title</h2><p>Hi <a href="/download/">get it</a> <a>x</a></p><img src="https://cdn.test/a.png" alt="" loading="lazy">');
  });

  it("does not let a removed tag splice a forbidden one together", () => {
    expect(sanitize("<<x>script>alert(1)<<x>/script>")).toBe("&lt;script&gt;alert(1)&lt;/script&gt;");
    expect(sanitize("<<b>img src=x onerror=alert(1)>")).not.toMatch(/<img/);
  });

  it("marks outside links rel=noopener and escapes attribute values", () => {
    expect(sanitize('<a href="https://example.com/?a=1&b=&quot;2&quot;">e</a>')).toBe('<a href="https://example.com/?a=1&amp;b=&quot;2&quot;" rel="noopener">e</a>');
  });
});
