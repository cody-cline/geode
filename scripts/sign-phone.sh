#!/usr/bin/env bash
#
# Sign the phone app and put it on a release, on the owner's own PC.
#
#   npm run tauri android build -- --apk --target aarch64 --target x86_64   (in mobile/)
#   scripts/sign-phone.sh v0.2.0
#
# The key is ~/.tauri/geode-android.jks, and the first run makes it. Android only
# updates an app with one signed by the same key, so a lost key means that
# everybody has to remove the app and pair their phone again.

set -euo pipefail

tag="${1:?Say which release it is for, e.g. scripts/sign-phone.sh v0.2.0}"
repo=cody-cline/geode
key="$HOME/.tauri/geode-android.jks"
app="$(dirname "$0")/../mobile/src-tauri/gen/android/app/build/outputs/apk/universal/release"
tools="$(ls -d "${ANDROID_HOME:-$HOME/Android/Sdk}"/build-tools/* | sort -V | tail -1)"

stop() { echo "$1" >&2; exit 1; }

[ -f "$app/app-universal-release-unsigned.apk" ] || stop "Build the phone app first. The command is at the top of this file."
built="$("$tools/aapt2" dump badging "$app/app-universal-release-unsigned.apk" | sed -n "s/.*versionName='\([^']*\)'.*/\1/p")"
[ "v$built" = "$tag" ] || stop "The phone app that is built is $built, and this is for $tag."

if [ ! -f "$key" ]; then
  # Asked on its own line, so that no answer from GitHub makes no key either.
  released="$(gh api --paginate "repos/$repo/releases" --jq '.[].assets[].name')"
  if grep -qx Geode-android.apk <<<"$released"; then
    stop "There is no key at $key, and phones already have an app signed with it. Put your backup of it there."
  fi
  echo "Making the key for the phone app. Choose a password for it, of six characters or more."
  (umask 077 && keytool -genkeypair -keystore "$key" -alias geode -keyalg RSA -keysize 4096 -validity 36500 -dname CN=Geode)
  echo "Keep a copy of $key somewhere else as well."
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
echo "Signing. It asks for that password."
"$tools/apksigner" sign --ks "$key" --out "$work/Geode-android.apk" "$app/app-universal-release-unsigned.apk"
"$tools/apksigner" verify --print-certs "$work/Geode-android.apk" | grep SHA-256
gh release upload "$tag" "$work/Geode-android.apk" --repo "$repo" --clobber
echo "The phone app is on $tag: https://github.com/$repo/releases/tag/$tag"
