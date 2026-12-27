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

use std::collections::{BTreeMap, HashSet};

use libsql::Connection;
use memory::{ClaimedOutboxOperation, Store};
use sync::GroupKey;

use crate::content::{outbox_entity_identity, outbox_slice_tag, tag_for};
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
    let waiting = store.outbox_waiting_at_restore().map_err(q)?;
    // The former self may send under ids it had before, too: number past all of them.
    let mut authors = vec![former.clone()];
    for op in &waiting {
        if !authors.contains(&op.device_id) {
            authors.push(op.device_id.clone());
        }
    }
    let mut top = 0;
    for author in &authors {
        top = top.max(content::own_top_seq(conn, author).await?);
    }
    store.raise_local_seq_floor(top + 1).map_err(q)?;
    // Before the first send, and kept: a flush that is cut off and run again must not take its own rows for the former
    // self's.
    let top = store.restore_flush_top(top).map_err(q)?;
    // The relay says whether the former self carried on after the snapshot: it holds a number the snapshot had not handed
    // out yet. If so, some of the operations this library holds as pending may have been sent since.
    if let Some(cursor) = store.restore_former_cursor().map_err(q)?.filter(|cursor| top > *cursor) {
        let sent = already_sent(conn, group_key, store, &waiting, cursor, top).await?;
        store.supersede_outbox_operations(&sent, crate::now_unix_ms()).map_err(q)?;
    }
    // Edits made here since the restore were numbered before that, possibly with numbers the relay already holds.
    store.renumber_former_edits(&former).map_err(q)?;
    // Rows keep their numbers and the relay ignores a repeat, so this is safe whether or not the former self carried on.
    content::push_content(conn, group_key, store, &former).await?;
    // The outbox writes each operation under the device id it carries (the former self's, for the rows it
    // authored), so dispatching from here sends them as the former self.
    outbox::dispatch_outbox(conn, group_key, store, &former).await?;
    store.clear_restore_flush_owed().map_err(q)?;
    Ok(true)
}

/// The operations in `waiting` that the former self sent itself after the snapshot, or sent a newer version of: the relay
/// holds a row for the same thing numbered in `(cursor, top]`. Everything else must still be sent (#1444).
async fn already_sent<'a>(
    conn: &Connection,
    group_key: &GroupKey,
    store: &Store,
    waiting: &'a [ClaimedOutboxOperation],
    cursor: i64,
    top: i64,
) -> Result<Vec<&'a str>, SyncEngineError> {
    let mut groups: BTreeMap<(&str, &str), Vec<&'a ClaimedOutboxOperation>> = BTreeMap::new();
    for op in waiting {
        groups.entry((&op.device_id, &op.row_type)).or_default().push(op);
    }
    let epoch = store.sync_entity_epoch().map_err(q)?;
    let mut sent: Vec<&'a ClaimedOutboxOperation> = Vec::new();
    for ((device, row_type), ops) in groups {
        if outbox_entity_identity(ops[0]).is_some() {
            let tags = content::entity_tags_between(conn, device, row_type, cursor, top).await?;
            // A row without a tag does not say what it is a version of. An old copy put over a newer one would reach every
            // device, so nothing of this type is sent then.
            let unknown = tags.contains(&None);
            sent.extend(ops.iter().copied().filter(|op| {
                unknown
                    || outbox_entity_identity(op)
                        .is_some_and(|id| tags.contains(&Some(tag_for(group_key, device, &epoch, &id))))
            }));
            continue;
        }
        // These types are never tagged: open the rows and compare what they name.
        let mut slices: Vec<String> = ops.iter().filter_map(|op| outbox_slice_tag(group_key, op)).collect();
        slices.sort();
        slices.dedup();
        let mut keys = HashSet::new();
        let mut since = cursor;
        loop {
            let page =
                content::open_rows_between(conn, group_key, device, row_type, &slices, since, top, PAGE_ROWS).await?;
            let Some(last) = page.last else { break };
            keys.extend(page.plaintexts.iter().filter_map(|p| untagged_key(row_type, p)));
            since = last;
        }
        sent.extend(
            ops.iter().copied().filter(|op| untagged_key(row_type, op.payload_json.as_bytes()).is_some_and(|k| keys.contains(&k))),
        );
    }
    Ok(sent.into_iter().map(|op| op.operation_id.as_str()).collect())
}

/// Rows read per request by [`already_sent`].
const PAGE_ROWS: i64 = 500;

/// What a row of a type without an entity tag is about. A transcript line is written once, a delete is sent as it is, and
/// an alert or suggestion is named by its author's own id.
fn untagged_key(row_type: &str, payload: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let fields: &[&str] = match row_type {
        memory::OUTBOX_ROW_TYPE_ITEMS => &["source_meeting_id", "ts_unix_ms", "title", "actors", "body_text"],
        memory::OUTBOX_ROW_TYPE_LIVE_ALERT => &["source_id", "origin_epoch"],
        memory::OUTBOX_ROW_TYPE_PROFILE_SUGGESTION => &["source_id"],
        memory::OUTBOX_ROW_TYPE_PROFILE_SUGGESTION_STATUS => &["origin_device_id", "source_id"],
        _ => return Some(v.to_string()),
    };
    Some(fields.iter().map(|f| v[*f].to_string()).collect::<Vec<_>>().join("|"))
}
