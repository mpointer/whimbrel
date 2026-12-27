-- Run against the live control-plane registry (Mike only), BEFORE deploying the Worker that reads this table.
-- Without it nothing is deleted for a lapsed plan and no backup warning mail is sent. Safe to run twice.
-- Notice for accounts taken off UNLIMITED_EMAILS: a row means the nightly job has seen the account on the list.
-- removed_at_unix_ms is NULL while it is listed, else the time of the first run that found it gone; its backups
-- are kept until 30 days after that or after its plan end, whichever is later.
CREATE TABLE IF NOT EXISTS backup_listed (
  account_id TEXT PRIMARY KEY,
  removed_at_unix_ms INTEGER
);
