#!/usr/bin/env bash
# Build the signed Google Play app bundle for a release tag.
#
#   apps/mobile/android/scripts/release-aab.sh vX    # clean tree, HEAD at tag vX
#
# Builds with -PplayStore=true (no in-app update check; Play delivers updates), checks the
# signing certificate against release-sha1.txt, and copies the bundle to
# $WHIMBREL_AAB_DIR/Whimbrel-<version>-play.aab (default ~/Desktop), outside the release
# worktree, with the release notes to paste (store-notes/<version>/play.txt) beside it. It does not upload: upload the bundle in Play Console (Test and release).
#
# Needs: the Android toolchain (source ~/.config/whimbrel-android-env.sh), $WHIMBREL_KEYSTORE_DIR
# with keystore.properties, and apps/mobile/android/secrets.properties.
set -euo pipefail

TAG="${1:?usage: release-aab.sh vX}"
ANDROID_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${WHIMBREL_AAB_DIR:-$HOME/Desktop}"
cd "$(git rev-parse --show-toplevel)"

if [ -n "$(git status --porcelain)" ]; then
    echo "error: the tree is not clean; release from a clean checkout at $TAG" >&2
    exit 1
fi
if [ "$(git rev-parse HEAD)" != "$(git rev-parse "$TAG^{commit}" 2>/dev/null || true)" ]; then
    echo "error: HEAD is not at $TAG; check out the tag first" >&2
    exit 1
fi
if [ -z "${WHIMBREL_KEYSTORE_DIR:-}" ] || [ ! -f "$WHIMBREL_KEYSTORE_DIR/keystore.properties" ]; then
    echo "error: ${WHIMBREL_KEYSTORE_DIR:-<WHIMBREL_KEYSTORE_DIR unset>}/keystore.properties is missing; set WHIMBREL_KEYSTORE_DIR to the release keystore directory (apps/mobile/android/README.md)" >&2
    exit 1
fi
scripts/release-secrets.sh android
if [ ! -f "$ANDROID_DIR/secrets.properties" ]; then
    echo "error: $ANDROID_DIR/secrets.properties is missing; copy secrets.properties.example and fill it in" >&2
    exit 1
fi

scripts/check-version.sh --tag "$TAG"
VERSION="${TAG#v}"
scripts/store-notes.py check "$VERSION"

echo "==> Building the Google Play bundle"
(cd "$ANDROID_DIR" && ./gradlew -PplayStore=true :app:bundleRelease)
BUILT="$ANDROID_DIR/app/build/outputs/bundle/release/app-release.aab"

echo "==> Verifying the signature"
ACTUAL="$(keytool -printcert -jarfile "$BUILT" | sed -n 's/.*SHA1: //p' | head -1 | tr -d ':[:space:]' | tr 'A-F' 'a-f')"
EXPECTED="$(tr -d ':[:space:]' < "$ANDROID_DIR/release-sha1.txt" | tr 'A-F' 'a-f')"
if [ -z "$ACTUAL" ] || [ "$ACTUAL" != "$EXPECTED" ]; then
    echo "error: bundle signing SHA-1 '$ACTUAL' does not match release-sha1.txt '$EXPECTED'; wrong keystore?" >&2
    exit 1
fi

mkdir -p "$OUT_DIR"
AAB="$OUT_DIR/Whimbrel-$VERSION-play.aab"
cp "$BUILT" "$AAB"
NOTES="$OUT_DIR/Whimbrel-$VERSION-play-release-notes.txt"
cp "store-notes/$VERSION/play.txt" "$NOTES"
echo "==> Done: $AAB (upload it in Play Console)"
echo "    Release notes to paste there: $NOTES"
