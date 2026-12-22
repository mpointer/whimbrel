//! The relay half of the restore de-duplication rule (docs/superpowers/specs/2026-11-29-backups-restore-design.md
//! section 17.7). The local half is `backup::dedup`.
//!
//! A restored library syncs under a new device id N and treats the computer that made the snapshot (the
//! former self, O) as a peer. What O had not yet pushed when the snapshot was taken is still owed to the
//! relay, under O's own keys: [`flush_former_self`] sends it, before this library pushes anything as N
//! (the push cursor is one number, so a push as N first would strand the tail below it).
//!
//! Row numbers the outbox sends afresh come from the library's counter, which in the "go back on a working
//! computer" flow sits below the numbers O already used on the relay; a send at a number the relay holds is
//! silently ignored and then acknowledged. So the counter is first raised above O's top number there.

use libsql::Connection;
use memory::Store;
use sync::GroupKey;

use crate::{content, outbox, SyncEngineError};

fn q(e: impl std::fmt::Display) -> SyncEngineError {
    SyncEngineError::Query(e.to_string())
}

/// Sends the former self's unpushed rows (and its pending outbox rows) under its own device id, then marks
/// the restore's flush done. A no-op for a library that is not owed one.
pub async fn flush_former_self(
    conn: &Connection,
    group_key: &GroupKey,
    store: &Store,
) -> Result<bool, SyncEngineError> {
    let Some(former) = store.restore_flush_owed().map_err(q)? else {
        return Ok(false);
    };
    let top = content::own_top_seq(conn, &former).await?;
    store.raise_local_seq_floor(top + 1).map_err(q)?;
    // Edits made here since the restore were numbered before that, possibly with numbers the relay already holds.
    store.renumber_former_edits(&former).map_err(q)?;
    content::push_content(conn, group_key, store, &former).await?;
    // The relay says whether the former self carried on after the snapshot: it holds a number the snapshot
    // had not handed out yet. If so, the operations this library holds as pending were sent by the former
    // self since (the working computer is "going back to Tuesday"), and sending the older copy now, under a
    // newer number, would put it over the newer version on every peer. Rows keep their numbers and the relay
    // ignores a repeat, so the push above is safe either way; only the outbox needs this.
    let continued = match store.restore_former_cursor().map_err(q)? {
        Some(cursor) => top > cursor,
        None => false,
    };
    if continued {
        store.supersede_pending_outbox(crate::now_unix_ms()).map_err(q)?;
    }
    // The outbox writes each operation under the device id it carries (the former self's, for the rows it
    // authored), so dispatching from here sends them as the former self.
    outbox::dispatch_outbox(conn, group_key, store, &former).await?;
    store.clear_restore_flush_owed().map_err(q)?;
    Ok(true)
}
