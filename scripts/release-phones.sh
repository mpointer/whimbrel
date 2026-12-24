#!/usr/bin/env bash
# Publishes the phone builds for a release tag: the TestFlight upload, the Android APK
# on the public release, the Google Play bundle and its release notes (both to the
# Desktop, not uploaded), then the TestFlight notes. The notes come from store-notes/X/.
# scripts/publish-public.sh runs it last, so a release needs no separate phone step.
#
#   scripts/release-phones.sh vX
#
# Loads the maintainer's release environment (App Store Connect key, Android keystore)
# from $WHIMBREL_RELEASE_ENV, default ~/.config/whimbrel/release-env.sh, without
# printing it. Each phone script copies its secrets file in itself
# (scripts/release-secrets.sh). Both run even if the first fails; the exit status is
# non-zero if either did.
set -euo pipefail

TAG="${1:?usage: scripts/release-phones.sh vX}"
ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"

ENV_FILE="${WHIMBREL_RELEASE_ENV:-$HOME/.config/whimbrel/release-env.sh}"
if [ ! -f "$ENV_FILE" ]; then
    echo "error: $ENV_FILE not found; it sets the App Store Connect key and the Android keystore folder." >&2
    exit 1
fi
set +x
# shellcheck disable=SC1090
source "$ENV_FILE"

VERSION="${TAG#v}"
scripts/store-notes.py check "$VERSION"
BUILD_FILE="$(mktemp)"
trap 'rm -f "$BUILD_FILE"' EXIT

status=0
echo "==> iPhone: TestFlight upload for $TAG"
if ! WHIMBREL_BUILD_FILE="$BUILD_FILE" apps/mobile/ios/scripts/testflight-upload.sh; then
    echo "error: the TestFlight upload failed; the Android upload still runs." >&2
    status=1
fi
echo "==> Android: APK for $TAG"
if ! apps/mobile/android/scripts/release-apk.sh "$TAG"; then
    echo "error: the Android APK upload failed." >&2
    status=1
fi
# After the APK, so the APK is never built with -PplayStore=true.
echo "==> Android: Google Play bundle for $TAG"
if ! apps/mobile/android/scripts/release-aab.sh "$TAG"; then
    echo "error: the Google Play bundle build failed." >&2
    status=1
fi
# Last, because Apple takes 5 to 30 minutes to process the upload and the notes need it done.
BUILD="$(cat "$BUILD_FILE")"
if [ -n "$BUILD" ]; then
    echo "==> iPhone: TestFlight notes for $TAG ($BUILD), once Apple has processed it"
    if ! scripts/store-notes.py testflight "$VERSION" --build "$BUILD"; then
        echo "error: the TestFlight notes were not set. Rerun: source $ENV_FILE && scripts/store-notes.py testflight $VERSION --build $BUILD" >&2
        status=1
    fi
fi
[ "$status" -eq 0 ] && echo "==> Phones done for $TAG"
exit "$status"
