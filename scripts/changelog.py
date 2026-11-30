#!/usr/bin/env python3
"""Changelog fragments: changelog.d/*.md are assembled into CHANGELOG.md at release time.

  changelog.py check [--pr]     validate fragments; with --pr (CI) also reject a direct
                                CHANGELOG.md edit on a pull request outside a release/* branch
  changelog.py preview          print the next release's notes (Unreleased + fragments)
  changelog.py release X.Y.Z [--date YYYY-MM-DD]
                                write ## [X.Y.Z] into CHANGELOG.md, empty [Unreleased],
                                delete the fragments

Stdlib only. Fragment format: `### Section` lines then `- ` items (see changelog.d/README.md).
"""
import argparse, datetime, json, os, re, sys, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FRAGS = ROOT / "changelog.d"
CHANGELOG = ROOT / "CHANGELOG.md"
ORDER = ["Mac and Windows", "Mac", "Windows", "Phones", "iPhone", "Website"]


def parse(text, where):
    """-> {section: [item markdown, ...]} in file order. An item keeps its continuation lines."""
    out, sec, errs = {}, None, []
    for n, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        m = re.match(r"^### (.+?)\s*$", line)
        if m:
            sec = m.group(1)
            if sec not in ORDER:
                errs.append(f"{where}:{n}: unknown section '{sec}' (use one of: {', '.join(ORDER)})")
            out.setdefault(sec, [])
        elif line.startswith("- "):
            if sec is None:
                errs.append(f"{where}:{n}: item before any '### Section' line")
            else:
                out[sec].append(line)
        elif line.startswith((" ", "\t")) and sec and out[sec]:
            out[sec][-1] += "\n" + line
        else:
            errs.append(f"{where}:{n}: expected '### Section' or '- item', got: {line[:60]}")
        if "—" in line:
            errs.append(f"{where}:{n}: em dash; write it in plain words")
    return out, errs


def fragments():
    files = sorted(p for p in FRAGS.glob("*.md") if p.name.lower() != "readme.md")
    return files


def merged(extra=None):
    """Fragments (and an optional existing Unreleased body) merged by section. -> (sections, errors)."""
    sections, errs = {}, []
    sources = [(None, extra)] if extra else []
    sources += [(p.relative_to(ROOT), p.read_text()) for p in fragments()]
    for where, text in sources:
        got, e = parse(text, where or "CHANGELOG.md [Unreleased]")
        errs += e
        for s, items in got.items():
            sections.setdefault(s, []).extend(items)
    return sections, errs


def render(sections):
    names = [s for s in ORDER if sections.get(s)] + [s for s in sections if s not in ORDER and sections[s]]
    return "\n\n".join(f"### {s}\n" + "\n".join(sections[s]) for s in names)


def split_unreleased(md):
    m = re.search(r"^## \[Unreleased\][ \t]*\n(.*?)(?=^## \[)", md, re.S | re.M)
    if not m:
        sys.exit("CHANGELOG.md has no '## [Unreleased]' section followed by a release")
    return m


def pr_files():
    ev = os.environ.get("GITHUB_EVENT_PATH")
    if os.environ.get("GITHUB_EVENT_NAME") != "pull_request" or not ev:
        return None
    pr = json.load(open(ev))["pull_request"]
    files, page = [], 1
    while True:
        req = urllib.request.Request(
            f"https://api.github.com/repos/{os.environ['GITHUB_REPOSITORY']}/pulls/{pr['number']}/files?per_page=100&page={page}",
            headers={"Authorization": "Bearer " + os.environ["GITHUB_TOKEN"], "Accept": "application/vnd.github+json"})
        batch = json.load(urllib.request.urlopen(req, timeout=30))
        files += [f["filename"] for f in batch]
        if len(batch) < 100:
            return files, pr["head"]["ref"]
        page += 1


def cmd_check(a):
    _, errs = merged()
    if a.pr:
        got = pr_files()
        if got and "CHANGELOG.md" in got[0] and not got[1].startswith("release/"):
            errs.append("CHANGELOG.md is edited directly. Add changelog.d/<topic>.md instead "
                        "(see changelog.d/README.md); only a release/* branch edits CHANGELOG.md.")
    for e in errs:
        print("error:", e, file=sys.stderr)
    sys.exit(1 if errs else 0)


def cmd_preview(a):
    md = CHANGELOG.read_text()
    sections, errs = merged(split_unreleased(md).group(1))
    if errs:
        sys.exit("\n".join(errs))
    print(render(sections))


def cmd_release(a):
    if not re.fullmatch(r"\d+\.\d+\.\d+", a.version):
        sys.exit("version must look like 0.9.87")
    md = CHANGELOG.read_text()
    m = split_unreleased(md)
    sections, errs = merged(m.group(1))
    if errs:
        sys.exit("\n".join(errs))
    if not any(sections.values()):
        sys.exit("nothing to release: no fragments and an empty [Unreleased]")
    date = a.date or datetime.date.today().isoformat()
    new = md[: m.start()] + f"## [Unreleased]\n\n## [{a.version}] - {date}\n\n{render(sections)}\n\n" + md[m.end():]
    CHANGELOG.write_text(new)
    for p in fragments():
        p.unlink()
    print(f"CHANGELOG.md: [{a.version}] written from {sum(len(v) for v in sections.values())} items")


ap = argparse.ArgumentParser()
sub = ap.add_subparsers(dest="cmd", required=True)
c = sub.add_parser("check"); c.add_argument("--pr", action="store_true"); c.set_defaults(f=cmd_check)
sub.add_parser("preview").set_defaults(f=cmd_preview)
r = sub.add_parser("release"); r.add_argument("version"); r.add_argument("--date"); r.set_defaults(f=cmd_release)
a = ap.parse_args()
a.f(a)
