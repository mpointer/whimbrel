#!/usr/bin/python3
"""Backups Phase 0 measurements (docs/superpowers/specs/2026-11-29-backups-restore-design.md, section 17).

Throwaway tooling, read-only on a COPY of a library. It refuses the live file.

  measure.py snapshot  --db COPY --out DIR [--config cfg.json]   build the chunked, compressed, encrypted snapshot
  measure.py compare   A.json B.json                              what a day's change uploads (chunks whose id differs)
  measure.py restore   --dir DIR --schema COPY --out NEW.sqlite   download (read), decrypt, decompress, load, rebuild FTS

The snapshot is the logical-rows format of spec 3.3: one chunk per table and primary-key bucket, so a chunk
keeps its id until a row inside it changes. Chunk id = HMAC-SHA256 of the plaintext; the cipher is
ChaCha20-Poly1305 with a per-chunk subkey from HKDF, the same cipher as core/sync.
"""
import argparse, base64, hashlib, hmac, json, os, sqlite3, subprocess, sys, time, zlib

from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from cryptography.hazmat.primitives import hashes

LIVE = os.path.expanduser("~/Library/Application Support/Whimbrel")
TARGET_COMPRESSED = 8 * 1024 * 1024
ASSUMED_RATIO = 3.5
# Rebuilt on restore, or tied to the old computer, so never in a snapshot (spec 3.2 and 17.2).
SKIP_PREFIXES = ("sqlite_stat",)
KEEP_BOOKKEEPING = {"sync_row_map", "sync_meeting_map", "sync_cursor", "sync_pending_dependency"}


def fail(msg):
    sys.exit("measure.py: " + msg)


def open_copy(path):
    path = os.path.realpath(path)
    if os.path.realpath(LIVE) in path:
        fail("refusing to open anything under the live Whimbrel folder; pass a copy")
    return sqlite3.connect(path)


def tables(db):
    """(name, is_virtual) of every table; shadow tables of virtual tables are marked virtual."""
    rows = db.execute("SELECT name, sql FROM sqlite_master WHERE type='table'").fetchall()
    virtual = {n for n, s in rows if s and s.upper().startswith("CREATE VIRTUAL")}
    out = []
    for n, s in rows:
        shadow = any(n.startswith(v + "_") for v in virtual)
        out.append((n, n in virtual or shadow))
    return out


def included(db):
    keep = []
    for n, virt in tables(db):
        if virt or n.startswith(SKIP_PREFIXES) or n == "sqlite_sequence":
            continue
        keep.append(n)
    return sorted(keep)


def without_rowid(db):
    return {n for n, s in db.execute("SELECT name, sql FROM sqlite_master WHERE type='table'") if s and "WITHOUT ROWID" in s.upper()}


def where_for(table):
    # An already delivered outbox row is audit history; only undelivered ones are state.
    if table == "sync_outbox":
        return " WHERE state != 'delivered'"
    return ""


def plan(db, cfg_path):
    """cfg[table] = average rows per chunk. Boundaries are decided by a hash of the primary key (see
    boundary), so a chunk's edges do not move when other rows are inserted or deleted."""
    if cfg_path and os.path.exists(cfg_path):
        return json.load(open(cfg_path))
    cfg = {}
    pg = dict(db.execute("SELECT name, SUM(pgsize) FROM dbstat GROUP BY name").fetchall())
    wr = without_rowid(db)
    for t in included(db):
        if t in wr:
            cfg[t] = 1 << 62
            continue
        n = db.execute(f'SELECT COUNT(*) FROM "{t}"{where_for(t)}').fetchone()[0]
        if not n:
            cfg[t] = 1 << 62
            continue
        raw = max(1.0, pg.get(t, 0))
        # about 16 chunks per table, but never under 1 MB nor over 28 MB raw (8 MB compressed at ~3.5:1):
        # a small table that changes daily rewrites one small chunk, not the whole table
        target = min(TARGET_COMPRESSED * ASSUMED_RATIO, max(1 << 20, raw / 16))
        cfg[t] = max(1, int(n * target / raw))
    if cfg_path:
        json.dump(cfg, open(cfg_path, "w"), indent=1, sort_keys=True)
    return cfg


def boundary(rowid, k):
    """True when the row ENDS a chunk: Fibonacci hash of its primary key, one in k rows on average."""
    return k > 1 and (((rowid * 11400714819323198485) & 0xFFFFFFFFFFFFFFFF) >> 24) % k == 0


def enc_value(v):
    if isinstance(v, bytes):
        return "b:" + base64.b64encode(v).decode()
    return v


def enc_row(rowid, row):
    return json.dumps([rowid, *map(enc_value, row)], separators=(",", ":"), ensure_ascii=False)


def zstd(data, level=3):
    return subprocess.run(["zstd", f"-{level}", "-q", "-c"], input=data, stdout=subprocess.PIPE, check=True).stdout


def chunks(db, cfg):
    wr = without_rowid(db)
    for t in included(db):
        k = cfg.get(t, 1 << 62)
        if t in wr:
            cur = db.execute(f'SELECT 0, * FROM "{t}"{where_for(t)} ORDER BY 2, 3')
        else:
            cur = db.execute(f'SELECT rowid, * FROM "{t}"{where_for(t)} ORDER BY rowid')
        idx, buf, size = 0, [], 0
        for r in cur:
            line = enc_row(r[0], r[1:])
            buf.append(line)
            size += len(line)
            # hard cap so one unlucky run cannot grow without bound (rare; only this chunk's edge moves)
            if (t not in wr and boundary(r[0], k)) or size > 4 * TARGET_COMPRESSED * ASSUMED_RATIO:
                yield t, idx, buf
                idx, buf, size = idx + 1, [], 0
        if buf:
            yield t, idx, buf


def snapshot(a):
    db = open_copy(a.db)
    cfg = plan(db, a.config)
    out = a.out
    os.makedirs(out, exist_ok=True)
    k_dedup = os.urandom(32) if not a.key else bytes.fromhex(a.key)
    k_backup = HKDF(hashes.SHA256(), 32, None, b"whimbrel backup chunk v1").derive(k_dedup)
    k_id = HKDF(hashes.SHA256(), 32, None, b"whimbrel backup dedup v1").derive(k_dedup)
    res, tot = {}, dict(raw=0, zlib=0, zstd=0, enc=0, t_ser=0.0, t_zstd=0.0, t_aead=0.0, t_zlib=0.0)
    per_table = {}
    t0 = time.time()
    for t, bucket, lines in chunks(db, cfg):
        s0 = time.time()
        data = ("\n".join(lines)).encode()
        tot["t_ser"] += time.time() - s0
        z0 = time.time()
        zs = zstd(data)
        tot["t_zstd"] += time.time() - z0
        z1 = time.time()
        zl = zlib.compress(data, 6)
        tot["t_zlib"] += time.time() - z1
        cid = hmac.new(k_id, data, hashlib.sha256).hexdigest()
        a0 = time.time()
        sub = HKDF(hashes.SHA256(), 32, None, k_backup + bytes.fromhex(cid)).derive(k_backup)
        nonce = os.urandom(12)
        ct = nonce + ChaCha20Poly1305(sub).encrypt(nonce, zs, (b"acct|1|" + cid.encode()))
        tot["t_aead"] += time.time() - a0
        with open(os.path.join(out, cid), "wb") as f:
            f.write(ct)
        key = f"{t}/{bucket}"
        res[key] = dict(id=cid, raw=len(data), zlib=len(zl), zstd=len(zs), enc=len(ct), rows=len(lines))
        pt = per_table.setdefault(t, dict(raw=0, zlib=0, zstd=0, rows=0, chunks=0))
        for k, v in (("raw", len(data)), ("zlib", len(zl)), ("zstd", len(zs)), ("rows", len(lines)), ("chunks", 1)):
            pt[k] += v
        for k, v in (("raw", len(data)), ("zlib", len(zl)), ("zstd", len(zs)), ("enc", len(ct))):
            tot[k] += v
    tot["wall_s"] = time.time() - t0
    json.dump(dict(chunks=res, per_table=per_table, total=tot, key=k_dedup.hex()), open(os.path.join(out, "manifest.json"), "w"))
    mb = lambda x: round(x / 1048576, 1)
    print(f"chunks={len(res)} raw={mb(tot['raw'])}MB zstd3={mb(tot['zstd'])}MB zlib6={mb(tot['zlib'])}MB enc={mb(tot['enc'])}MB wall={tot['wall_s']:.0f}s")
    print(f"time: serialize(+sqlite read)~{tot['wall_s']-tot['t_zstd']-tot['t_zlib']-tot['t_aead']:.0f}s zstd={tot['t_zstd']:.0f}s zlib={tot['t_zlib']:.0f}s aead+hkdf={tot['t_aead']:.0f}s")
    for t, v in sorted(per_table.items(), key=lambda kv: -kv[1]["raw"])[:25]:
        print(f"  {t:40s} rows={v['rows']:>9} chunks={v['chunks']:>3} raw={mb(v['raw']):>8}MB zstd={mb(v['zstd']):>8}MB")


def compare(a):
    """What the day uploads: every chunk of snapshot B whose id snapshot A does not already hold."""
    A, B = json.load(open(a.a)), json.load(open(a.b))
    have = {v["id"] for v in A["chunks"].values()}
    cb = B["chunks"]
    up = {k: v for k, v in cb.items() if v["id"] not in have}
    mb = lambda x: round(x / 1048576, 2)
    total = sum(v["zstd"] for v in cb.values())
    up_b = sum(v["zstd"] for v in up.values())
    print(f"snapshot B zstd total {mb(total)}MB in {len(cb)} chunks")
    print(f"  chunks already stored {len(cb)-len(up)}; uploaded {len(up)} = {mb(up_b)}MB ({100*up_b/max(1,total):.1f}% of a full snapshot)")
    by_t = {}
    for k, v in up.items():
        t = k.rsplit("/", 1)[0]
        by_t[t] = by_t.get(t, 0) + v["zstd"]
    for t, v in sorted(by_t.items(), key=lambda kv: -kv[1])[:12]:
        print(f"    {t:40s} {mb(v)}MB")


def restore(a):
    man = json.load(open(os.path.join(a.dir, "manifest.json")))
    k_dedup = bytes.fromhex(man["key"])
    k_backup = HKDF(hashes.SHA256(), 32, None, b"whimbrel backup chunk v1").derive(k_dedup)
    schema = open_copy(a.schema)
    ddl = schema.execute("SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL").fetchall()
    if os.path.exists(a.out):
        os.remove(a.out)
    new = sqlite3.connect(a.out)
    new.execute("PRAGMA journal_mode=OFF")
    new.execute("PRAGMA synchronous=OFF")
    virtual = {n for n, v in tables(schema) if v}
    wr_new = without_rowid(schema)
    t0 = time.time()
    # tables first (no triggers, no secondary indexes: they are built after the rows, much faster)
    for typ, name, tbl, sql in ddl:
        if typ == "table" and name not in virtual and name != "sqlite_sequence" and not name.startswith("sqlite_stat"):
            new.execute(sql)
    t_schema = time.time() - t0
    t_read = t_aead = t_zstd = t_load = 0.0
    nrows = 0
    for key, v in sorted(man["chunks"].items()):
        t = key.rsplit("/", 1)[0]
        r0 = time.time()
        ct = open(os.path.join(a.dir, v["id"]), "rb").read()
        t_read += time.time() - r0
        a0 = time.time()
        sub = HKDF(hashes.SHA256(), 32, None, k_backup + bytes.fromhex(v["id"])).derive(k_backup)
        zs = ChaCha20Poly1305(sub).decrypt(ct[:12], ct[12:], b"acct|1|" + v["id"].encode())
        t_aead += time.time() - a0
        z0 = time.time()
        data = subprocess.run(["zstd", "-d", "-q", "-c"], input=zs, stdout=subprocess.PIPE, check=True).stdout
        if hmac.new(HKDF(hashes.SHA256(), 32, None, b"whimbrel backup dedup v1").derive(k_dedup), data, hashlib.sha256).hexdigest() != v["id"]:
            fail("chunk id mismatch")
        t_zstd += time.time() - z0
        l0 = time.time()
        cols = [c[1] for c in new.execute(f'PRAGMA table_info("{t}")')]
        if t in wr_new:
            q = f'INSERT INTO "{t}" ({",".join(chr(34)+c+chr(34) for c in cols)}) VALUES ({",".join("?"*len(cols))})'
        else:
            q = f'INSERT INTO "{t}" (rowid, {",".join(chr(34)+c+chr(34) for c in cols)}) VALUES ({",".join("?"*(len(cols)+1))})'
        batch = []
        for line in data.decode().split("\n"):
            row = json.loads(line)
            row = [base64.b64decode(x[2:]) if isinstance(x, str) and x.startswith("b:") else x for x in row]
            batch.append(row[1:] if t in wr_new else row)
        new.executemany(q, batch)
        nrows += len(batch)
        t_load += time.time() - l0
    new.commit()
    i0 = time.time()
    for typ, name, tbl, sql in ddl:
        if typ == "index" and tbl not in virtual and not tbl.startswith(tuple(v + "_" for v in virtual)):
            new.execute(sql)
    new.commit()
    t_index = time.time() - i0
    f0 = time.time()
    fts = {}
    for n in virtual:
        s = [x for x in ddl if x[1] == n][0][3]
        if "fts5" in s.lower():
            try:
                new.execute(s)
                new.execute(f"INSERT INTO {n}({n}) VALUES('rebuild')")
                fts[n] = "ok"
            except sqlite3.Error as e:
                fts[n] = str(e)[:60]
    new.commit()
    t_fts = time.time() - f0
    chk0 = time.time()
    ic = new.execute("PRAGMA quick_check").fetchone()[0]
    t_check = time.time() - chk0
    print(f"restore: rows={nrows} read={t_read:.1f}s aead+hkdf={t_aead:.1f}s zstd+hmac={t_zstd:.1f}s load={t_load:.1f}s indexes={t_index:.1f}s fts_rebuild={t_fts:.1f}s {fts} quick_check={ic} ({t_check:.1f}s)")
    print(f"restore total (no network) {time.time()-t0:.1f}s; new file {os.path.getsize(a.out)/1048576:.0f}MB")


def main():
    p = argparse.ArgumentParser()
    sp = p.add_subparsers(dest="cmd", required=True)
    s = sp.add_parser("snapshot")
    s.add_argument("--db", required=True); s.add_argument("--out", required=True)
    s.add_argument("--config"); s.add_argument("--key")
    c = sp.add_parser("compare"); c.add_argument("a"); c.add_argument("b")
    r = sp.add_parser("restore")
    r.add_argument("--dir", required=True); r.add_argument("--schema", required=True); r.add_argument("--out", required=True)
    a = p.parse_args()
    {"snapshot": snapshot, "compare": compare, "restore": restore}[a.cmd](a)


if __name__ == "__main__":
    main()
