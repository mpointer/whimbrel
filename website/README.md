# website

The Whimbrel marketing site: feature pages, a product-tour video, an SEO-checked static build, and a registration form that gates the Mac/Windows download. It runs as one Cloudflare Worker (`kestrel-website`): static pages are served from Workers static assets, and the Worker code handles `/api/*` only.

```
site/pages/      one HTML fragment per page, with JSON front-matter (title, description, schema, FAQ)
site/partials/   shared blocks: registration form, app mock, CTA, demo video
site/layout.html page shell: meta tags, Open Graph, JSON-LD, header/footer
site/config.json site URL, OS requirements, demo-video metadata, Turnstile site key
site/static/     copied to the site root: favicon, manifest, _headers (CSP, caching)
scripts/build.mjs        builds dist/ and fails on SEO mistakes (see SEO.md)
src/                     Worker: /api/download/{mac,windows,windows-arm}, /api/news, /api/beta, /beta/review, /api/releases, /api/register (cached pages)
migrations/              D1 schema: leads, downloads, email preferences, beta_signups
demo/                    sources for the tour video and OG image (not deployed)
```

## How downloads work

Anyone can download; there is no registration (#1426, `docs/superpowers/specs/2026-12-21-download-without-registration-design.md`).

1. A Download button opens `/download/thanks/?platform=<mac|windows>`, which calls `/api/download/<mac|windows|windows-arm>`. The site's script adds the visitor's first-touch campaign tags (`utm_source`, `utm_medium`, `utm_campaign`, `referrer`, `landing_page`) to that link.
2. The Worker reads the current release from the **same manifests the apps' auto-updaters use** (`server-updates/`: `/version.json` and `/windows/latest.json`), records the download (platform, version, country, campaign tags) and redirects to the installer. Redirects only ever go to the updates Worker's host. Known crawlers are redirected but not counted.
3. A download is tied to a lead only when the visitor has one: the `whimbrel_lead` cookie from a sign-up before #1426, or `?lead=` from an older download-links email.

The installers are public anyway, on the updates Worker (the auto-updaters need them) and on the public GitHub releases.

**Release news** (`POST /api/news`): one email field under the Download buttons and on the download-starting page. It saves an opted-out lead and mails the double opt-in confirmation; nothing else is sent. **`POST /api/register`** still answers pages cached from before #1426: it saves the lead and alerts `LEAD_ALERT_EMAIL`, and sends the registrant nothing.

Spam protection: a hidden honeypot field always, plus Cloudflare Turnstile when `TURNSTILE_SECRET` is set (and `turnstileSiteKey` in `site/config.json`).

Email (Resend, from `whimbrel@futuremeanswered.com`) is sent when the `RESEND_API_KEY` secret is set. Sender, reply-to and alert address are `vars` in `wrangler.jsonc`. Email is sent after the response and never fails a sign-up.

## Early access: the phone beta and Whimbrel for teams

The early access form (on `/download/`, the home page and `/mobile-beta/`) has two boxes, the phone app beta and Whimbrel for teams, and asks for name, email, and optionally company, role and team size; phone (iPhone, Android or both) and computer (Mac, Windows or none) only for the beta. A teams request sets `leads.wants_teams_at` the first time, emails the person once and alerts `LEAD_ALERT_EMAIL`; it makes no `beta_signups` row. For the beta: `POST /api/beta` runs the same checks, honeypot and Turnstile as `/api/register`, upserts the lead (same product-email double opt-in; a lead created here gets no next-day desktop follow-up), and saves one `beta_signups` row per open request: a repeat sign-up updates the pending row. The tester gets a "we got your request" email; `LEAD_ALERT_EMAIL` gets an alert with Approve and Decline links.

The links open `/beta/review`, signed with HMAC-SHA256 over the request id and action using the `BETA_REVIEW_SECRET` secret. A GET only shows the request and a confirm button; only the POST changes anything, so a mail scanner opening the link approves no one. Without the secret, sign-ups are still saved and the alert says review links are unavailable.

- **Approve** marks the request approved and sends the install email once, with only the sections for the phones asked for. iPhone uses `TESTFLIGHT_PUBLIC_URL`; while it is empty the email says the TestFlight link follows and the request is not marked sent, so approving again after setting it sends the full email. Android uses `ANDROID_RELEASE_URL`.
- **Decline** marks it declined and sends nothing. **Decline and tell them** also sends a short note.

Reading requests:

```bash
npx wrangler d1 execute kestrel-leads --remote --command \
  "SELECT email, phones, computer, status, created_at, install_email_sent_at FROM beta_signups ORDER BY created_at DESC LIMIT 50"
```

Lead routing: set `LEAD_WEBHOOK_URL` and every registration is also POSTed there as JSON (Zapier, Make, a HubSpot workflow, a Slack incoming webhook, …).

## Changelog

`/changelog/` is built from the repository's `CHANGELOG.md`, the plain-language notes each release adds (`## [x.y.z] - date`, `### Mac`/`### Windows`/… sections, `- ` items; `## [Unreleased]`, the unreleased `changelog.d/` fragments (folded into `CHANGELOG.md` by `release-prepare.sh`) and `### iPhone` stay off the page, and `(#123)` references are dropped). Releases older than `CHANGELOG.md` come from the GitHub release notes: `scripts/fetch-releases.mjs` snapshots them into `site/data/releases.json`, and the build shows their user-facing PR titles only, dropping internal prefixes (`ci:`, `docs:`, `server:`, `mobile:`, …) and milestone work. A change to `CHANGELOG.md` on `main` redeploys the site.

`/blog/` and each article page, `/blog/<slug>/`, are built from `site/data/blog.json`, a snapshot of the articles written in Soro. Refresh it with `node scripts/fetch-blog.mjs` (it keeps only plain article markup and makes whimbrelapp.com links relative, so the build checks them). The weekly `blog-sync` workflow does this, pushes the result to the `blog-sync` branch and opens an issue with the pull request to make; a post goes live when that pull request merges. Old `/blog/?post=<slug>` links redirect to the article page (`src/app.ts`).

## Develop

Use npm 11. npm 10 crashes resolving vitest's optional peer dependencies (`Cannot read properties of null (reading 'edgesOut')`).

```bash
npx npm@11 ci
npm run db:migrate:local
npm run dev            # build + wrangler dev on http://localhost:8787
npm test               # build (incl. SEO checks) + Worker tests
npm run typecheck
```

## Deploy

Pushes to `main` that touch `website/`, and every published app release, deploy automatically (`.github/workflows/website-deploy.yml`): refresh the changelog, typecheck, build and test, apply D1 migrations, `wrangler deploy`, smoke-test. It needs the repository secrets `CLOUDFLARE_API_TOKEN` (Workers Scripts: Edit and D1: Edit on the account, Workers Routes: Edit on the `whimbrelapp.com` zone) and `CLOUDFLARE_ACCOUNT_ID`. Run it by hand from the Actions tab (workflow_dispatch) when needed.

### First time, or by hand

```bash
# The kestrel-leads D1 database already exists; its id is in wrangler.jsonc.
npm run db:migrate
npx wrangler secret put TURNSTILE_SECRET  # optional
npx wrangler secret put LEAD_WEBHOOK_URL  # optional
npx wrangler secret put RESEND_API_KEY    # turns on welcome and lead-alert email
npx wrangler secret put BETA_REVIEW_SECRET  # signs the mobile beta Approve/Decline links (any long random string)
npm run deploy
```

## Domain and the Kestrel to Whimbrel rename

The site is `https://whimbrelapp.com` (`url` in `site/config.json`; canonicals, sitemap and OG URLs all come from it). `wrangler.jsonc` attaches `whimbrelapp.com` and `www.whimbrelapp.com` to this Worker as Custom Domains on deploy. For that to succeed the zone must be on this Cloudflare account and those two names must have no other DNS records (delete any A, AAAA or CNAME records for `@` and `www` that Cloudflare imported when the zone was added).

The Worker keeps its name `kestrel-website`, and `kestrel-leads` keeps its name: both are resource names on the rename design's keep-list (`docs/superpowers/specs/2026-10-21-kestrel-to-whimbrel-rename-design.md`). Renaming the Worker would create a new one without its secrets or its workers.dev address.

Hostnames listed in `REDIRECT_HOSTS` 301 to `CANONICAL_HOST` (308 for non-GET requests). It lists `www.whimbrelapp.com` and the old `kestrel-website.mpointer.workers.dev` address, which `workers_dev: true` keeps enabled; without that setting, listing `routes` turns the workers.dev address off and old links 404.

`UPDATES_HOSTS` lists the updates Worker's other hostnames (`updates.whimbrelapp.com`), so the download gate accepts release manifests that name either host.

`renameNote` in `site/config.json` is an optional callout on the download pages. It explained the rename until the first Whimbrel-named release (0.9.35) shipped and is now `""`. The home page FAQ's "used to be called Kestrel" entry stays.

### IndexNow

Every deploy tells IndexNow (Bing, Yandex, Seznam, Naver and the other participating engines; Google does not take part) which pages changed: the workflow saves the live `sitemap.xml` before deploying, and `scripts/indexnow.mjs` submits the URLs that are new or whose `lastmod` moved. The key is `indexNowKey` in `site/config.json`, served as `/<key>.txt` from `site/static/`; it is public by design. To change it, replace both. To resubmit every URL, run the website-deploy workflow by hand with "Submit every sitemap URL to IndexNow" ticked.

After the domain is live, submit `https://whimbrelapp.com/sitemap.xml` to Search Console and Bing Webmaster Tools. See the launch checklist in [SEO.md](SEO.md).

Reading leads:

```bash
npx wrangler d1 execute kestrel-leads --remote --command \
  "SELECT email, name, company, platform, marketing_opt_in, utm_source, created_at FROM leads ORDER BY created_at DESC LIMIT 50"
```

## Demo video and OG image

`site/media/whimbrel-tour.{mp4,webm}` and the poster are recorded from `demo/tour.html`, an animated walkthrough built from the app's wireframes (`docs/refactor-package/reference/`). **It is not a screen recording of the real app.** Replace it with a real one when you have it: overwrite the two video files and the poster, and update `demoVideo.duration` (ISO 8601, e.g. `PT1M30S`) and `uploadDate` in `site/config.json`.

To re-render after editing the sources (needs Playwright with Chromium, plus ffmpeg):

```bash
node scripts/render-demo-video.mjs
node scripts/render-og-image.mjs
```

## Translated site

Spanish lives at `/es/`, Canadian French at `/fr/` and German (Germany, formal Sie) at `/de/`. Translated pages are in `site/pages/<locale>/`, partials in `site/partials/<locale>/`, layouts and strings in `site/i18n/`. Links go to a page's translation when there is one; privacy, terms, compare and the changelog stay English. The build warns when a translated page is behind its English page. To refresh, run `ANTHROPIC_API_KEY=... python3 website/scripts/translate-site.py --model claude-sonnet-5-5`; it re-translates only the pages that changed. A changed partial or layout needs its translated file deleted first.
