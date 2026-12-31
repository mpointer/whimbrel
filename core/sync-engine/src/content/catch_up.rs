//! The one-time catch-up for rows a device read past (#1443, #1455). Each peer's rows at or below where this device
//! had read when this code first ran are listed by number, and only those never applied are fetched.

use super::*;
use memory::catch_up::CatchUpState;

/// Row numbers listed per peer per round.
const LIST_PAGE: i64 = 500;

const LIST_SQL: &str = "SELECT local_seq, row_type, created_at_unix_ms, kind_tag FROM sync_row WHERE device_id = ?1 \
     AND local_seq > ?2 AND local_seq <= ?3 AND row_type IN ('capture_item','meeting','transcript_segment','items') \
     ORDER BY local_seq LIMIT ?4";

/// How far into a round a peer's page may still start: what follows the pull has to fit in `SYNC_TIMEOUT` too.
const ROUND_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Fixes each peer's upper bound, before this round moves any read position.
pub(super) fn start(store: &Store, peers: &[String]) -> Result<(), SyncEngineError> {
    // Rows a former id of this computer wrote are already here, unstamped, and its early ones are left unread on
    // purpose: there is nothing to catch up. A library restored onto a new id names the old one separately.
    let restored_from = store.restored_from_device_id().map_err(query_err)?;
    for peer in peers {
        if store.catch_up_state(peer).map_err(query_err)?.is_none() {
            let bound = store.get_sync_cursor(peer).map_err(query_err)?;
            let own_past = restored_from.as_deref() == Some(peer.as_str()) || store.is_former_device(peer).map_err(query_err)?;
            store.set_catch_up_state(peer, &CatchUpState { bound, checked: 0, done: bound == 0 || own_past }).map_err(query_err)?;
        }
    }
    Ok(())
}

/// One page per unfinished peer. Never fails the round: what goes wrong is retried next round.
pub(super) async fn run(
    conn: &Connection,
    group_key: &GroupKey,
    store: &Store,
    peers: &[String],
    budget: std::time::Duration,
    round_started: std::time::Instant,
    filter: &RowFilter,
) {
    let limit = ROUND_LIMIT;
    #[cfg(test)]
    let limit = counter::ROUND_LIMIT.with(std::cell::Cell::get).unwrap_or(limit);
    for peer in peers {
        let left = limit.saturating_sub(round_started.elapsed());
        if left.is_zero() {
            break;
        }
        let budget = budget.min(left);
        if let Err(e) = run_peer(conn, group_key, store, peer, budget, filter).await {
            tracing::warn!(peer = %peer_tag(peer), "missed rows wait for the next round: {e}");
        }
    }
}

async fn run_peer(
    conn: &Connection,
    group_key: &GroupKey,
    store: &Store,
    peer: &str,
    budget: std::time::Duration,
    filter: &RowFilter,
) -> Result<(), SyncEngineError> {
    let Some(mut state) = store.catch_up_state(peer).map_err(query_err)? else { return Ok(()) };
    if state.done || store.is_former_device(peer).map_err(query_err)? {
        return Ok(());
    }
    #[cfg(test)]
    if counter::FAIL_LISTING.with(std::cell::Cell::get) {
        return Err(query_err("listing refused by the test"));
    }
    let args = || params![peer, state.checked, state.bound, LIST_PAGE];
    let mut rows = match conn.query(LIST_SQL, args()).await {
        // An older relay: no kinds to tell an item's by.
        Err(e) if is_no_such_kind_tag_column(&e.to_string()) => {
            conn.query(&LIST_SQL.replacen("kind_tag", "NULL", 1), args()).await
        }
        other => other,
    }
    .map_err(query_err)?;
    // What the phone's capture window would drop is not asked for: a row went up no earlier than its capture.
    let capture_tag = sync::kind_tag(group_key, "capture");
    let outside_window = |row_type: &str, sent: i64, tag: Option<String>| {
        filter.capture_cutoff.is_some_and(|c| sent < c)
            && (row_type == ROW_TYPE_CAPTURE_ITEM || tag.as_deref() == Some(capture_tag.as_str()))
    };
    let mut listed: Vec<(i64, String)> = Vec::new();
    let mut unwanted = std::collections::HashSet::new();
    while let Some(row) = rows.next().await.map_err(query_err)? {
        let (seq, row_type): (i64, String) = (row.get(0).map_err(query_err)?, row.get(1).map_err(query_err)?);
        if outside_window(&row_type, row.get(2).map_err(query_err)?, row.get(3).map_err(query_err)?) {
            unwanted.insert((seq, row_type.clone()));
        }
        listed.push((seq, row_type));
    }
    drop(rows);
    let full = listed.len() as i64 >= LIST_PAGE;
    let last_listed = listed.last().map_or(state.bound, |(seq, _)| *seq);
    // An open newest-first gap has not been read yet: the gap pull brings it.
    let gap = store.sync_gap(peer).map_err(query_err)?;
    let in_gap = |seq: i64| gap.is_some_and(|(lo, hi)| seq > lo && seq < hi);
    listed.retain(|key| !in_gap(key.0) && !unwanted.contains(key));
    let missing = store.unapplied_rows(peer, &listed).map_err(query_err)?;

    #[cfg(test)]
    counter::FETCHED.with(|n| n.set(n.get() + missing.len()));
    let mut envelopes = Vec::new();
    for chunk in missing.chunks(PENDING_LOOKUP_CHUNK) {
        envelopes.extend(fetch_rows_by_key(conn, peer, chunk).await?);
    }
    envelopes.sort_by(|a, b| (a.local_seq, &a.row_type).cmp(&(b.local_seq, &b.row_type)));
    let cutoffs = store.retention_cutoffs(now_unix_ms()).map_err(query_err)?;
    let parents = parent_verdicts(conn, group_key, store, peer, &envelopes, cutoffs).await?;
    let mut admitted = Vec::with_capacity(envelopes.len());
    for env in envelopes {
        if admit(group_key, store, peer, &env, &parents, cutoffs)? {
            admitted.push(env);
        }
    }
    let envelopes = admitted;
    let mut stats = PeerPullStats::default();
    let mut stopped_at = None;
    if !envelopes.is_empty() {
        let page = apply_page(conn, group_key, store, peer, &envelopes, budget, filter, &mut stats).await?;
        if page.handled < envelopes.len() {
            stopped_at = Some(envelopes[page.handled].local_seq);
        }
        tracing::info!(peer = %peer_tag(peer), listed = listed.len(), missing = envelopes.len(), applied = stats.applied, "missed rows");
    }
    match stopped_at {
        Some(seq) => state.checked = seq - 1,
        // Two row types can share the last number: list it again next time.
        None if full => state.checked = last_listed - 1,
        None => {
            state.checked = state.bound;
            state.done = !gap.is_some_and(|(lo, _)| lo < state.bound);
        }
    }
    store.set_catch_up_state(peer, &state).map_err(query_err)
}

/// (capture, meeting): the times before which the last retention sweep would delete.
type Cutoffs = (Option<i64>, Option<i64>);

/// Whether an old row may still be applied. Normal pull's checks assume a row is new: these refuse one that would
/// bring back something deleted here, overwrite something not provably older, or double a line.
/// A row that cannot be read goes through, for `apply_page` to count.
fn admit(
    group_key: &GroupKey,
    store: &Store,
    peer: &str,
    env: &RowEnvelope,
    parents: &Parents,
    cutoffs: Cutoffs,
) -> Result<bool, SyncEngineError> {
    let Some(plaintext) = decrypt_row(group_key, peer, env) else { return Ok(true) };
    match env.row_type.as_str() {
        ROW_TYPE_MEETING => admit_meeting(store, peer, env.local_seq, &plaintext, cutoffs),
        ROW_TYPE_TRANSCRIPT_SEGMENT => {
            let Ok(line) = serde_json::from_slice::<TranscriptSegmentPayload>(&plaintext) else { return Ok(true) };
            let segment = &line.segment;
            let held = (Some(segment.start_cs), None, segment.text.as_str());
            admit_line(store, peer, line.source_meeting_id, Some(line.meeting_local_seq), held, parents)
        }
        ROW_TYPE_ITEMS => {
            let Ok(ItemPayload { source_meeting_id, meeting_local_seq, item }) = serde_json::from_slice(&plaintext) else {
                return Ok(true);
            };
            Ok(match item.kind.as_str() {
                "transcript" => {
                    let held = (None, Some(item.ts_unix_ms), item.body_text.as_str());
                    !cutoffs.1.is_some_and(|c| item.ts_unix_ms < c)
                        && admit_line(store, peer, source_meeting_id, meeting_local_seq, held, parents)?
                }
                "calendar_event" => match (&item.source, &item.external_id) {
                    (Some(source), Some(id)) => !store.has_calendar_event(source, id).map_err(query_err)?,
                    _ => true,
                },
                "capture" => !cutoffs.0.is_some_and(|c| item.ts_unix_ms < c),
                _ => true,
            })
        }
        ROW_TYPE_CAPTURE_ITEM => Ok(serde_json::from_slice::<memory::AppliedCaptureItem>(&plaintext)
            .map_or(true, |item| !cutoffs.0.is_some_and(|c| item.ts_unix_ms < c))),
        _ => Ok(true),
    }
}

fn admit_meeting(store: &Store, peer: &str, local_seq: i64, plaintext: &[u8], cutoffs: Cutoffs) -> Result<bool, SyncEngineError> {
    let Ok(payload) = serde_json::from_slice::<MeetingPayload>(plaintext) else { return Ok(true) };
    // Without the sender's id there is no telling which meeting this is, or whether it was deleted here.
    let Some(source_id) = payload.source_meeting_id else { return Ok(false) };
    Ok(!cutoffs.1.is_some_and(|c| payload.meeting.start_unix_ms < c)
        && !store.peer_meeting_deleted(peer, source_id).map_err(query_err)?
        && store.peer_meeting_may_update(peer, source_id, local_seq).map_err(query_err)?)
}

/// Whether each meeting row (by its number) that a line of an absent meeting would bring with it is admitted.
type Parents = std::collections::HashMap<i64, bool>;

/// Asked for together: a request per line would outlast the round on any long meeting.
async fn parent_verdicts(
    conn: &Connection,
    group_key: &GroupKey,
    store: &Store,
    peer: &str,
    envelopes: &[RowEnvelope],
    cutoffs: Cutoffs,
) -> Result<Parents, SyncEngineError> {
    let mut wanted = std::collections::BTreeSet::new();
    for env in envelopes {
        let Some(plaintext) = decrypt_row(group_key, peer, env) else { continue };
        let line = match env.row_type.as_str() {
            ROW_TYPE_TRANSCRIPT_SEGMENT => serde_json::from_slice::<TranscriptSegmentPayload>(&plaintext)
                .ok()
                .map(|l| (l.source_meeting_id, Some(l.meeting_local_seq))),
            ROW_TYPE_ITEMS => serde_json::from_slice::<ItemPayload>(&plaintext)
                .ok()
                .filter(|p| p.item.kind == "transcript")
                .map(|p| (p.source_meeting_id, p.meeting_local_seq)),
            _ => None,
        };
        if let Some((Some(source_id), Some(seq))) = line {
            if store.resolve_sync_meeting_map(peer, source_id).map_err(query_err)?.is_none() {
                wanted.insert((seq, ROW_TYPE_MEETING.to_string()));
            }
        }
    }
    let wanted: Vec<_> = wanted.into_iter().collect();
    let mut parents = Parents::new();
    for chunk in wanted.chunks(PENDING_LOOKUP_CHUNK) {
        #[cfg(test)]
        counter::PARENT_FETCHES.with(|n| n.set(n.get() + 1));
        for parent in fetch_rows_by_key(conn, peer, chunk).await? {
            if let Some(plaintext) = decrypt_row(group_key, peer, &parent) {
                parents.insert(parent.local_seq, admit_meeting(store, peer, parent.local_seq, &plaintext, cutoffs)?);
            }
        }
    }
    Ok(parents)
}

/// A line: not one of a meeting deleted here, not one the meeting has, and when the meeting is not here yet, only if
/// the meeting row the line would bring with it is admitted too.
fn admit_line(
    store: &Store,
    peer: &str,
    source_meeting_id: Option<i64>,
    meeting_local_seq: Option<i64>,
    (start_cs, ts_unix_ms, text): (Option<i64>, Option<i64>, &str),
    parents: &Parents,
) -> Result<bool, SyncEngineError> {
    let Some(source_id) = source_meeting_id else { return Ok(false) };
    if store.peer_meeting_deleted(peer, source_id).map_err(query_err)? {
        return Ok(false);
    }
    if let Some(local) = store.resolve_sync_meeting_map(peer, source_id).map_err(query_err)? {
        return Ok(!store.has_meeting_line(local, start_cs, ts_unix_ms, text).map_err(query_err)?);
    }
    Ok(meeting_local_seq.and_then(|seq| parents.get(&seq)).copied().unwrap_or(true))
}

/// Rows whose contents the catch-up asked the relay for, per test thread.
#[cfg(test)]
pub(crate) mod counter {
    thread_local!(pub(crate) static FETCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
    thread_local!(pub(crate) static PARENT_FETCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
    thread_local!(pub(crate) static ROUND_LIMIT: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) });
    thread_local!(pub(crate) static FAIL_LISTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
}
