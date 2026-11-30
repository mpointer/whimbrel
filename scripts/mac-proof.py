#!/usr/bin/env python3
"""Memory sampling and the summary for the Mac proof job (.github/workflows/mac-proof.yml).

  mac-proof.py sample  --out DIR --minutes N [--interval 60]
  mac-proof.py summary --out DIR --minutes N

`sample` runs next to the app. It reads the app's process id from DIR/proof.pid, then, once the
app has taken its pictures (DIR/proof.pictures), records `footprint` once a minute and `vmmap
--summary` at the start, the middle and the end, plus `heap` and `leaks` at the end. It never
signals the process. Every tool's exit code and error text are kept; a tool that fails does
not stop the run. When it is done it writes DIR/proof.sampled, which the app waits for before
it quits (so the end snapshots are taken while it is still alive).

`summary` reads what `sample` and the app's own log (DIR/memory-app.csv) left and writes
DIR/memory-summary.md.

Standard library only; runs on the runner's /usr/bin/python3.
"""
import argparse
import csv
import datetime
import os
import re
import subprocess
import sys
import time

SIZE_UNITS = {"B": 1, "K": 1024, "KB": 1024, "M": 1024 ** 2, "MB": 1024 ** 2, "G": 1024 ** 3, "GB": 1024 ** 3}


def to_bytes(text):
    """'172K', '64.0M', '1104 KB', '8630 B' as a byte count, or None."""
    m = re.fullmatch(r"([\d.]+)\s*([A-Za-z]*)", text.strip())
    if not m:
        return None
    unit = (m.group(2) or "B").upper()
    if unit not in SIZE_UNITS:
        return None
    return int(float(m.group(1)) * SIZE_UNITS[unit])


def human(n):
    if n is None:
        return "n/a"
    for unit, size in (("GB", 1024 ** 3), ("MB", 1024 ** 2), ("KB", 1024)):
        if abs(n) >= size:
            return "%.1f %s" % (n / size, unit)
    return "%d B" % n


def parse_footprint(text):
    """The 'Footprint: 1104 KB' figure of the footprint tool, in bytes, or None."""
    m = re.search(r"Footprint:\s*([\d.]+\s*[A-Za-z]+)", text)
    return to_bytes(m.group(1)) if m else None


def parse_vmmap_physical(text):
    """(physical footprint, peak) from vmmap's header lines, in bytes (None when absent)."""
    now = re.search(r"^Physical footprint:\s*(\S+)", text, re.M)
    peak = re.search(r"^Physical footprint \(peak\):\s*(\S+)", text, re.M)
    return (to_bytes(now.group(1)) if now else None, to_bytes(peak.group(1)) if peak else None)


ROW = re.compile(
    r"^(?P<name>\S.*?)\s{2,}(?P<virtual>\S+)\s+(?P<resident>\S+)\s+(?P<dirty>\S+)\s+(?P<swapped>\S+)"
    r"\s+(?P<volatile>\S+)\s+(?P<nonvol>\S+)\s+(?P<empty>\S+)\s+(?P<count>\d+)"
)


def parse_vmmap_regions(text):
    """The REGION TYPE table of `vmmap --summary` as {name: {virtual, resident, dirty, swapped, count}} (bytes)."""
    lines = text.splitlines()
    start = next((i for i, line in enumerate(lines) if line.startswith("REGION TYPE")), None)
    if start is None:
        return {}
    regions = {}
    for line in lines[start + 2:]:
        if not line.strip():
            break
        m = ROW.match(line)
        if not m:
            continue
        name = m.group("name").strip()
        values = {k: to_bytes(m.group(k)) or 0 for k in ("virtual", "resident", "dirty", "swapped")}
        values["count"] = int(m.group("count"))
        regions[name] = values
    return regions


def weight(region):
    """What a region adds to the physical footprint: dirty plus swapped pages."""
    return region["dirty"] + region["swapped"]


def slope_per_minute(points):
    """Least squares slope of (seconds, bytes) pairs, in bytes per minute; None with fewer than 3 points."""
    if len(points) < 3:
        return None
    n = len(points)
    mean_x = sum(p[0] for p in points) / n
    mean_y = sum(p[1] for p in points) / n
    denominator = sum((p[0] - mean_x) ** 2 for p in points)
    if denominator == 0:
        return None
    return sum((p[0] - mean_x) * (p[1] - mean_y) for p in points) / denominator * 60.0


# ----------------------------------------------------------------------------- sampling


def run_tool(argv, timeout):
    """(exit code or None, stdout, stderr). A missing tool or a timeout is reported, never raised."""
    try:
        done = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return done.returncode, done.stdout, done.stderr
    except subprocess.TimeoutExpired:
        return None, "", "timed out after %d s" % timeout
    except OSError as err:
        return None, "", str(err)


def alive(pid):
    """Whether the process exists, asked through ps: nothing is sent to it."""
    return subprocess.run(["/bin/ps", "-p", str(pid), "-o", "pid="], capture_output=True, text=True).stdout.strip() != ""


def save_marker(out):
    with open(os.path.join(out, "proof.sampled"), "w") as f:
        f.write("done\n")


def now_utc():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sample(args):
    out = args.out
    seconds = args.minutes * 60

    def wait_for(names, timeout):
        """Waits for any of `names`; gives up early when the job asks the app to quit (proof.quit)."""
        deadline = time.time() + timeout
        while time.time() < deadline:
            if any(os.path.exists(os.path.join(out, n)) for n in names):
                return True
            if os.path.exists(os.path.join(out, "proof.quit")):
                return False
            time.sleep(2)
        return False

    if not wait_for(["proof.pid"], 900):
        print("no proof.pid (after 15 minutes, or the job gave up)", file=sys.stderr)
        save_marker(out)
        return 1
    with open(os.path.join(out, "proof.pid")) as f:
        pid = int(f.read().strip())
    # The pictures come first; the memory run starts after them. A run that failed early writes proof.done instead.
    if not wait_for(["proof.pictures", "proof.done"], 3600):
        print("the app never finished its pictures", file=sys.stderr)
    t0 = time.time()
    rows = [["elapsed_s", "time_utc", "footprint_bytes", "exit_code", "note"]]
    middle_done = False

    def save(name, text):
        with open(os.path.join(out, name), "w") as f:
            f.write(text)

    def vmmap(label):
        code, stdout, stderr = run_tool(["/usr/bin/vmmap", "--summary", str(pid)], 300)
        save("vmmap-%s.txt" % label, stdout + ("\n[exit %s] %s\n" % (code, stderr) if code != 0 else ""))

    def csv_out():
        with open(os.path.join(out, "memory-external.csv"), "w", newline="") as f:
            csv.writer(f).writerows(rows)

    vmmap("start")
    next_at = 0.0
    while True:
        elapsed = time.time() - t0
        if not alive(pid):
            rows.append([int(elapsed), now_utc(), "", "", "the app is gone"])
            break
        if elapsed >= next_at:
            code, stdout, stderr = run_tool(["/usr/bin/footprint", str(pid)], 120)
            value = parse_footprint(stdout) if code == 0 else None
            rows.append([int(elapsed), now_utc(), value if value is not None else "", code if code is not None else "", "" if value else stderr.strip()[:200]])
            csv_out()
            next_at += args.interval
        if not middle_done and elapsed >= seconds / 2:
            vmmap("mid")
            middle_done = True
        if os.path.exists(os.path.join(out, "proof.memory-end")) or elapsed >= seconds + 300:
            break
        time.sleep(1)
    csv_out()
    if alive(pid):
        vmmap("end")
        code, stdout, stderr = run_tool(["/usr/bin/heap", str(pid)], 300)
        save("heap-end.txt", stdout + ("\n[exit %s] %s\n" % (code, stderr) if code != 0 else ""))
        # No MallocStackLogging: it would change the numbers being measured.
        code, stdout, stderr = run_tool(["/usr/bin/leaks", str(pid)], 900)
        save("leaks-end.txt", stdout + ("\n[exit %s] %s\n" % (code, stderr) if code != 0 else ""))
    save("proof.sampled", "done\n")
    return 0


# ----------------------------------------------------------------------------- summary


def read(path):
    try:
        with open(path) as f:
            return f.read()
    except OSError:
        return None


def read_csv(path):
    text = read(path)
    if not text:
        return []
    return list(csv.DictReader(text.splitlines()))


def table(rows, header):
    lines = ["| " + " | ".join(header) + " |", "|" + "|".join("---" for _ in header) + "|"]
    lines += ["| " + " | ".join(str(c) for c in row) + " |" for row in rows]
    return "\n".join(lines)


def summary(args):
    out = args.out
    md = ["# Whimbrel proof run: memory", ""]
    app = read_csv(os.path.join(out, "memory-app.csv"))
    ext = read_csv(os.path.join(out, "memory-external.csv"))
    points = [(float(r["elapsed_s"]), float(r["phys_footprint_bytes"])) for r in app if r.get("phys_footprint_bytes")]
    md.append("Planned length: %d minutes. App log: %d samples. footprint tool: %d samples." % (args.minutes, len(points), len([r for r in ext if r.get("footprint_bytes")])))
    md.append("")
    md.append("Debug build, unencrypted made-up library, memory and capture off, no sign-in: these numbers are lower than real use.")
    md.append("")
    if points:
        first, last = points[0], points[-1]
        peak = max(points, key=lambda p: p[1])
        middle = points[len(points) // 2]
        growth = slope_per_minute(points)
        md.append("## Footprint (what Force Quit and Activity Monitor show)")
        md.append("")
        md.append(table([
            ["start", int(first[0]), human(first[1])],
            ["middle", int(middle[0]), human(middle[1])],
            ["end", int(last[0]), human(last[1])],
            ["peak", int(peak[0]), human(peak[1])],
        ], ["point", "seconds in", "phys_footprint (app log)"]))
        md.append("")
        md.append("Change from start to end: %s. Fitted growth: %s per minute." % (human(last[1] - first[1]), human(growth) if growth is not None else "n/a (fewer than 3 samples)"))
        md.append("")
        screens = {}
        for r in app:
            if r.get("phys_footprint_bytes") and r.get("screen"):
                screens.setdefault(r["screen"], []).append(float(r["phys_footprint_bytes"]))
        if screens:
            md.append("Average footprint by the screen showing when it was read:")
            md.append("")
            md.append(table([[name, len(v), human(sum(v) / len(v))] for name, v in sorted(screens.items())], ["screen", "samples", "average"]))
            md.append("")
    else:
        md.append("The app wrote no memory log (DIR/memory-app.csv is missing or empty).")
        md.append("")
    ext_points = [(float(r["elapsed_s"]), float(r["footprint_bytes"])) for r in ext if r.get("footprint_bytes")]
    if ext_points:
        md.append("`footprint` tool (cross-check): first %s, last %s, fitted growth %s per minute." % (
            human(ext_points[0][1]), human(ext_points[-1][1]), human(slope_per_minute(ext_points)) if len(ext_points) > 2 else "n/a"))
        md.append("")

    start_text, end_text = read(os.path.join(out, "vmmap-start.txt")), read(os.path.join(out, "vmmap-end.txt"))
    if start_text and end_text:
        a, b = parse_vmmap_regions(start_text), parse_vmmap_regions(end_text)
        physical_end = parse_vmmap_physical(end_text)
        md.append("## vmmap regions, start against end (dirty plus swapped)")
        md.append("")
        names = sorted((n for n in set(a) | set(b) if not n.startswith("TOTAL")), key=lambda n: -weight(b.get(n, a.get(n))))
        rows = []
        for name in names[:12]:
            before, after = a.get(name), b.get(name)
            wb = weight(before) if before else 0
            wa = weight(after) if after else 0
            rows.append([name, human(wb), human(wa), human(wa - wb)])
        md.append(table(rows, ["region type", "start", "end", "change"]))
        md.append("")
        if physical_end[0] is not None:
            md.append("vmmap physical footprint at the end: %s (peak %s)." % (human(physical_end[0]), human(physical_end[1])))
            md.append("")
    else:
        md.append("vmmap snapshots: start %s, end %s." % ("present" if start_text else "missing", "present" if end_text else "missing"))
        md.append("")
    heap = read(os.path.join(out, "heap-end.txt"))
    if heap:
        node = re.search(r"^All zones:.*$", heap, re.M)
        md.append("## heap at the end")
        md.append("")
        md.append(node.group(0) if node else "heap printed no node summary.")
        lines = heap.splitlines()
        header = next((i for i, line in enumerate(lines) if "CLASS_NAME" in line), None)
        if header is not None:
            md.append("")
            md.append("```")
            md.extend(lines[header:header + 16])
            md.append("```")
        md.append("")
    leaks = read(os.path.join(out, "leaks-end.txt"))
    if leaks:
        found = re.search(r"^Process \d+: .*$", leaks, re.M)
        md.append("## leaks at the end")
        md.append("")
        md.append(found.group(0) if found else "leaks printed no summary line (see leaks-end.txt).")
        md.append("")
    md.append("Raw files: memory-app.csv, memory-external.csv, vmmap-start.txt, vmmap-mid.txt, vmmap-end.txt, heap-end.txt, leaks-end.txt.")
    text = "\n".join(md) + "\n"
    with open(os.path.join(out, "memory-summary.md"), "w") as f:
        f.write(text)
    print(text)
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("sample", "summary"):
        p = sub.add_parser(name)
        p.add_argument("--out", required=True)
        p.add_argument("--minutes", type=int, required=True)
        if name == "sample":
            p.add_argument("--interval", type=int, default=60)
    args = parser.parse_args(argv)
    return sample(args) if args.command == "sample" else summary(args)


if __name__ == "__main__":
    sys.exit(main())
