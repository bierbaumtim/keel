#!/bin/bash
set -euo pipefail

# Signs, notarizes and staples Keel.app, then zips it. Made for CI, after
# scripts/package-macos.sh. Modelled on oraci's scripts/sign-macos.sh, without
# the .pkg: Keel is an app bundle, and a zip of the stapled app is enough.
#
# One-time setup (by a human, never by CI):
#   1. Export the "Developer ID Application" certificate from Keychain Access as .p12.
#   2. Create an App Store Connect API key (Users and Access > Integrations > Keys)
#      and download its .p8: notarytool uses it, so CI needs no Apple ID password.
#   3. base64 the .p12 and the .p8 and store them with the other values as GitHub
#      Actions secrets (APPLE_SIGNING_IDENTITY as a variable).
#
# Required env vars:
#   APP_PATH                 the built Keel.app, signed in place
#   ZIP_OUTPUT_PATH          where to write the zip
#   APPLE_CERT_P12_BASE64    Developer ID Application certificate, base64 .p12
#   APPLE_CERT_PASSWORD      password of that .p12
#   APPLE_SIGNING_IDENTITY   e.g. "Developer ID Application: Name (TEAMID)"
#   APPLE_API_KEY_BASE64     App Store Connect API key, base64 .p8
#   APPLE_API_KEY_ID         its key ID
#   APPLE_API_ISSUER_ID      its issuer ID

echo "[sign-macos] Starting"

for name in APP_PATH ZIP_OUTPUT_PATH APPLE_CERT_P12_BASE64 APPLE_CERT_PASSWORD \
  APPLE_SIGNING_IDENTITY APPLE_API_KEY_BASE64 APPLE_API_KEY_ID APPLE_API_ISSUER_ID; do
  if [[ -z "${!name:-}" ]]; then
    echo "[sign-macos] ERROR: required env var $name is not set"
    exit 1
  fi
done

if [[ ! -d "$APP_PATH" ]]; then
  echo "[sign-macos] ERROR: app not found at $APP_PATH"
  exit 1
fi

WORKDIR=$(mktemp -d)
KEYCHAIN_PATH="$WORKDIR/keel-signing.keychain-db"
KEYCHAIN_PASSWORD=$(openssl rand -base64 32)
PREVIOUS_KEYCHAINS=$(security list-keychains -d user | sed 's/[[:space:]]*"\(.*\)"[[:space:]]*/\1/')

cleanup() {
  echo "[sign-macos] Cleaning up temporary keychain and key material"
  # shellcheck disable=SC2086
  security list-keychains -d user -s $PREVIOUS_KEYCHAINS >/dev/null 2>&1 || true
  security delete-keychain "$KEYCHAIN_PATH" >/dev/null 2>&1 || true
  rm -rf "$WORKDIR"
}
trap cleanup EXIT

echo "[sign-macos] Creating temporary keychain"
security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
security set-keychain-settings -lut 21600 "$KEYCHAIN_PATH"
security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
# shellcheck disable=SC2086
security list-keychains -d user -s "$KEYCHAIN_PATH" $PREVIOUS_KEYCHAINS

echo "[sign-macos] Importing the certificate"
echo "$APPLE_CERT_P12_BASE64" | base64 --decode -o "$WORKDIR/app.p12"
security import "$WORKDIR/app.p12" -k "$KEYCHAIN_PATH" -P "$APPLE_CERT_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH" >/dev/null

echo "[sign-macos] Writing the App Store Connect API key"
API_KEY_PATH="$WORKDIR/AuthKey_${APPLE_API_KEY_ID}.p8"
echo "$APPLE_API_KEY_BASE64" | base64 --decode -o "$API_KEY_PATH"

# Inside out and one by one, not with --deep: notarization wants every program signed
# with the hardened runtime and a timestamp.
echo "[sign-macos] Codesigning the programs in $APP_PATH"
for program in "$APP_PATH"/Contents/MacOS/*; do
  codesign --force --sign "$APPLE_SIGNING_IDENTITY" --keychain "$KEYCHAIN_PATH" \
    --options runtime --timestamp "$program"
done
echo "[sign-macos] Codesigning $APP_PATH"
codesign --force --sign "$APPLE_SIGNING_IDENTITY" --keychain "$KEYCHAIN_PATH" \
  --options runtime --timestamp "$APP_PATH"
codesign --verify --strict --verbose=2 "$APP_PATH"

echo "[sign-macos] Notarizing"
ditto -c -k --keepParent "$APP_PATH" "$WORKDIR/for-notarization.zip"
xcrun notarytool submit "$WORKDIR/for-notarization.zip" \
  --key "$API_KEY_PATH" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID" \
  --wait

echo "[sign-macos] Stapling the ticket"
xcrun stapler staple "$APP_PATH"

# Zipped after stapling, so the ticket is inside.
ditto -c -k --keepParent "$APP_PATH" "$ZIP_OUTPUT_PATH"
echo "[sign-macos] Done: $ZIP_OUTPUT_PATH"
