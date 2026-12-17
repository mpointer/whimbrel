import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { afterEach, expect, it } from "vitest";
import { SCHEMA_SQL } from "../src/accounts";

// Ties SCHEMA_SQL to migration 0011 (MCP relay labels): the schema before it plus 0011 must equal SCHEMA_SQL.

const MIGRATION = readFileSync(new URL("../migrations/0011_mcp_relay.sql", import.meta.url), "utf8");

function schemaBefore0011(): string {
  const out = SCHEMA_SQL.replace(/CREATE TABLE IF NOT EXISTS mcp_relay_label \([^;]*\);\nCREATE UNIQUE INDEX IF NOT EXISTS mcp_relay_label_live [^;]*;\n\n/, "");
  if (out === SCHEMA_SQL) throw new Error("SCHEMA_SQL no longer matches the 0011 block");
  return out;
}

function shape(db: DatabaseSync) {
  const objects = db.prepare("SELECT type, name, tbl_name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name").all() as {
    type: string;
    name: string;
    tbl_name: string;
  }[];
  return objects.map((o) => ({
    ...o,
    columns:
      o.type === "table"
        ? db.prepare("SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info(?) ORDER BY cid").all(o.name)
        : db.prepare("SELECT seqno, name FROM pragma_index_info(?) ORDER BY seqno").all(o.name),
  }));
}

let dbs: DatabaseSync[] = [];
afterEach(() => {
  for (const db of dbs) db.close();
  dbs = [];
});
function fresh(): DatabaseSync {
  const db = new DatabaseSync(":memory:");
  dbs.push(db);
  return db;
}

it("migration 0011 applied to the schema before it gives exactly SCHEMA_SQL", () => {
  const migrated = fresh();
  migrated.exec(schemaBefore0011());
  const tables = () => (migrated.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all() as { name: string }[]).map((t) => t.name);
  expect(tables()).not.toContain("mcp_relay_label");
  migrated.exec(MIGRATION);
  expect(tables()).toContain("mcp_relay_label");
  const current = fresh();
  current.exec(SCHEMA_SQL);
  expect(shape(migrated)).toEqual(shape(current));
  // Running it twice is harmless.
  migrated.exec(MIGRATION);
});
