#!/usr/bin/env python3
"""Fails when the Mac proof mode could reach a Release build.

The proof mode (apps/macos/Whimbrel/Support/ProofMode.swift: window pictures, memory log, sample
library, in-memory Keychain, data folder override) must exist only in DEBUG builds. This checks the
source, so a Release build is known to have none of it without building one:

1. ProofMode.swift and its test start with `#if DEBUG` and end with `#endif`, and have no other
   top-level conditional that could close the first one early.
2. Every other Swift file that names ProofMode or ProofDriver does so inside a `#if DEBUG` branch.
3. The sample library program is a Cargo example, not a bin and not part of the library or the
   C interface the app links: nothing in a Cargo manifest, in core/*/src or in the Xcode project
   names it.

Run from the repository root: python3 -I scripts/check-proof-debug-only.py
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROOF = os.path.join("apps", "macos", "Whimbrel", "Support", "ProofMode.swift")
PROOF_TEST = os.path.join("apps", "macos", "WhimbrelTests", "ProofModeTests.swift")
NAMES = re.compile(r"\bProof(Mode|Driver)\b")


def whole_file_guarded(text):
    """True when the file's code is one `#if DEBUG ... #endif` block and nothing else."""
    lines = [l.strip() for l in text.splitlines() if l.strip() and not l.strip().startswith("//")]
    if not lines or lines[0] != "#if DEBUG" or lines[-1] != "#endif":
        return False
    depth = 0
    for i, line in enumerate(lines):
        if re.match(r"#if\b", line):
            depth += 1
        elif line == "#endif":
            depth -= 1
            if depth == 0 and i != len(lines) - 1:
                return False
        elif line.startswith("#else") or line.startswith("#elseif"):
            if depth == 1:
                return False
    return True


def unguarded_mentions(text):
    """Line numbers where ProofMode or ProofDriver is named outside a DEBUG-only branch."""
    stack = []  # one entry per open #if: True while the current branch is DEBUG-only
    bad = []
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if re.match(r"#if\b", line):
            # `#if DEBUG` and `#if DEBUG && ...` are DEBUG-only; anything else is not.
            stack.append(bool(re.match(r"#if\s+DEBUG\b(?!\s*\|\|)", line)) and "||" not in line)
        elif re.match(r"#elseif\b", line):
            if stack:
                stack[-1] = False
        elif line == "#else":
            if stack:
                stack[-1] = False
        elif line == "#endif":
            if stack:
                stack.pop()
        elif NAMES.search(raw) and not line.startswith("//") and not any(stack):
            bad.append(number)
    return bad


def swift_files():
    for base in (os.path.join("apps", "macos", "Whimbrel"), os.path.join("apps", "macos", "WhimbrelUI"), os.path.join("apps", "macos", "WhimbrelTests")):
        for dirpath, _, names in os.walk(os.path.join(ROOT, base)):
            if "/.build" in dirpath:
                continue
            for name in names:
                if name.endswith(".swift"):
                    yield os.path.relpath(os.path.join(dirpath, name), ROOT)


def check():
    problems = []

    def text(rel):
        with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
            return f.read()

    for rel in (PROOF, PROOF_TEST):
        if not os.path.exists(os.path.join(ROOT, rel)):
            problems.append("%s is missing" % rel)
        elif not whole_file_guarded(text(rel)):
            problems.append("%s must be one `#if DEBUG ... #endif` block" % rel)
    for rel in swift_files():
        if rel in (PROOF, PROOF_TEST):
            continue
        bad = unguarded_mentions(text(rel))
        if bad:
            problems.append("%s names ProofMode outside `#if DEBUG` at line(s) %s" % (rel, ", ".join(map(str, bad))))

    example = os.path.join("core", "memory", "examples", "proof_seed.rs")
    if not os.path.exists(os.path.join(ROOT, example)):
        problems.append("%s is missing" % example)
    for dirpath, dirs, names in os.walk(os.path.join(ROOT, "core")):
        dirs[:] = [d for d in dirs if d not in ("target", "node_modules", ".git")]
        for name in names:
            rel = os.path.relpath(os.path.join(dirpath, name), ROOT)
            if not (name == "Cargo.toml" or rel.startswith(os.path.join("core", "ffi")) or "/src/" in rel or rel.endswith("/src")):
                continue
            if not name.endswith((".toml", ".rs", ".h")):
                continue
            if "proof_seed" in text(rel) and "/tests/" not in rel:
                problems.append("%s names proof_seed: the sample library program must stay a Cargo example" % rel)
    for rel in (os.path.join("apps", "macos", "project.yml"),):
        if "proof_seed" in text(rel):
            problems.append("%s names proof_seed" % rel)
    return problems


if __name__ == "__main__":
    found = check()
    for p in found:
        print("proof mode check: " + p)
    if found:
        sys.exit(1)
    print("proof mode check: clean")
