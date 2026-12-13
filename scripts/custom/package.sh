#!/usr/bin/env bash
set -euo pipefail

app="${1:?usage: package.sh <Ardia.app> <out dir>}"
out="${2:?usage: package.sh <Ardia.app> <out dir>}"
: "${BUILD:?}" "${FEED_URL:?}" "${DOWNLOAD_PREFIX:?}" "${SIGN_IDENTITY:?}" "${SIGN_KEYCHAIN:?}" "${SPARKLE_KEY_FILE:?}"
case "$BUILD" in '' | *[!0-9]*) echo "package: BUILD must be a number, got '$BUILD'" >&2; exit 1 ;; esac

root="$(git rev-parse --show-toplevel)"
public_key="$(tr -d '[:space:]' < "$root/scripts/custom/sparkle-public-key")"
entitlements="$root/crates/ardia-app/resources/Ardia.entitlements"
sparkle_version=2.9.6
sparkle_sha=52bf9e88cdd972fc0c81501377a880e90d47031bd8ca5462488f843e2609e192

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "==> Sparkle $sparkle_version"
curl -fsSL --retry 3 -o "$work/sparkle.tar.xz" \
  "https://github.com/sparkle-project/Sparkle/releases/download/$sparkle_version/Sparkle-$sparkle_version.tar.xz"
[ "$(shasum -a 256 "$work/sparkle.tar.xz" | awk '{ print $1 }')" = "$sparkle_sha" ] || {
  echo "package: the Sparkle tarball doesn't match its pinned SHA-256" >&2
  exit 1
}
mkdir "$work/sparkle"
tar -xJf "$work/sparkle.tar.xz" -C "$work/sparkle" Sparkle.framework bin
codesign --verify --deep --strict "$work/sparkle/Sparkle.framework"

echo "==> Info.plist"
plist="$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$BUILD" "$plist"
plutil -replace SUFeedURL -string "$FEED_URL" "$plist"
plutil -replace SUPublicEDKey -string "$public_key" "$plist"
plutil -replace SUEnableAutomaticChecks -bool true "$plist"
plutil -replace SUAutomaticallyUpdate -bool true "$plist"
plutil -replace SUScheduledCheckInterval -integer 28800 "$plist"
plutil -lint -s "$plist"

echo "==> Signing as $SIGN_IDENTITY"
codesign --force --deep --keychain "$SIGN_KEYCHAIN" --sign "$SIGN_IDENTITY" "$app"
rm -rf "$app/Contents/Frameworks/Sparkle.framework"
ditto "$work/sparkle/Sparkle.framework" "$app/Contents/Frameworks/Sparkle.framework"
codesign --force --keychain "$SIGN_KEYCHAIN" --sign "$SIGN_IDENTITY" --entitlements "$entitlements" "$app"
codesign --verify --deep --strict "$app"
codesign -d -r- "$app" 2>&1 | grep '^designated'

echo "==> Zip and appcast"
mkdir -p "$out"
zip="$out/Ardia-$BUILD.zip"
ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
mkdir "$work/feed"
cp "$zip" "$work/feed/"
"$work/sparkle/bin/generate_appcast" --ed-key-file "$SPARKLE_KEY_FILE" --download-url-prefix "$DOWNLOAD_PREFIX" \
  --maximum-deltas 0 -o "$out/appcast.xml" "$work/feed"
grep -q "sparkle:edSignature" "$out/appcast.xml" || {
  echo "package: the appcast has no EdDSA signature" >&2
  exit 1
}
grep -q "<sparkle:version>$BUILD</sparkle:version>" "$out/appcast.xml" || {
  echo "package: the appcast doesn't list build $BUILD" >&2
  exit 1
}
echo "ready: $zip"
