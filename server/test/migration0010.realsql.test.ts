import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { afterEach, expect, it } from "vitest";
import { SCHEMA_SQL } from "../src/accounts";

// Ties SCHEMA_SQL to migration 0010 (Start fresh): the schema before it (SCHEMA_SQL without the device
// column and the claim table) plus 0010 must equal SCHEMA_SQL, table by table and column by column.

const MIGRATION = readFileSync(new URL("../migrations/0010_start_fresh.sql", import.meta.url), "utf8");

function schemaBefore0010(): string {
  let sql = SCHEMA_SQL;
  const strip = (from: RegExp, to: string) => {
    const out = sql.replace(from, to);
    if (out === sql) throw new Error(`SCHEMA_SQL no longer matches ${from}`);
    sql = out;
  };
  strip(/,\n  recovery_enrolled_at_unix_ms INTEGER\n\);/, "\n);");
  strip(/CREATE TABLE IF NOT EXISTS start_fresh_claim \([^;]*\);\n/, "");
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

it("migration 0010 applied to the schema before it gives exactly SCHEMA_SQL", () => {
  const migrated = fresh();
  migrated.exec(schemaBefore0010());
  const columns = () => (migrated.prepare("SELECT name FROM pragma_table_info('device')").all() as { name: string }[]).map((c) => c.name);
  expect(columns()).not.toContain("recovery_enrolled_at_unix_ms");
  migrated.exec(MIGRATION);
  expect(columns()).toContain("recovery_enrolled_at_unix_ms");

  const current = fresh();
  current.exec(SCHEMA_SQL);
  expect(shape(migrated)).toEqual(shape(current));
});

it("migration 0010 only adds: one nullable column and one new table", () => {
  expect(MIGRATION).not.toMatch(/\b(DROP|DELETE|UPDATE|INSERT)\b/i);
  const code = MIGRATION.replace(/--.*$/gm, "");
  expect([...code.matchAll(/\bALTER TABLE (\w+) ADD COLUMN (\w+) INTEGER\s*;/g)].map((m) => [m[1], m[2]])).toEqual([["device", "recovery_enrolled_at_unix_ms"]]);
  expect([...code.matchAll(/CREATE TABLE IF NOT EXISTS (\w+)/g)].map((m) => m[1])).toEqual(["start_fresh_claim"]);
});
