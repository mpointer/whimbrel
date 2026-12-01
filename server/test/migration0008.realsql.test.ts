import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { afterEach, expect, it } from "vitest";
import { SCHEMA_SQL } from "../src/accounts";

// Ties SCHEMA_SQL to migration 0008 (hosted backups): the schema before it (SCHEMA_SQL with the five
// backup tables and their indexes taken out) plus 0008 must equal SCHEMA_SQL, table by table, column by
// column and index by index; and 0008 must be safe to run twice.

const MIGRATION = readFileSync(new URL("../migrations/0008_backups.sql", import.meta.url), "utf8");
const BACKUP_TABLES = ["backup_account", "backup_series", "backup_snapshot", "backup_purge", "backup_challenge"];

function schemaBefore0008(): string {
  let sql = SCHEMA_SQL;
  for (const table of BACKUP_TABLES) {
    const out = sql.replace(new RegExp(`CREATE TABLE IF NOT EXISTS ${table} \\([^;]*\\);\\n`), "");
    if (out === sql) throw new Error(`SCHEMA_SQL no longer contains ${table}`);
    sql = out.replace(new RegExp(`CREATE INDEX IF NOT EXISTS ${table}_[a-z]+ [^;]*;\\n`), "");
  }
  return sql;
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

it("migration 0008 applied to the schema before it gives exactly SCHEMA_SQL, and runs twice without harm", () => {
  const migrated = fresh();
  migrated.exec(schemaBefore0008());
  const tables = () => (migrated.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all() as { name: string }[]).map((t) => t.name);
  for (const t of BACKUP_TABLES) expect(tables()).not.toContain(t);
  migrated.exec(MIGRATION);
  for (const t of BACKUP_TABLES) expect(tables()).toContain(t);
  migrated.exec(MIGRATION); // every statement is IF NOT EXISTS

  const current = fresh();
  current.exec(SCHEMA_SQL);
  expect(shape(migrated)).toEqual(shape(current));
});

it("migration 0008 is additive: it creates only backup objects and never alters an existing table", () => {
  expect(MIGRATION).not.toMatch(/\b(ALTER|DROP|DELETE|UPDATE|INSERT)\b/i);
  const created = [...MIGRATION.matchAll(/CREATE (?:TABLE|INDEX) IF NOT EXISTS (\w+)/g)].map((m) => m[1]);
  expect(created.length).toBeGreaterThan(0);
  for (const name of created) expect(name.startsWith("backup_")).toBe(true);
});
