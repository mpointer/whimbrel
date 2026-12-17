//! Which tables a snapshot holds, and the rule for each.

use rusqlite::Connection;

use crate::error::Result;

/// Tables that are not backed up although they are ordinary tables. Everything else that is not an
/// index, a virtual table or one of its shadow tables is kept (an unclassified new table defaults to
/// kept, and `tests::every_table_is_classified` makes a person look at it).
pub const LEFT_OUT: &[(&str, &str)] = &[
    (
        "mcp_client_token",
        "hashed access tokens of this computer's MCP clients; a new computer issues its own",
    ),
    (
        "mcp_oauth_code",
        "sign-in codes of cloud app clients; short lived, hashed, tied to this computer",
    ),
    (
        "mcp_oauth_token",
        "hashed access and refresh tokens of cloud app clients; a new computer issues its own",
    ),
    ("sync_round", "this computer's sync round history"),
];

/// A table whose rows are filtered. The delivered outbox is audit history.
pub const FILTERED: &[(&str, &str)] = &[("sync_outbox", "state <> 'delivered'")];

#[derive(Debug, Clone)]
pub struct TableSpec {
    pub name: String,
    /// Sorted by name.
    pub columns: Vec<String>,
    /// Primary key columns in key order. Empty: the table has none and rows are ordered by all columns.
    pub pk: Vec<String>,
    pub filter: Option<&'static str>,
}

fn quote(id: &str) -> String {
    format!("\"{}\"", id.replace('"', "\"\""))
}

pub(crate) fn quote_ident(id: &str) -> String {
    quote(id)
}

/// The ordinary tables in `conn` that a snapshot keeps.
pub fn kept_tables(conn: &Connection) -> Result<Vec<TableSpec>> {
    let mut stmt =
        conn.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
    let all: Vec<(String, Option<String>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let virtuals: Vec<&str> = all
        .iter()
        .filter(|(_, sql)| {
            sql.as_deref()
                .is_some_and(|s| s.to_ascii_uppercase().starts_with("CREATE VIRTUAL TABLE"))
        })
        .map(|(n, _)| n.as_str())
        .collect();
    let mut out = Vec::new();
    for (name, _) in &all {
        if name.starts_with("sqlite_") && name != "sqlite_sequence" {
            continue;
        }
        if virtuals.contains(&name.as_str())
            || virtuals.iter().any(|v| name.starts_with(&format!("{v}_")))
        {
            continue;
        }
        if LEFT_OUT.iter().any(|(n, _)| n == name) {
            continue;
        }
        let mut columns: Vec<(String, i64)> = Vec::new();
        let mut info = conn.prepare(&format!("PRAGMA table_info({})", quote(name)))?;
        let rows = info.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))?;
        for row in rows {
            columns.push(row?);
        }
        let mut pk: Vec<(i64, String)> = columns
            .iter()
            .filter(|(_, p)| *p > 0)
            .map(|(n, p)| (*p, n.clone()))
            .collect();
        pk.sort();
        let mut cols: Vec<String> = columns.into_iter().map(|(n, _)| n).collect();
        cols.sort();
        out.push(TableSpec {
            name: name.clone(),
            columns: cols,
            pk: pk.into_iter().map(|(_, n)| n).collect(),
            filter: FILTERED.iter().find(|(n, _)| n == name).map(|(_, f)| *f),
        });
    }
    Ok(out)
}

/// The `SELECT` that streams a table in key order.
pub(crate) fn select_sql(t: &TableSpec) -> String {
    let cols = t
        .columns
        .iter()
        .map(|c| quote(c))
        .collect::<Vec<_>>()
        .join(", ");
    let order: Vec<String> = if t.pk.is_empty() {
        t.columns.iter().map(|c| quote(c)).collect()
    } else {
        t.pk.iter().map(|c| quote(c)).collect()
    };
    let filter = t.filter.map(|f| format!(" WHERE {f}")).unwrap_or_default();
    format!(
        "SELECT {cols} FROM {}{filter} ORDER BY {}",
        quote(&t.name),
        order.join(", ")
    )
}
