# Whimbrel website: SEO strategy

## Positioning for search

Whimbrel combines things people search for separately: bot-free meeting notes, screen memory, and AI routines. Nobody searches for "ambient desktop assistant", so we don't target that phrase. We rank one page per problem people already search for, and every page leads to the same conversion: register, then download.

## Keyword clusters → pages

| Cluster (intent) | Example queries | Page | Primary CTA |
|---|---|---|---|
| Brand + category (navigational/commercial) | whimbrel app, whimbrel ai assistant, ai work memory app; kestrel app (former name, answered by the home page FAQ) | `/` | Download (no registration) |
| Bot-free meeting notes (commercial) | ai meeting notes without bot, meeting recorder no bot, transcribe zoom calls locally, ai notetaker for teams | `/features/meeting-notes/` | Get Whimbrel free |
| Teams notes (long tail) | teams ai meeting notes online, microsoft teams ai notetaker no bot, teams meeting notes without recording | `/meeting-notes/microsoft-teams/` | Get Whimbrel free |
| Google Meet notes (long tail) | google meet ai notes no bot, bot-free meeting notes for meet, meet notetaker without extension | `/meeting-notes/google-meet/` | Get Whimbrel free |
| Slack huddle notes (long tail) | slack huddle notes ai, transcribe slack huddles, tomador de notas para slack huddles (English page; Spanish query) | `/meeting-notes/slack-huddles/` | Get Whimbrel free |
| Screen memory (commercial) | rewind ai alternative, screen memory app, search everything i've seen on my computer | `/features/screen-memory/` | Get Whimbrel free |
| Routines (commercial) | ai meeting prep, automatic daily recap, ai focus time calendar | `/features/routines/` | Get Whimbrel free |
| Languages (commercial) | multilingual meeting notes, ai meeting notes spanish, transcribe meetings in other languages | `/features/languages/` |
| Away Mode (long tail) | ai joins zoom meeting for me, record zoom meeting i can't attend, zoom meeting stand-in mac | `/features/away-mode/` | Download for Mac |
| Question alerts (long tail) | alert when someone asks me a question in a meeting, meeting question notification, ai meeting assistant draft answer | `/features/question-alerts/` | Get Whimbrel free |
| Local-only mode (long tail, navigational) | whimbrel local-only mode, keep ai requests on my computer, ollama only meeting notes setting. Not the "local ai meeting notes" queries, which stay on `/features/local-ai/` (it links here) | `/features/local-only-mode/` | Get Whimbrel free |
| Competitor comparison (high intent) | ai meeting notes comparison, ai note taker comparison, whimbrel vs granola vs littlebird, ai work assistant comparison | `/compare/` (links out to the head-to-head page for "littlebird vs granola") | Download |
| Local and open-source roundup (high intent) | best open source ai meeting notes, best local ai note taker 2026, meetily alternative, local meeting note apps compared | `/compare/best-local-ai-meeting-notes/` (honest list, "which fits whom") | Download |
| Head-to-head of two competitors | littlebird vs granola, granola vs littlebird | `/compare/littlebird-vs-granola/` (answer first, Whimbrel as a third option) | Download |
| Competitor alternative (high intent) | granola alternative, granola for windows, granola vs … | `/compare/granola-alternative/` | Download |
| Competitor alternative: Yogurt (high intent) | yogurt alternative, yogurt vs whimbrel, yogurt meeting notes alternative | `/compare/yogurt-alternative/` (leads with client work; says plainly where Yogurt is ahead) | Download |
| Competitor alternative: ElevenAI (high intent) | elevenai alternative, elevenlabs notetaker alternative, elevenai vs whimbrel | `/compare/elevenai-alternative/` (leads with client work; says plainly where ElevenAI is ahead) | Download |
| Competitor alternative: Notion Notetaker (high intent) | notion notetaker alternative, notion ai meeting notes alternative, notion notetaker vs whimbrel | `/compare/notion-notetaker-alternative/` (leads with client work; says plainly where Notion Notetaker is ahead) | Download |
| Competitor alternatives (high intent) | littlebird alternative, shadow alternative, voicenotes alternative, bluedot alternative, grain alternative, fellow alternative | `/compare/<name>-alternative/` (six pages) | Download |
| Local AI (commercial, high intent) | local ai meeting notes, offline meeting transcription, private ai note taker, meeting notes with ollama, local whisper meeting recorder, ai notes mac and windows | `/features/local-ai/` | Get Whimbrel free |
| Open source (commercial, high intent) | open source ai meeting notes, open source granola alternative, self-hosted ai notetaker | `/open-source/` | Download free |
| Pricing (commercial) | whimbrel pricing, ai meeting notes pricing, granola pricing alternative | `/pricing/` | Download free |
| Blog (top of funnel) | articles from Soro, targeted per article | `/blog/` lists them; each article is its own page at `/blog/<slug>/` (built from `site/data/blog.json`, which `scripts/fetch-blog.mjs` snapshots from Soro; the weekly `blog-sync` workflow opens an issue when there are new ones). Old `/blog/?post=<slug>` links 301 to the article page. | Download |
| Release history (navigational, long tail) | whimbrel changelog, whimbrel 0.9 release notes, what's new in whimbrel | `/changelog/` | Download |
| Download (transactional) | whimbrel download mac, whimbrel for windows, ai meeting notes app windows 11 | `/download/`, `/download/mac/`, `/download/windows/` | Download buttons (no registration); release news and early access forms are optional |

Rule: one primary cluster per page, no two pages targeting the same query (keyword cannibalization). New pages go into this table before they're written.

## On-page rules (enforced by `scripts/build.mjs`, the build fails otherwise)

- Title ≤ 65 characters including the ` | Whimbrel` suffix; description 70–160 characters.
- No duplicate titles or descriptions across indexable pages.
- Exactly one `<h1>` per page; every `<img>` has `alt`.
- Every internal link points at a page that exists.
- FAQ and breadcrumb JSON-LD are generated from the same front-matter that renders the visible FAQ/breadcrumbs, so the structured data can't drift from what's on the page (Google requires them to match).

## Technical SEO

- **Static HTML**, served from Cloudflare's edge. No client-side rendering, so crawlers get the full content on the first request. The Worker only runs for `/api/*`.
- **Core Web Vitals**: system font stacks (no web-font fetch), one CSS and one deferred JS file, both fingerprinted and cached for a year; the demo video uses `preload="none"` with a poster. Measured mobile CLS on `/download/` is 0.
- **Canonical URLs** on every page, trailing-slash URLs (`/features/meeting-notes/`); the non-slash form 301s (the Worker turns the asset store's 307 into a 301, since Bing does not index through a temporary redirect).
- **`sitemap.xml`**: generated, indexable pages only, `lastmod` from each page's last git commit.
- **`llms.txt`**: a plain-markdown summary of the product and its main pages for AI assistants (`site/static/llms.txt`, per llmstxt.org). Every claim in it must also be on a page; update it when the facts change (platforms, license, pricing).
- **`robots.txt`**: blocks `/api/` and the thank-you/unavailable pages, which are also `noindex`.
- **Structured data**: `Organization`, `WebSite`, `SoftwareApplication` (per platform on the download pages, with OS requirements and a free `Offer`), `VideoObject` for the tour, `FAQPage`, `BreadcrumbList`.
- **Social**: Open Graph + Twitter large-image card on every page (`site/assets/og-image.png`, 1200×630).

## Measurement

- Downloading needs no registration (#1426). Every download is recorded with its platform, version, country and the visitor's first-touch attribution (UTM source/medium/campaign, external referrer, landing page): the site's script adds those to the download link. So ads are judged on downloads per campaign. A download is tied to a lead only for visitors who signed up before, or later through a form. `/admin/leads` shows downloads by platform, version and campaign. Query them with `wrangler d1 execute kestrel-leads --remote --command "…"`.
- Sign-ups (release news, the early access form for the phone beta and Whimbrel for teams) are stored with the same first-touch attribution, so they can be traced to the page and campaign that brought them.
- Add Google Search Console and Bing Webmaster Tools for the production domain and submit the sitemap. The site has no third-party analytics script; if you add one, update the CSP in `site/static/_headers` and the privacy policy.

## Content roadmap (in priority order)

1. **Comparison pages**: `/compare/otter-alternative/`, `/compare/rewind-alternative/`, `/compare/fireflies-alternative/`. These have the highest purchase intent. Each needs a fact check against the competitor's current site before publishing, and an honest "choose them if" section, as on the Granola page.
2. **Use-case pages**: meeting notes for sales calls, for engineering managers, for consultants. Map to the personas in `docs/01-product-vision.md`.
3. **Guides** (top of funnel, for links): "How to record a Teams meeting without a bot", "Is it legal to record a meeting? (by country/state)", "Running local LLMs for meeting summaries with Ollama".
4. ~~**Changelog**~~ Shipped 2026-10-21 as `/changelog/`, generated from GitHub releases and redeployed on every release.

## Before launch

- [x] Production domain `whimbrelapp.com` (the product was renamed from Kestrel, 2026-10-21) set in `site/config.json` and attached as Custom Domains in `wrangler.jsonc`. Needs the zone's imported `@`/`www` records removed first (README).
- [x] Live on whimbrelapp.com (2026-10-23); the workers.dev host and www 301 to it.
- [x] IndexNow: changed URLs are submitted on every deploy (README).
- [ ] Submit `https://whimbrelapp.com/sitemap.xml` to Google Search Console and Bing Webmaster Tools.
- [ ] Point `whimbrelapp.app` and `whimbrelapp.org` at `whimbrelapp.com` (still on Namecheap nameservers on 2026-10-23).
- [x] Whimbrel mark for the site (2026-10-23): `demo/whimbrel-mark.svg` (full bird) and `demo/whimbrel-mark-small.svg` (head and bill, for favicons); `scripts/render-icons.mjs` renders favicon.ico/svg, apple-touch-icon and assets/icon-*.png. The Mac and Windows app icons are still the whimbrel.
- [x] Replace `contactEmail` and `salesEmail` (both mike@futuremeanswered.com, 2026-10-21).
- [ ] Re-verify every Littlebird and Granola claim on `/compare/`, `/compare/granola-alternative/`, `/compare/littlebird-alternative/` and `/compare/littlebird-vs-granola/` and update the "last reviewed" dates. Competitor pricing especially changes often. Last done December 21, 2026; do it again before any launch and at least every two months.
- [ ] Have counsel review `/privacy/`, especially if you market to the EU/UK (GDPR) or California (CCPA).
- [ ] Replace the animated tour with a real screen recording when one exists (see README).
