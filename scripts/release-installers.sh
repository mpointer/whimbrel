#!/usr/bin/env bash
# Attach the Mac and Windows installers of release vX to the public GitHub release, so
# people can download them without registering on the website.
#
#   scripts/release-installers.sh vX
#
# The installers come from the public update feed (updates.whimbrelapp.com), which the
# Mac publish (apps/macos/scripts/release-publish.sh) and the Windows release workflow
# fill. Each one is checked before upload: the manifest must name vX, the Mac zip must
# match the sha256 in version.json, and each Windows installer must be a PE file. Run it
# after both of those steps; scripts/publish-public.sh calls it after creating the release.
# Re-runnable: an asset already on the release is kept.
#
# Environment:
#   PUBLIC_REPO  owner/name of the public repository  (default mpointer/whimbrel)
#   UPDATES_URL  base URL of the update feed           (default https://updates.whimbrelapp.com)
set -euo pipefail

TAG="${1:-}"
[ -n "$TAG" ] && [ "$#" -eq 1 ] || { echo "usage: scripts/release-installers.sh vX" >&2; exit 2; }
VERSION="${TAG#v}"
PUBLIC_REPO="${PUBLIC_REPO:-mpointer/whimbrel}"
UPDATES_URL="${UPDATES_URL:-https://updates.whimbrelapp.com}"

gh release view "$TAG" --repo "$PUBLIC_REPO" >/dev/null 2>&1 \
    || { echo "error: $PUBLIC_REPO has no release $TAG yet; run scripts/publish-public.sh $TAG first" >&2; exit 1; }
EXISTING="$(gh release view "$TAG" --repo "$PUBLIC_REPO" --json assets -q '.assets[].name')"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
FAILED=0

# json_field FILE KEY: prints one top-level string field of a JSON file ("" when absent).
json_field() { python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1])).get(sys.argv[2]) or "")' "$1" "$2"; }

attach() { # attach FILE NAME
    if grep -qx -- "$2" <<<"$EXISTING"; then
        echo "    $2: already on the release; kept"
    else
        gh release upload "$TAG" "$1#$2" --repo "$PUBLIC_REPO" >/dev/null
        echo "    $2: attached"
    fi
}

echo "==> Mac"
curl -fsS "$UPDATES_URL/version.json" -o "$WORK/version.json"
mac_version="$(json_field "$WORK/version.json" version)"
if [ "$mac_version" != "$VERSION" ]; then
    echo "    skipped: the Mac feed serves $mac_version, not $VERSION (run the Mac publish first)" >&2
    FAILED=1
else
    mac_url="$(json_field "$WORK/version.json" url)"
    mac_sha="$(json_field "$WORK/version.json" sha256)"
    name="Whimbrel-$VERSION-mac.zip"
    curl -fsS "$mac_url" -o "$WORK/$name"
    got="$(shasum -a 256 "$WORK/$name" | cut -d' ' -f1)"
    if [ -z "$mac_sha" ] || [ "$got" != "$mac_sha" ]; then
        echo "error: $name sha256 $got does not match version.json ($mac_sha)" >&2
        exit 1
    fi
    attach "$WORK/$name" "$name"
fi

echo "==> Windows"
curl -fsS "$UPDATES_URL/windows/latest.json" -o "$WORK/latest.json"
win_version="$(json_field "$WORK/latest.json" version)"
if [ "$win_version" != "$VERSION" ]; then
    echo "    skipped: the Windows feed serves $win_version, not $VERSION (run the Windows release first)" >&2
    FAILED=1
else
    for arch in x64 arm64; do
        name="Whimbrel_${VERSION}_${arch}-setup.exe"
        if ! curl -fsS "$UPDATES_URL/windows/$name" -o "$WORK/$name"; then
            echo "    $name: not on the feed; skipped" >&2
            FAILED=1
            continue
        fi
        if [ "$(head -c 2 "$WORK/$name")" != "MZ" ]; then
            echo "error: $name is not a Windows executable" >&2
            exit 1
        fi
        attach "$WORK/$name" "$name"
    done
fi

if [ "$FAILED" = "1" ]; then
    echo "==> Some installers were not attached; rerun scripts/release-installers.sh $TAG once the feed serves $VERSION." >&2
    exit 1
fi
echo "==> Installers attached: https://github.com/$PUBLIC_REPO/releases/tag/$TAG"
