//! Topic tables: sources, entities, topics and membership. `foreign_keys` is OFF in this
//! codebase, so cleanup is done by triggers (source gone => its rows gone) and by
//! [`prune_orphans`] (entities with no mentions, topics with no member rows).
//! Retention keeps a source as a stub (`ref_id = NULL, stub = 1`) so memberships survive;
//! manual deletes call nothing and the triggers wipe the source.

use rusqlite::{params, Connection};

use super::index::name_key;
use crate::EMBEDDING_DIM;

/// Set (by triggers and re-indexing) when rows were deleted that may leave orphans;
/// `topic_cluster` prunes only then.
pub(crate) const PRUNE_DIRTY_KEY: &str = "topic_prune_dirty";

/// The `kv_meta` cursor of the calendar-event indexer (see `index::hw_get`).
pub(crate) const CALENDAR_HW_KEY: &str = "topic_index_hw:calendar_event";

/// Called at the end of `Store::init`, after every `ALTER TABLE` the triggers depend on
/// (`meeting.summary_tldr`, `episodes.hidden`).

/// The excluded clients' topics, for the digest-cache triggers: their seeds and the topics merged
/// into those (one level; readers also check `ExcludedMaterial::version`).
const EXCLUDED_TOPICS: &str = "SELECT s.topic_id FROM topic_seed s JOIN client_control c ON c.topic_key = s.key \
     WHERE c.exclude_hosted != 0 UNION SELECT t.id FROM topic t WHERE t.merged_into IN \
     (SELECT s.topic_id FROM topic_seed s JOIN client_control c ON c.topic_key = s.key WHERE c.exclude_hosted != 0)";

pub(crate) fn ensure_topic_tables(conn: &Connection) -> rusqlite::Result<()> {
    // One write transaction: two connections opening at once (the app, its slow lane, the
    // MCP server) would otherwise interleave the DROP TRIGGER / CREATE TRIGGER pairs below,
    // and the second create fails with "trigger ... already exists". Rolled back on error.
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let (old_nr, new_nr) = (
        crate::calendar_flags::calendar_not_removed("old"),
        crate::calendar_flags::calendar_not_removed("new"),
    );
    tx.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS topic_source (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            kind TEXT NOT NULL,
            ref_id INTEGER,
            ts_unix_ms INTEGER NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            stub INTEGER NOT NULL DEFAULT 0,
            indexed_at_unix_ms INTEGER NOT NULL,
            assigned_at_unix_ms INTEGER
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_topic_source_ref
            ON topic_source(kind, ref_id) WHERE ref_id IS NOT NULL;
        CREATE VIRTUAL TABLE IF NOT EXISTS topic_source_vec USING vec0(embedding float[{EMBEDDING_DIM}]);
        CREATE TABLE IF NOT EXISTS entity (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            kind TEXT NOT NULL,
            key TEXT NOT NULL,
            display TEXT NOT NULL,
            updated_at_unix_ms INTEGER NOT NULL,
            -- `name:` key form of an email person's real display name (NULL otherwise), so a
            -- name-only attendee finds them without loading every person.
            name_key TEXT,
            UNIQUE(kind, key)
        );
        CREATE TABLE IF NOT EXISTS entity_mention (
            entity_id INTEGER NOT NULL,
            source_id INTEGER NOT NULL,
            weight REAL NOT NULL DEFAULT 1.0,
            PRIMARY KEY (entity_id, source_id)
        );
        CREATE INDEX IF NOT EXISTS idx_entity_mention_source ON entity_mention(source_id);
        CREATE TABLE IF NOT EXISTS topic (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL DEFAULT '',
            name_is_user INTEGER NOT NULL DEFAULT 0,
            name_dirty INTEGER NOT NULL DEFAULT 1,
            status_line TEXT,
            merged_into INTEGER,
            created_at_unix_ms INTEGER NOT NULL,
            updated_at_unix_ms INTEGER NOT NULL,
            last_member_ts_unix_ms INTEGER
        );
        CREATE TABLE IF NOT EXISTS topic_seed (
            topic_id INTEGER PRIMARY KEY,
            key TEXT NOT NULL UNIQUE,
            kind TEXT,
            aliases TEXT NOT NULL,
            vec BLOB,
            merged_into_key TEXT,
            deleted INTEGER NOT NULL DEFAULT 0,
            updated_at_unix_ms INTEGER NOT NULL
        );
        -- Per-client controls (exclude from hosted AI, retention). Synced inside the seed record.
        CREATE TABLE IF NOT EXISTS client_control (
            topic_key TEXT PRIMARY KEY,
            exclude_hosted INTEGER NOT NULL DEFAULT 0,
            keep_months INTEGER,
            updated_at_unix_ms INTEGER NOT NULL
        );
        -- ponytail: ~2 KB per source; fine at 50k sources, drop to on-demand rebuild if size matters.
        CREATE TABLE IF NOT EXISTS topic_source_text (
            source_id INTEGER PRIMARY KEY,
            text TEXT NOT NULL
        );
        -- Sources Jev should judge: 0 or several alias hits while seed topics exist.
        -- One source per recurring calendar series; it points at the latest past occurrence.
        CREATE TABLE IF NOT EXISTS topic_series (
            series_key TEXT PRIMARY KEY,
            source_id INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS topic_judge_todo (source_id INTEGER PRIMARY KEY);
        -- Sources to ask Jev about again although a verdict is stored: they mention a topic
        -- added or edited on this device since.
        CREATE TABLE IF NOT EXISTS topic_rejudge (source_id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS topic_verdict (
            source_key TEXT PRIMARY KEY,
            topic_key TEXT,
            work REAL,
            model TEXT NOT NULL,
            judged_at_unix_ms INTEGER NOT NULL,
            updated_at_unix_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS topic_member (
            topic_id INTEGER NOT NULL,
            source_id INTEGER NOT NULL,
            origin TEXT NOT NULL,
            score REAL NOT NULL DEFAULT 0,
            PRIMARY KEY (topic_id, source_id)
        );
        CREATE INDEX IF NOT EXISTS idx_topic_member_source ON topic_member(source_id);
        -- Counts a topic's live members from the index alone (primary_topic_for_source runs
        -- that count per candidate topic, for every upcoming event on every topic page).
        CREATE INDEX IF NOT EXISTS idx_topic_member_topic_origin ON topic_member(topic_id, origin);
        -- Any other change to what is excluded (exclusion turned off, an excluded client's
        -- members, name or aliases) also drops the digest cache; readers also check a version.
        CREATE TRIGGER IF NOT EXISTS client_control_changed AFTER UPDATE OF exclude_hosted ON client_control
        WHEN NEW.exclude_hosted != OLD.exclude_hosted BEGIN
            DELETE FROM mcp_daily_digest_cache;
        END;
        CREATE TRIGGER IF NOT EXISTS excluded_member_insert AFTER INSERT ON topic_member
        WHEN NEW.topic_id IN ({EXCLUDED_TOPICS}) BEGIN
            DELETE FROM mcp_daily_digest_cache;
        END;
        CREATE TRIGGER IF NOT EXISTS excluded_member_delete AFTER DELETE ON topic_member
        WHEN OLD.topic_id IN ({EXCLUDED_TOPICS}) BEGIN
            DELETE FROM mcp_daily_digest_cache;
        END;
        CREATE TRIGGER IF NOT EXISTS excluded_member_update AFTER UPDATE ON topic_member
        WHEN NEW.topic_id IN ({EXCLUDED_TOPICS}) OR OLD.topic_id IN ({EXCLUDED_TOPICS}) BEGIN
            DELETE FROM mcp_daily_digest_cache;
        END;
        CREATE TRIGGER IF NOT EXISTS excluded_seed_update AFTER UPDATE OF aliases, deleted, merged_into_key, key ON topic_seed
        WHEN NEW.topic_id IN ({EXCLUDED_TOPICS}) OR OLD.key IN (SELECT topic_key FROM client_control WHERE exclude_hosted != 0) BEGIN
            DELETE FROM mcp_daily_digest_cache;
        END;
        CREATE TRIGGER IF NOT EXISTS excluded_topic_update AFTER UPDATE OF name, merged_into ON topic
        WHEN NEW.id IN ({EXCLUDED_TOPICS}) BEGIN
            DELETE FROM mcp_daily_digest_cache;
        END;
        CREATE INDEX IF NOT EXISTS idx_topic_source_unassigned
            ON topic_source(ts_unix_ms, id) WHERE assigned_at_unix_ms IS NULL;
        -- topic_cluster's cache: sum of non-removed member vectors (f32 LE blob, NULL when
        -- none) and how many. `named_members` is the member count when the topic was last
        -- named; the naming job writes it when it clears `name_dirty`.
        CREATE TABLE IF NOT EXISTS topic_stats (
            topic_id INTEGER PRIMARY KEY,
            vec_n INTEGER NOT NULL DEFAULT 0,
            vec_sum BLOB,
            named_members INTEGER NOT NULL DEFAULT 0
        );
        -- Idea topics remember the phrase that seeded them, so later mentions join them.
        CREATE TABLE IF NOT EXISTS topic_idea (
            entity_id INTEGER PRIMARY KEY,
            topic_id INTEGER NOT NULL
        );
        -- Meetings and episodes edited after indexing; topic_index re-indexes and clears them.
        -- Trigger inserts use WHERE NOT EXISTS, not OR IGNORE: an outer UPSERT's conflict
        -- handling overrides a trigger's.
        -- Capture word 3-grams repeated across episodes (menus, tab bars), per app ('*' for
        -- every app); see chrome.rs. Replaces topic_chrome_line (one set for every app).
        DROP TABLE IF EXISTS topic_chrome_line;
        CREATE TABLE IF NOT EXISTS topic_chrome (
            app TEXT NOT NULL,
            hash INTEGER NOT NULL,
            PRIMARY KEY (app, hash)
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS topic_dirty (
            kind TEXT NOT NULL,
            ref_id INTEGER NOT NULL,
            PRIMARY KEY (kind, ref_id)
        ) WITHOUT ROWID;
        -- Steps (see steps.rs). due_date is YYYY-MM-DD; direction mine|owed|none.
        CREATE TABLE IF NOT EXISTS topic_step (
            key TEXT PRIMARY KEY,
            topic_key TEXT NOT NULL,
            source_key TEXT NOT NULL,
            source_kind TEXT NOT NULL,
            source_title TEXT NOT NULL,
            text TEXT NOT NULL,
            direction TEXT NOT NULL,
            asked_at_unix_ms INTEGER NOT NULL,
            due_date TEXT,
            status TEXT NOT NULL DEFAULT 'open',
            dismiss_reason TEXT,
            confirmed INTEGER NOT NULL DEFAULT 0,
            note TEXT,
            closed_by TEXT,
            origin TEXT NOT NULL DEFAULT 'extracted',
            updated_at_unix_ms INTEGER NOT NULL,
            source_id INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_topic_step_topic ON topic_step(topic_key, status);
        -- The cursor: a source with a row is never read again for steps.
        CREATE TABLE IF NOT EXISTS topic_extraction (
            source_key TEXT PRIMARY KEY,
            topic_key TEXT,
            dates TEXT NOT NULL,
            model TEXT NOT NULL,
            extracted_at_unix_ms INTEGER NOT NULL,
            updated_at_unix_ms INTEGER NOT NULL,
            source_id INTEGER
        );
        -- Mike's role edits (see page.rs); signals are the topic's [f64; 4] at edit time.
        -- deleted = 1: back to inferred; the row stays so last write wins across devices.
        CREATE TABLE IF NOT EXISTS topic_role (
            topic_key TEXT PRIMARY KEY,
            text TEXT NOT NULL,
            signals TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0,
            updated_at_unix_ms INTEGER NOT NULL
        );
        -- The topic page snapshots (see snapshot.rs): the local build as last published, and
        -- the ones applied from other devices. Last write wins on built_at_unix_ms.
        CREATE TABLE IF NOT EXISTS topic_page_snapshot (
            topic_key TEXT PRIMARY KEY,
            payload TEXT NOT NULL,
            built_at_unix_ms INTEGER NOT NULL,
            content_hash TEXT NOT NULL,
            published_at_unix_ms INTEGER,
            own_hash TEXT,
            own_published_at_unix_ms INTEGER
        );
        CREATE TABLE IF NOT EXISTS topic_step_attempt (
            source_id INTEGER PRIMARY KEY,
            attempts INTEGER NOT NULL
        );
        DROP TRIGGER IF EXISTS topic_source_items_ad;
        CREATE TRIGGER topic_source_items_ad AFTER DELETE ON items
        WHEN old.kind IN ('email', 'calendar_event', 'snapshot', 'note') BEGIN
            DELETE FROM topic_source WHERE kind = old.kind AND ref_id = old.id;
        END;
        -- A note's copy written or edited: topic_index reads it (again). Notes it has not read yet
        -- (written by an earlier build) are queued once.
        CREATE TRIGGER IF NOT EXISTS topic_written_note_ai AFTER INSERT ON items
        WHEN new.kind = 'note' AND new.source = 'whimbrel.note' AND new.external_id IS NOT NULL BEGIN
            INSERT INTO topic_dirty SELECT 'note', new.id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'note' AND ref_id = new.id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_written_note_au
        AFTER UPDATE OF title, body_text, ts_unix_ms ON items
        WHEN new.kind = 'note' AND new.source = 'whimbrel.note' AND new.external_id IS NOT NULL BEGIN
            INSERT INTO topic_dirty SELECT 'note', new.id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'note' AND ref_id = new.id);
        END;
        INSERT INTO topic_dirty SELECT 'note', i.id FROM items i
         WHERE i.kind = 'note' AND i.source = 'whimbrel.note' AND i.external_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM topic_source s WHERE s.kind = 'note' AND s.ref_id = i.id)
           AND NOT EXISTS (SELECT 1 FROM topic_dirty d WHERE d.kind = 'note' AND d.ref_id = i.id);
        -- A meeting marked removed loses its source; when it is unmarked (by this device's
        -- presence, a peer's sync, or a re-poll that changes it) the indexer cursor moves
        -- back to just before it, so it is indexed again. Rows already indexed re-scan as no-ops.
        DROP TRIGGER IF EXISTS topic_calendar_unmarked;
        CREATE TRIGGER topic_calendar_unmarked AFTER UPDATE OF flags ON items
        WHEN new.kind = 'calendar_event' AND NOT ({old_nr}) AND ({new_nr}) BEGIN
            UPDATE kv_meta SET value = MIN(CAST(value AS INTEGER), new.id - 1)
             WHERE key = '{CALENDAR_HW_KEY}';
        END;
        CREATE TRIGGER IF NOT EXISTS topic_source_meeting_ad AFTER DELETE ON meeting BEGIN
            DELETE FROM topic_source WHERE kind = 'meeting' AND ref_id = old.id;
        END;
        CREATE TRIGGER IF NOT EXISTS topic_source_episodes_ad AFTER DELETE ON episodes BEGIN
            DELETE FROM topic_source WHERE kind = 'episode' AND ref_id = old.id;
        END;
        -- A deleted source (never a retention stub, which is an UPDATE) changes what its
        -- topics are about: auto names are redone, and orphans may be left to prune.
        DROP TRIGGER IF EXISTS topic_source_ad;
        CREATE TRIGGER topic_source_ad AFTER DELETE ON topic_source BEGIN
            UPDATE topic SET name_dirty = 1
             WHERE name_is_user = 0
               AND id IN (SELECT topic_id FROM topic_member WHERE source_id = old.id);
            INSERT INTO kv_meta (key, value) SELECT '{PRUNE_DIRTY_KEY}', '1'
             WHERE NOT EXISTS (SELECT 1 FROM kv_meta WHERE key = '{PRUNE_DIRTY_KEY}');
            DELETE FROM entity_mention WHERE source_id = old.id;
            DELETE FROM topic_member WHERE source_id = old.id;
            DELETE FROM topic_source_vec WHERE rowid = old.id;
            DELETE FROM topic_source_text WHERE source_id = old.id;
            DELETE FROM topic_judge_todo WHERE source_id = old.id;
            DELETE FROM topic_rejudge WHERE source_id = old.id;
            DELETE FROM topic_series WHERE source_id = old.id;
            -- Copied text (step text, titles, dates) goes with its source; local-only.
            DELETE FROM topic_step WHERE source_id = old.id;
            DELETE FROM topic_extraction WHERE source_id = old.id;
            DELETE FROM topic_step_attempt WHERE source_id = old.id;
        END;
        -- Any membership change made outside topic_cluster (a deleted source, a removed or
        -- user-added member) marks the topic's cached centroid stale (vec_n = -1);
        -- topic_cluster rebuilds it on its next load. named_members is kept.
        -- A re-indexed source (edited meeting, re-summarized episode) has new text and a new
        -- vector: its topics' centroids go stale and it is queued to re-cluster.
        CREATE TRIGGER IF NOT EXISTS topic_source_reindexed
        AFTER UPDATE OF indexed_at_unix_ms ON topic_source
        WHEN new.indexed_at_unix_ms IS NOT old.indexed_at_unix_ms BEGIN
            UPDATE topic_stats SET vec_n = -1, vec_sum = NULL
             WHERE topic_id IN (SELECT topic_id FROM topic_member WHERE source_id = new.id);
            UPDATE topic_source SET assigned_at_unix_ms = NULL WHERE id = new.id;
        END;
        CREATE TRIGGER IF NOT EXISTS topic_member_ad AFTER DELETE ON topic_member BEGIN
            UPDATE topic_stats SET vec_n = -1, vec_sum = NULL WHERE topic_id = old.topic_id;
        END;
        CREATE TRIGGER IF NOT EXISTS topic_member_au AFTER UPDATE OF origin, topic_id ON topic_member BEGIN
            UPDATE topic_stats SET vec_n = -1, vec_sum = NULL
             WHERE topic_id IN (old.topic_id, new.topic_id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_member_ai AFTER INSERT ON topic_member
        WHEN new.origin != 'auto' BEGIN
            UPDATE topic_stats SET vec_n = -1, vec_sum = NULL WHERE topic_id = new.topic_id;
        END;
        CREATE TRIGGER IF NOT EXISTS topic_dirty_meeting
        AFTER UPDATE OF end_unix_ms, title, attendees, summary_tldr ON meeting BEGIN
            INSERT INTO topic_dirty SELECT 'meeting', new.id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'meeting' AND ref_id = new.id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_dirty_note_ai AFTER INSERT ON meeting_note_draft BEGIN
            INSERT INTO topic_dirty SELECT 'meeting', new.meeting_id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'meeting' AND ref_id = new.meeting_id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_dirty_note_au
        AFTER UPDATE OF summary_edited ON meeting_note_draft BEGIN
            INSERT INTO topic_dirty SELECT 'meeting', new.meeting_id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'meeting' AND ref_id = new.meeting_id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_dirty_action_ai AFTER INSERT ON meeting_action_item BEGIN
            INSERT INTO topic_dirty SELECT 'meeting', new.meeting_id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'meeting' AND ref_id = new.meeting_id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_dirty_action_au
        AFTER UPDATE OF text ON meeting_action_item BEGIN
            INSERT INTO topic_dirty SELECT 'meeting', new.meeting_id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'meeting' AND ref_id = new.meeting_id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_dirty_action_ad AFTER DELETE ON meeting_action_item BEGIN
            INSERT INTO topic_dirty SELECT 'meeting', old.meeting_id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'meeting' AND ref_id = old.meeting_id);
        END;
        CREATE TRIGGER IF NOT EXISTS topic_dirty_episode
        AFTER UPDATE OF status, summary, window_title, hidden ON episodes BEGIN
            INSERT INTO topic_dirty SELECT 'episode', new.id
             WHERE NOT EXISTS (SELECT 1 FROM topic_dirty WHERE kind = 'episode' AND ref_id = new.id);
        END;"
    ))?;
    tx.commit()?;
    // noise: 1 = never filed or clustered. attempts: failed Jev calls for a queued source.
    ensure_column(conn, "topic_source", "noise", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(
        conn,
        "topic_judge_todo",
        "attempts",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // Episodes: characters of summary + window title at the start of the text (NULL for other
    // kinds), where one alias mention files the episode.
    ensure_column(conn, "topic_source_text", "head_len", "INTEGER")?;
    // Local only (the topic table is never synced): set while the name is a placeholder
    // from the entity-list fallback, and the last failed model attempt to replace it.
    ensure_column(conn, "topic", "name_fallback_at_unix_ms", "INTEGER")?;
    ensure_column(conn, "topic", "name_attempt_at_unix_ms", "INTEGER")?;
    mark_old_auto_names_provisional(conn)?;
    ensure_column(conn, "topic_step", "source_id", "INTEGER")?;
    ensure_column(conn, "topic_extraction", "source_id", "INTEGER")?;
    // Pulled rows whose source is not here yet; indexing looks them up by key (`attach_source`).
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_topic_step_unattached ON topic_step(source_key) WHERE source_id IS NULL",
        [],
    )?;
    ensure_entity_name_key(conn)?;
    super::exclusion::ensure_exclusion_schema(conn)
}

/// Once per database: before AI naming, no model ever named a topic, so every automatic
/// name already stored is an entity-list placeholder. Marks them as placeholders so the
/// naming pass replaces them and Settings counts them. A kv_meta flag (not "was the column
/// just added") keeps it to one run even where a test build already added the column.
fn mark_old_auto_names_provisional(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let first = tx.execute(
        "INSERT OR IGNORE INTO kv_meta (key, value) VALUES ('topic_fallback_names_marked', '1')",
        [],
    )?;
    if first > 0 {
        tx.execute(
            "UPDATE topic SET name_fallback_at_unix_ms = ?1 \
             WHERE name_is_user = 0 AND name != '' AND name_fallback_at_unix_ms IS NULL",
            [crate::now_unix_ms()],
        )?;
    }
    tx.commit()
}

/// Adds `table.column` to databases that predate it. No check first: another connection
/// can add it between a check and the ALTER, so "duplicate column name" counts as done.
pub(super) fn ensure_column(conn: &Connection, table: &str, column: &str, decl: &str) -> rusqlite::Result<()> {
    match conn.execute(
        &format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"),
        [],
    ) {
        Err(rusqlite::Error::SqliteFailure(_, Some(m))) if m.contains("duplicate column name") => {
            Ok(())
        }
        r => r.map(|_| ()),
    }
}

/// Adds and backfills `entity.name_key` on databases created before it existed.
fn ensure_entity_name_key(conn: &Connection) -> rusqlite::Result<()> {
    let has: bool = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('entity') WHERE name = 'name_key'",
        [],
        |r| r.get(0),
    )?;
    if !has {
        conn.execute("ALTER TABLE entity ADD COLUMN name_key TEXT", [])?;
        let rows: Vec<(i64, String)> = {
            let mut stmt = conn.prepare(
                "SELECT id, display FROM entity \
                 WHERE kind = 'person' AND key LIKE 'email:%' AND display != substr(key, 7)",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        for (id, display) in rows {
            conn.execute(
                "UPDATE entity SET name_key = ?1 WHERE id = ?2",
                params![name_key(&display), id],
            )?;
        }
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_entity_name_key ON entity(name_key) WHERE name_key IS NOT NULL",
        [],
    )?;
    Ok(())
}

/// Deletes entities with no mentions and topics with no member rows of any origin.
/// A topic whose members are all `removed` tombstones is kept (hidden from lists elsewhere),
/// and so is any topic with a seed record: a deleted seed's record is the tombstone that
/// stops an older live copy from reviving it.
pub(crate) fn prune_orphans(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM entity WHERE id NOT IN (SELECT entity_id FROM entity_mention);
         DELETE FROM topic WHERE id NOT IN (SELECT topic_id FROM topic_member)
            AND id NOT IN (SELECT topic_id FROM topic_seed);
         DELETE FROM topic_seed WHERE topic_id NOT IN (SELECT id FROM topic) AND deleted = 0;
         DELETE FROM topic_stats WHERE topic_id NOT IN (SELECT id FROM topic);
         DELETE FROM topic_idea WHERE topic_id NOT IN (SELECT id FROM topic)
            OR entity_id NOT IN (SELECT id FROM entity);",
    )
}

/// Turns the sources for `ref_ids` of `kind` into stubs: `ref_id = NULL, stub = 1`, title and
/// ts kept, so memberships outlive the deleted content. Returns the number stubbed.
pub(crate) fn stub_sources_for_retention(
    conn: &Connection,
    kind: &str,
    ref_ids: &[i64],
) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare_cached(
        "UPDATE topic_source SET ref_id = NULL, stub = 1 WHERE kind = ?1 AND ref_id = ?2",
    )?;
    let mut n = 0;
    for id in ref_ids {
        // The stub keeps memberships but not the content copied into steps.
        for t in ["topic_step", "topic_extraction", "topic_step_attempt"] {
            conn.execute(
                &format!("DELETE FROM {t} WHERE source_id IN (SELECT id FROM topic_source WHERE kind = ?1 AND ref_id = ?2)"),
                params![kind, id],
            )?;
        }
        n += stmt.execute(params![kind, id])?;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        MeetingStatus, MeetingTrigger, NewMeeting, NewMeetingSnapshot, RetentionPolicy, Store,
    };

    const DAY: i64 = 86_400_000;

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// A topic's live-member count reads only the (topic_id, origin) index, never the table.
    #[test]
    fn topic_member_count_by_origin_is_answered_from_the_index() {
        let s = Store::open_in_memory().unwrap();
        let plan: Vec<String> = s
            .conn
            .prepare("EXPLAIN QUERY PLAN SELECT COUNT(*) FROM topic_member x WHERE x.topic_id = 1 AND x.origin != 'removed'")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan.iter().any(|p| p.contains("COVERING INDEX idx_topic_member_topic_origin")),
            "{plan:?}"
        );
    }

    /// The column is already there (added by another connection after any check): no error.
    #[test]
    fn ensure_column_tolerates_an_existing_column() {
        let s = Store::open_in_memory().unwrap();
        for _ in 0..2 {
            ensure_column(
                &s.conn,
                "topic_source",
                "noise",
                "INTEGER NOT NULL DEFAULT 0",
            )
            .unwrap();
        }
    }

    /// Names stored before AI naming become placeholders once; later model names stay put.
    #[test]
    fn old_auto_names_are_marked_provisional_once() {
        let s = Store::open_in_memory().unwrap();
        let add = |name: &str, user: i64| {
            s.conn
                .execute(
                    "INSERT INTO topic (name, name_is_user, name_dirty, created_at_unix_ms, updated_at_unix_ms) VALUES (?1, ?2, 0, 0, 0)",
                    params![name, user],
                )
                .unwrap();
            s.conn.last_insert_rowid()
        };
        let auto = add("a@x.com · b@y.com", 0);
        let user = add("Kitchen remodel", 1);
        let blank = add("", 0);
        // As on a database that predates the flag.
        s.conn.execute("DELETE FROM kv_meta WHERE key = 'topic_fallback_names_marked'", []).unwrap();
        mark_old_auto_names_provisional(&s.conn).unwrap();
        let marked = |id: i64| -> bool {
            s.conn
                .query_row("SELECT name_fallback_at_unix_ms IS NOT NULL FROM topic WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert!(marked(auto));
        assert!(!marked(user));
        assert!(!marked(blank));
        // A model names it; the next open must not mark it again.
        s.conn.execute("UPDATE topic SET name = 'Q3 planning', name_fallback_at_unix_ms = NULL WHERE id = ?1", [auto]).unwrap();
        mark_old_auto_names_provisional(&s.conn).unwrap();
        assert!(!marked(auto));
    }

    fn add_source(s: &Store, kind: &str, ref_id: i64, title: &str, ts: i64) -> i64 {
        s.conn
            .execute(
                "INSERT INTO topic_source (kind, ref_id, ts_unix_ms, title, indexed_at_unix_ms) VALUES (?1, ?2, ?3, ?4, 0)",
                params![kind, ref_id, ts, title],
            )
            .unwrap();
        s.conn.last_insert_rowid()
    }

    /// One entity mention, one topic, one membership for `source_id`.
    fn attach(s: &Store, source_id: i64) {
        s.conn
            .execute_batch(&format!(
                "INSERT INTO entity (kind, key, display, updated_at_unix_ms) VALUES ('person', 'a{source_id}', 'A', 0);
                 INSERT INTO entity_mention (entity_id, source_id, weight) VALUES (last_insert_rowid(), {source_id}, 1.0);
                 INSERT INTO topic (name, created_at_unix_ms, updated_at_unix_ms) VALUES ('t', 0, 0);
                 INSERT INTO topic_member (topic_id, source_id, origin, score) VALUES (last_insert_rowid(), {source_id}, 'auto', 1.0);
                 INSERT INTO topic_source_vec (rowid, embedding) VALUES ({source_id}, zeroblob({EMBEDDING_DIM} * 4));"
            ))
            .unwrap();
    }

    fn meeting(s: &Store, start: i64) -> i64 {
        s.insert_meeting(&NewMeeting {
            device_id: "d".into(),
            start_unix_ms: start,
            end_unix_ms: Some(start + 1000),
            title: "m".into(),
            attendees: vec![],
            trigger: MeetingTrigger::Manual,
            audio_path: None,
            status: MeetingStatus::Completed,
        })
        .unwrap()
    }

    #[test]
    fn init_is_idempotent_with_topic_tables() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.db");
        drop(Store::open(&p, dir.path()).unwrap());
        let s = Store::open(&p, dir.path()).unwrap();
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source"), 0);
    }

    #[test]
    fn manual_item_delete_leaves_nothing() {
        let s = Store::open_in_memory().unwrap();
        s.conn
            .execute(
                "INSERT INTO items (device_id, kind, source, ts_unix_ms, body_text, external_id) VALUES ('d','email','gmail',1,'b','x1')",
                [],
            )
            .unwrap();
        let item_id = s.conn.last_insert_rowid();
        let sid = add_source(&s, "email", item_id, "hi", 1);
        attach(&s, sid);
        s.delete_email_items(&["x1".to_string()]).unwrap();
        prune_orphans(&s.conn).unwrap();
        for t in [
            "topic_source",
            "entity_mention",
            "topic_member",
            "topic_source_vec",
            "entity",
            "topic",
        ] {
            assert_eq!(count(&s, &format!("SELECT COUNT(*) FROM {t}")), 0, "{t}");
        }
    }

    #[test]
    fn delete_meeting_wipes_its_source() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, 1000);
        let sid = add_source(&s, "meeting", m, "m", 1000);
        attach(&s, sid);
        assert!(s.delete_meeting(m).unwrap());
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source"), 0);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_member"), 0);
    }

    #[test]
    fn retention_leaves_a_stub() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, 1000);
        let snap_item: i64 = {
            s.insert_meeting_snapshot(&NewMeetingSnapshot {
                meeting_id: m,
                captured_unix_ms: 1100,
                file_path: "/x.png".into(),
                width: 1,
                height: 1,
                ocr_text: "slide text".into(),
            })
            .unwrap()
            .unwrap();
            count(&s, "SELECT id FROM items WHERE kind = 'snapshot'")
        };
        let ms = add_source(&s, "meeting", m, "Standup", 1000);
        let ss = add_source(&s, "snapshot", snap_item, "Slide", 1100);
        attach(&s, ms);
        attach(&s, ss);
        s.apply_retention(
            &RetentionPolicy {
                capture_item_days: None,
                meeting_days: Some(1),
                conversation_days: None,
            },
            1000 + 10 * DAY,
        )
        .unwrap();
        assert_eq!(count(&s, "SELECT COUNT(*) FROM meeting"), 0);
        assert_eq!(
            count(&s, "SELECT COUNT(*) FROM items WHERE kind = 'snapshot'"),
            0
        );
        assert_eq!(
            count(&s, "SELECT COUNT(*) FROM topic_source WHERE stub = 1 AND ref_id IS NULL AND title IN ('Standup','Slide') AND ts_unix_ms IN (1000, 1100)"),
            2
        );
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_member"), 2);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM entity_mention"), 2);
    }

    #[test]
    fn prune_removes_orphan_entities_and_empty_topics() {
        let s = Store::open_in_memory().unwrap();
        s.conn
            .execute_batch(
                "INSERT INTO entity (kind, key, display, updated_at_unix_ms) VALUES ('person','z','Z',0);
                 INSERT INTO topic (name, created_at_unix_ms, updated_at_unix_ms) VALUES ('t',0,0);",
            )
            .unwrap();
        prune_orphans(&s.conn).unwrap();
        assert_eq!(count(&s, "SELECT COUNT(*) FROM entity"), 0);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic"), 0);
    }

    #[test]
    fn deleting_a_source_marks_auto_named_topics_for_renaming() {
        let s = Store::open_in_memory().unwrap();
        let a = add_source(&s, "meeting", 1, "a", 1);
        let b = add_source(&s, "meeting", 2, "b", 2);
        s.conn
            .execute_batch(&format!(
                "INSERT INTO topic (id, name, name_dirty, name_is_user, created_at_unix_ms, updated_at_unix_ms)
                   VALUES (1,'auto',0,0,0,0), (2,'mine',0,1,0,0), (3,'stubbed',0,0,0,0);
                 INSERT INTO topic_member (topic_id, source_id, origin)
                   VALUES (1,{a},'auto'), (2,{a},'auto'), (3,{b},'auto');
                 DELETE FROM kv_meta WHERE key = 'topic_prune_dirty';"
            ))
            .unwrap();
        // Retention keeps a stub: nothing was deleted, names stay.
        stub_sources_for_retention(&s.conn, "meeting", &[2]).unwrap();
        let flag = "SELECT COUNT(*) FROM kv_meta WHERE key = 'topic_prune_dirty'";
        assert_eq!(count(&s, flag), 0);
        s.conn
            .execute("DELETE FROM topic_source WHERE id = ?1", [a])
            .unwrap();
        assert_eq!(
            count(
                &s,
                "SELECT CAST(group_concat(name_dirty, '') AS INTEGER) FROM (SELECT name_dirty FROM topic ORDER BY id)"
            ),
            100,
            "auto-named topic only"
        );
        assert_eq!(count(&s, flag), 1);
    }

    #[test]
    fn changed_triggers_replace_old_ones_and_items_trigger_filters_kind() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.db");
        {
            let s = Store::open(&p, dir.path()).unwrap();
            s.conn
                .execute_batch(
                    "DROP TRIGGER topic_source_items_ad;
                     CREATE TRIGGER topic_source_items_ad AFTER DELETE ON items BEGIN SELECT 1; END;",
                )
                .unwrap();
            s.conn.pragma_update(None, "user_version", 0).unwrap();
        }
        let s = Store::open(&p, dir.path()).unwrap();
        let sql: String = s
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'topic_source_items_ad'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            sql.contains("WHEN old.kind IN ('email', 'calendar_event', 'snapshot', 'note')"),
            "{sql}"
        );
    }

    #[test]
    fn prune_keeps_tombstone_only_topics() {
        let s = Store::open_in_memory().unwrap();
        s.conn
            .execute_batch(
                "INSERT INTO topic (name, created_at_unix_ms, updated_at_unix_ms) VALUES ('t',0,0);
                 INSERT INTO topic_member (topic_id, source_id, origin, score) VALUES (1, 99, 'removed', 0);",
            )
            .unwrap();
        prune_orphans(&s.conn).unwrap();
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic"), 1);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_member"), 1);
    }
}
