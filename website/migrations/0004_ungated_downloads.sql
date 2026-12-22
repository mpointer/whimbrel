-- Download without registration (#1426, docs/superpowers/specs/2026-12-21-download-without-registration-design.md).
-- Anyone can download now, so a download row usually has no lead. It keeps the visitor's
-- first-touch campaign tags itself, so ads can still be judged on cost per download.
ALTER TABLE downloads ADD COLUMN utm_source TEXT;
ALTER TABLE downloads ADD COLUMN utm_medium TEXT;
ALTER TABLE downloads ADD COLUMN utm_campaign TEXT;
ALTER TABLE downloads ADD COLUMN referrer TEXT;
ALTER TABLE downloads ADD COLUMN landing_page TEXT;
CREATE INDEX IF NOT EXISTS downloads_created_at ON downloads(created_at);

-- The early access form: when the lead first asked for Whimbrel for teams.
ALTER TABLE leads ADD COLUMN wants_teams_at TEXT;
