#!/usr/bin/env bash
# Writes the two update manifests that the installed apps read (docs/RELEASES.md, "Automatic updates"):
#
#   latest-windows.json   Tauri static updater format; read by the Windows app (tauri-plugin-updater)
#   latest-android.json   read by the Android app (foss build; the play build has no updater, so <apk> is always the foss one)
#
# Usage: update-manifests.sh <tag> <apk> <exe> <exe.sig> <outdir>
#
# Both files describe the FILES of the release, not the release: a partial release carries the file of the other app over, so the
# version in a manifest is the version of its file (read from the file name / from the APK itself), never the tag. An app only
# updates when that version is higher than its own, so a carried file can never make an app "update" to what it already runs.
#
# Environment:
#   GITHUB_REPOSITORY      owner/name (default: tomi-share/tomi)
#   ANDROID_CERT_SHA256    signing certificate of the APK (hex, optional; written to the manifest when given)
#
# Fails closed (a missing tool or an unreadable value stops the run). Needs jq, sha256sum, and aapt2 from the Android SDK
# build-tools under $ANDROID_HOME / $ANDROID_SDK_ROOT (the same discovery as verify-android-apk.sh).
set -euo pipefail

fail() {
  echo "::error title=Update manifests::$*" >&2
  echo "Update manifests FAILED: $*" >&2
  exit 1
}

tag="${1:-}"; apk="${2:-}"; exe="${3:-}"; sig="${4:-}"; out="${5:-}"
[ -n "$out" ] || fail "usage: update-manifests.sh <tag> <apk> <exe> <exe.sig> <outdir>"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$ ]] || fail "'$tag' is not an app release tag"
for f in "$apk" "$exe" "$sig"; do [ -f "$f" ] || fail "no such file: $f"; done
repo="${GITHUB_REPOSITORY:-tomi-share/tomi}"
base="https://github.com/${repo}/releases/download/${tag}"
mkdir -p "$out"

apk_name="$(basename "$apk")"
exe_name="$(basename "$exe")"
[[ "$apk_name" =~ ^tomi-android-([0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?)\.apk$ ]] || fail "unexpected APK name: $apk_name"
apk_version="${BASH_REMATCH[1]}"
[[ "$exe_name" =~ ^tomi-windows-([0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?)-setup\.exe$ ]] || fail "unexpected installer name: $exe_name"
exe_version="${BASH_REMATCH[1]}"

# --- Android -------------------------------------------------------------------------------------------------------------------
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
[ -n "$sdk" ] && [ -d "$sdk/build-tools" ] || fail "Android SDK build-tools not found (ANDROID_HOME='${sdk}')"
bt="$(ls -1 "$sdk/build-tools" | sort -V | tail -n 1)"
aapt2="$sdk/build-tools/$bt/aapt2"
[ -x "$aapt2" ] || fail "aapt2 not found in build-tools $bt"
badging="$("$aapt2" dump badging "$apk")" || fail "aapt2 dump badging failed"
package_line="$(grep '^package: name=' <<<"$badging" | head -n 1)" || fail "no package line in the badging output"
version_code="$(sed -nE "s/.* versionCode='([0-9]+)'.*/\1/p" <<<"$package_line")"
version_name="$(sed -nE "s/.* versionName='([^']+)'.*/\1/p" <<<"$package_line")"
[[ "$version_code" =~ ^[0-9]+$ ]] || fail "could not read versionCode from the APK"
[ "$version_name" = "$apk_version" ] || fail "the APK says versionName '$version_name', its file name says '$apk_version'"

cert="$(printf '%s' "${ANDROID_CERT_SHA256:-}" | tr -d ': \r\n' | tr 'A-F' 'a-f')"
if [ -n "$cert" ] && ! printf '%s' "$cert" | grep -Eq '^[0-9a-f]{64}$'; then
  fail "ANDROID_CERT_SHA256 is not a SHA-256 (64 hex characters)"
fi

jq -n \
  --arg version_name "$version_name" \
  --argjson version_code "$version_code" \
  --arg url "${base}/${apk_name}" \
  --arg sha256 "$(sha256sum "$apk" | cut -d' ' -f1)" \
  --argjson size "$(stat -c %s "$apk")" \
  --arg cert "$cert" \
  --arg notes_url "https://github.com/${repo}/releases/tag/${tag}" \
  '{version_name: $version_name, version_code: $version_code, url: $url, sha256: $sha256, size: $size}
   + (if $cert == "" then {} else {cert_sha256: $cert} end)
   + {notes_url: $notes_url}' > "$out/latest-android.json"

# --- Windows -------------------------------------------------------------------------------------------------------------------
# The signature is the whole content of the `.sig` file that `tauri signer sign` writes (base64 text).
signature="$(tr -d '\r\n' < "$sig")"
[ -n "$signature" ] || fail "the signature file is empty: $sig"

jq -n \
  --arg version "$exe_version" \
  --arg notes "https://github.com/${repo}/releases/tag/${tag}" \
  --arg pub_date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg signature "$signature" \
  --arg url "${base}/${exe_name}" \
  '{version: $version, notes: $notes, pub_date: $pub_date,
    platforms: {"windows-x86_64": {signature: $signature, url: $url}}}' > "$out/latest-windows.json"

echo "Wrote $out/latest-android.json (versionCode ${version_code}, ${version_name}) and $out/latest-windows.json (${exe_version})."
