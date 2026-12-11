-- Run ONCE against the live control-plane registry (Mike only). Until it runs, the relay behaves as before.
-- Devices of a deleted sync account, so they can't silently recreate it (docs/app-store/delete-account-fix.md).
-- key_hash is SHA-256 of the device public key: no email, name or Google id. Additive and safe to re-run.
CREATE TABLE IF NOT EXISTS deleted_device (
  key_hash TEXT PRIMARY KEY,
  deleted_at_unix_ms INTEGER NOT NULL
);
