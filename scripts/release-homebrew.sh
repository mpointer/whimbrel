#!/usr/bin/env bash
# Point the Homebrew cask at release vX, so `brew install --cask` installs it.
#
#   scripts/release-homebrew.sh vX
#
# Changes the version and sha256 in Casks/whimbrel.rb of the public tap, as one commit on
# its main branch. The checksum is taken from the Mac zip on the public GitHub release (the
# file Homebrew downloads) and must match version.json on the update feed, so nothing is
# pushed for a missing, altered or older build. Run it after scripts/release-installers.sh;
# scripts/publish-public.sh calls it. Re-runnable: a cask already on vX is left alone.
#
# Environment:
#   PUBLIC_REPO        owner/name of the public repository  (default mpointer/whimbrel)
#   HOMEBREW_TAP_URL   git URL of the tap                   (default https://github.com/futuremeanswered/homebrew-whimbrel)
#   UPDATES_URL        base URL of the update feed          (default https://updates.whimbrelapp.com)
#   DOWNLOAD_URL       base URL of the release downloads    (default https://github.com/$PUBLIC_REPO/releases/download)
set -euo pipefail

TAG="${1:-}"
if [ "$#" -ne 1 ] || ! [[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "usage: scripts/release-homebrew.sh vX.Y.Z" >&2
    exit 2
fi
VERSION="${TAG#v}"
PUBLIC_REPO="${PUBLIC_REPO:-mpointer/whimbrel}"
HOMEBREW_TAP_URL="${HOMEBREW_TAP_URL:-https://github.com/futuremeanswered/homebrew-whimbrel}"
UPDATES_URL="${UPDATES_URL:-https://updates.whimbrelapp.com}"
DOWNLOAD_URL="${DOWNLOAD_URL:-https://github.com/$PUBLIC_REPO/releases/download}"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "==> Homebrew cask"
curl -fsSL "$UPDATES_URL/version.json" -o "$WORK/version.json"
feed="$(python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("version") or "-", d.get("sha256") or "-")' "$WORK/version.json")"
feed_version="${feed%% *}"
feed_sha="${feed##* }"
if [ "$feed_version" != "$VERSION" ]; then
    echo "error: the Mac feed serves $feed_version, not $VERSION; the cask was not changed" >&2
    exit 1
fi

name="Whimbrel-$VERSION-mac.zip"
curl -fsSL "$DOWNLOAD_URL/$TAG/$name" -o "$WORK/$name" \
    || { echo "error: $name is not on the public release; run scripts/release-installers.sh $TAG first" >&2; exit 1; }
sha="$(shasum -a 256 "$WORK/$name" | cut -d' ' -f1)"
if [ "$sha" != "$feed_sha" ]; then
    echo "error: $name sha256 $sha does not match version.json ($feed_sha); the cask was not changed" >&2
    exit 1
fi

git clone -q --depth 1 --branch main "$HOMEBREW_TAP_URL" "$WORK/tap"
python3 -I - "$WORK/tap/Casks/whimbrel.rb" "$VERSION" "$sha" <<'PY'
import re, sys
path, version, sha = sys.argv[1:]
text = open(path, encoding="utf-8").read()
for key, value in (("version", version), ("sha256", sha)):
    text, n = re.subn(rf'(?m)^(  {key} )"[^"\n]*"$', rf'\g<1>"{value}"', text)
    if n != 1:
        sys.exit(f"error: expected one {key} line in the cask, found {n}; it was not changed")
open(path, "w", encoding="utf-8").write(text)
PY

cd "$WORK/tap"
if git diff --quiet; then
    echo "    already on $VERSION; left alone"
    exit 0
fi
git commit -q -m "Whimbrel $VERSION cask" -- Casks/whimbrel.rb
git push -q origin HEAD:main
echo "    now installs $VERSION"
