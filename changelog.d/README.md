# Changelog fragments

Do not edit `CHANGELOG.md` in a pull request. Add one file here instead:
`changelog.d/<branch-or-topic>.md` (lowercase, dashes, ends in `.md`). Each PR has its
own file, so merging one PR never makes another conflict.

A fragment is the same Markdown as a release entry: a `### Section` line, then `- `
items in plain words (no em dashes). Sections: `Mac and Windows`, `Mac`, `Windows`,
`Phones`, `iPhone`, `Website`. One file may hold several sections.

```
### Mac and Windows
- Whimbrel's search is faster on large libraries.

### Windows
- The tray icon no longer disappears after sleep.
```

At release time `scripts/changelog.py release X.Y.Z` (run by
`apps/macos/scripts/release-prepare.sh`) folds every fragment, and anything still
under `## [Unreleased]` in `CHANGELOG.md`, into a new `## [X.Y.Z] - date` section and
deletes the fragments. `python3 scripts/changelog.py preview` prints what the next
release will say. CI (`scripts/changelog.py check`) rejects malformed fragments and a
pull request that edits `CHANGELOG.md` directly, except a `release/*` branch.
