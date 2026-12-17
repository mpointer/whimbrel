// Refreshes site/data/blog.json, the snapshot the /blog/ pages are built from, with the
// articles published in Soro (the service the posts are written in). The build reads only
// the snapshot, so builds and tests never need the network, and every new or changed post
// reaches the live site through a reviewed pull request (.github/workflows/blog-sync.yml).
//
// Each article's HTML is reduced to a small set of tags and attributes, and links to
// https://whimbrelapp.com/... are made relative so the build's missing-page check covers them.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const token = process.env.SORO_EMBED_TOKEN ?? "31ad9fd9-b840-4540-815c-ed2455aad876";
const base = `https://app.trysoro.com/api/embed/${token}`;
const out = join(dirname(fileURLToPath(import.meta.url)), "..", "site", "data", "blog.json");
const siteOrigin = "https://whimbrelapp.com";

const ALLOWED = new Set(["p", "h2", "h3", "h4", "ul", "ol", "li", "a", "strong", "em", "b", "i", "blockquote", "code", "pre", "br", "hr", "img", "table", "thead", "tbody", "tr", "th", "td"]);
const DROP_WITH_CONTENT = /<(script|style|iframe|object|embed|form|svg|noscript)\b[\s\S]*?<\/\1\s*>/gi;
const SLUG = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

const escapeAttr = (s) => s.replace(/&(?!(?:[a-z]+|#\d+|#x[0-9a-f]+);)/gi, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

function attr(attrs, name) {
  const m = attrs.match(new RegExp(`\\b${name}\\s*=\\s*("([^"]*)"|'([^']*)'|([^\\s>]+))`, "i"));
  return m ? (m[2] ?? m[3] ?? m[4]) : null;
}

/** A link as the site should carry it: whimbrelapp.com made relative, only http(s) and mailto kept. */
function cleanHref(href) {
  const h = href.trim();
  if (h.startsWith(siteOrigin + "/") || h === siteOrigin) return h.slice(siteOrigin.length) || "/";
  if (/^(https?:|mailto:)/i.test(h) || (h.startsWith("/") && !h.startsWith("//")) || h.startsWith("#")) return h;
  return null;
}

/** One tag as the site keeps it, or "" for a tag that is dropped. */
function cleanTag(close, rawTag, attrs) {
  let tag = rawTag.toLowerCase();
  if (tag === "h1") tag = "h2";
  if (!ALLOWED.has(tag)) return "";
  if (close) return `</${tag}>`;
  if (tag === "a") {
    const href = attr(attrs, "href");
    const clean = href == null ? null : cleanHref(href);
    if (clean == null) return "<a>";
    const external = /^https?:/i.test(clean);
    return `<a href="${escapeAttr(clean)}"${external ? ' rel="noopener"' : ""}>`;
  }
  if (tag === "img") {
    const src = attr(attrs, "src");
    if (!src || !/^https:\/\//i.test(src)) return "";
    return `<img src="${escapeAttr(src)}" alt="${escapeAttr(attr(attrs, "alt") ?? "")}" loading="lazy">`;
  }
  return `<${tag}>`;
}

/** Article HTML reduced to ALLOWED tags; h1 becomes h2 (the page has its own h1). Everything
 * between the tags is text, so any "<" or ">" left there is escaped: the output holds no tag
 * this function did not write, even when removing one would splice another together. */
export function sanitize(html) {
  const src = html.replace(DROP_WITH_CONTENT, "").replace(/<!--[\s\S]*?-->/g, "");
  const TAG = /<(\/?)([a-zA-Z][a-zA-Z0-9]*)([^<>]*)>/g;
  const text = (t) => t.replace(/</g, "&lt;").replace(/>/g, "&gt;");
  let out = "";
  let last = 0;
  for (const m of src.matchAll(TAG)) {
    out += text(src.slice(last, m.index)) + cleanTag(m[1], m[2], m[3]);
    last = m.index + m[0].length;
  }
  return out + text(src.slice(last));
}

async function getJson(path) {
  const res = await fetch(`${base}${path}`, { headers: { "user-agent": "whimbrel-website-build" } });
  if (!res.ok) throw new Error(`Soro ${path}: HTTP ${res.status}`);
  return res.json();
}

async function main() {
  const listed = [];
  for (let page = 1; page <= 20; page++) {
    const r = await getJson(`/articles?page=${page}`);
    listed.push(...(r.articles ?? []));
    if (page >= (r.totalPages ?? 1)) break;
  }
  const posts = [];
  for (const { slug } of listed) {
    if (!SLUG.test(slug ?? "")) throw new Error(`Soro article has an unusable slug: ${JSON.stringify(slug)}`);
    const a = await getJson(`/articles/${encodeURIComponent(slug)}`);
    if (!a.title || !a.content || !a.isoDate) throw new Error(`Soro article ${slug} is missing title, content or date`);
    posts.push({
      slug,
      title: String(a.title).trim(),
      excerpt: String(a.excerpt ?? "").trim(),
      date: String(a.isoDate).slice(0, 10),
      image: typeof a.image === "string" && /^https:\/\//.test(a.image) ? a.image : null,
      content: sanitize(String(a.content)).trim(),
    });
  }
  posts.sort((x, y) => y.date.localeCompare(x.date) || x.slug.localeCompare(y.slug));
  if (posts.length === 0) throw new Error("Soro returned no articles; keeping the current snapshot");
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, `${JSON.stringify(posts, null, 2)}\n`);
  console.log(`wrote ${posts.length} posts to ${out}`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
