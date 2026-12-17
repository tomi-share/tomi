#!/usr/bin/env bash
# Writes the notes of an app release on stdout (docs/RELEASES.md, rules 3 to 5).
#
#   release-notes.sh v1.2.3 > notes.md
#
# One release carries every app built by CI (Android and Windows): the notes list the changes and how to verify each file. A partial
# release builds only one of them and carries the other over, unchanged, from the previous release that had it: the notes say so.
#
# Environment (all optional except where stated):
#   GITHUB_REPOSITORY      owner/name, used in the verification commands (default: tomi-share/tomi)
#   RELEASE_SHA            the commit the release was built from (default: the commit of the tag)
#   RELEASE_RUN_URL        URL of the workflow run that built the files
#   ANDROID_CERT_SHA256    SHA-256 fingerprint of the signing certificate (Android; public information)
#   ASSET_APK / ASSET_APK_PLAY / ASSET_EXE  published file names (foss APK, play APK, installer), for the verification commands
#   WINDOWS_SIGNED         "true" when the installer was signed through SignPath
#   BUILT                  apps built by this release, comma separated (default: android,windows)
#   ANDROID_CARRIED        tag of the release the two APKs were carried over from (empty: built by this release)
#   WINDOWS_CARRIED        same for the installer
#   ANDROID_SINCE          tag of the release that last BUILT the Android app before this one (default: the previous release)
#   WINDOWS_SINCE          same for the installer
#
# The change list of an app starts at the release that last built it, not at the previous release: after a partial release
# (Windows only, say) the previous release never listed the Android commits, and starting there would lose them for good.
#
# The notes carry no secret: commit subjects of a public repository, public fingerprints and commands. Run it where the
# previous tags are fetched (`git fetch --tags`, full history) so that the change list can start at the previous release.

set -euo pipefail

tag="${1:?usage: release-notes.sh <vX.Y.Z[-beta.N]>}"
repo="${GITHUB_REPOSITORY:-tomi-share/tomi}"
sha="${RELEASE_SHA:-$(git rev-list -n 1 "$tag" 2>/dev/null || git rev-parse HEAD)}"
built="${BUILT:-android,windows}"
android_carried="${ANDROID_CARRIED:-}"
windows_carried="${WINDOWS_CARRIED:-}"
android_since="${ANDROID_SINCE:-}"
windows_since="${WINDOWS_SINCE:-}"

if [[ "$tag" =~ ^v([0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?)$ ]]; then
  version="${BASH_REMATCH[1]}"
else
  echo "'$tag' is not an app release tag" >&2
  exit 1
fi

title="Tomi ${version}"
paths=(crates/core spec)
case ",${built}," in *,android,*) paths=(apps/android "${paths[@]}") ;; esac
case ",${built}," in *,windows,*) paths=(apps/windows crates/cli "${paths[@]}") ;; esac

joined="$(IFS=,; echo "${paths[*]}")"; joined="${joined//,/, }"
# The previous release: the highest earlier `vX.Y.Z` tag or, before the grouped releases, `android-vX.Y.Z` / `windows-vX.Y.Z`.
# Semver order: the hyphen of a suffix is written `~`, which `sort -V` puts before the end of the string (1.2.3-beta.1 < 1.2.3).
previous_tag="$(git tag --list 'v[0-9]*.[0-9]*.[0-9]*' 'android-v[0-9]*.[0-9]*.[0-9]*' 'windows-v[0-9]*.[0-9]*.[0-9]*' | grep -vx "$tag" \
  | awk '{ v = $0; sub(/^[a-z]+-/, "", v); sub(/^v/, "", v); sub(/-/, "~", v); print v, $0 }' | sort -V -k1,1 | tail -n 1 | cut -d' ' -f2 || true)"
api_version="$(grep -E '^pub const API_VERSION' crates/core/src/format.rs | sed -E 's/.*=[[:space:]]*([0-9]+).*/\1/')"
relay_version="$(awk '/^\[workspace.package\]/{p=1; next} /^\[/{p=0} p && /^version[[:space:]]*=/{gsub(/.*=[[:space:]]*"|".*/, ""); print; exit}' Cargo.toml)"

echo "# ${title}"
echo
echo "Built from commit \`${sha}\`${RELEASE_RUN_URL:+ by ${RELEASE_RUN_URL}}."
echo
apk="${ASSET_APK:-tomi-android-${version}.apk}"
apk_play="${ASSET_APK_PLAY:-tomi-android-play-${version}.apk}"
exe="${ASSET_EXE:-tomi-windows-${version}-setup.exe}"

echo "This release carries the Android app (two builds) and the Windows installer."
if [ -n "$android_carried" ] || [ -n "$windows_carried" ]; then
  echo
  echo "It is a partial release: only ${built//,/, } was built from this commit, the other app is carried over from an earlier release:"
  [ -z "$android_carried" ] || echo "- The two Android APKs are **not rebuilt**: they are the files of \`${android_carried}\`, carried over unchanged (their own version number is in their file names)."
  [ -z "$windows_carried" ] || echo "- The Windows installer is **not rebuilt**: it is the file of \`${windows_carried}\`, carried over unchanged (its own version number is in its file name)."
fi
echo

echo "## Which file for Android"
echo
echo "| File | Notifications while Tomi is closed |"
echo "|---|---|"
echo "| \`${apk}\` | through [UnifiedPush](https://unifiedpush.org), with a distributor app such as ntfy; no Google services library in it |"
echo "| \`${apk_play}\` | through Google (Firebase Cloud Messaging), nothing else to install; a UnifiedPush distributor, if there is one, is used first |"
echo
echo "They are the same app, signed with the same key: either one installs over the other of the same or an earlier version, and your data stays. Each service also has to be switched on by whoever runs your relay. The updates of the app (a setting, off by default) stay with the file you chose."
echo

echo "## Compatibility"
echo
echo "- Protocol: Tomi format v1 and relay API v${api_version} (frozen test vectors in \`spec/vectors/v1\` and \`spec/vectors/pairing-v1\`)."
echo "- Relay: works with any \`tomi-relay\` that speaks API v${api_version}. The relay at the time of this release is ${relay_version}."
echo "- Devices of one space can run different app versions as long as they speak the same protocol version."
echo

# Where the change list of an app starts: the release that last built it (given by the workflow, which reads it from the
# published files), or the previous release when nothing says so. A tag that is not here falls back the same way.
since_of() { # <android|windows>
  local s=""
  case "$1" in
    android) s="$android_since" ;;
    windows) s="$windows_since" ;;
  esac
  if [ -n "$s" ] && git rev-parse -q --verify "refs/tags/${s}" >/dev/null; then
    echo "$s"
  else
    echo "$previous_tag"
  fi
}

# The commits of every built app since its own starting point (its folder, the core and the spec), each once.
commits=""
starts=""
labels=""
for app in android windows; do
  case ",${built}," in *,"${app}",*) ;; *) continue ;; esac
  start="$(since_of "$app")"
  if [ -n "$start" ]; then app_range="${start}..${sha}"; else app_range="${sha}"; fi
  # The Windows installer also ships the `tomi` command.
  folders=("apps/${app}"); [ "$app" = windows ] && folders+=(crates/cli)
  commits="${commits}$(git rev-list --no-merges "$app_range" -- "${folders[@]}" crates/core spec)"$'\n'
  starts="${starts}${start}"$'\n'
  case "$app" in android) name="Android" ;; *) name="Windows" ;; esac
  labels="${labels:+${labels}, }${name}: \`${start:-the first commit}\`"
done
commits="$(printf '%s' "$commits" | awk 'NF && !seen[$0]++')"
distinct_starts="$(printf '%s' "$starts" | sort -u | grep -c . || true)"

echo "## Changes"
echo
if [ "$distinct_starts" -gt 1 ]; then
  echo "Since the release that last built each app (${labels}; commits touching ${joined}):"
elif [ -n "$(printf '%s' "$starts" | head -n 1)" ]; then
  echo "Since \`$(printf '%s' "$starts" | head -n 1)\` (commits touching ${joined}):"
else
  echo "First release (commits touching ${joined}):"
fi
echo
# Subjects only, newest first; long histories are cut so that the notes stay readable.
if [ -n "$commits" ]; then
  total="$(printf '%s\n' "$commits" | grep -c .)"
  # shellcheck disable=SC2086 # one argument per commit
  git log --no-walk=sorted --format='- %s' -n 60 $commits
  if [ "$total" -gt 60 ]; then
    echo "- ... and $((total - 60)) more (see the commit history)."
  fi
fi
echo

echo "## Verify your download"
echo
echo "### Android"
echo
echo '```sh'
for f in "$apk" "$apk_play"; do
  echo "# ${f}"
  echo "sha256sum --check ${f}.sha256"
  echo "gh attestation verify ${f} --repo ${repo}"
  echo "apksigner verify --print-certs ${f}   # the certificate must be the one below"
done
echo '```'
echo
if [ -n "${ANDROID_CERT_SHA256:-}" ]; then
  echo "Signing certificate SHA-256: \`${ANDROID_CERT_SHA256}\`"
  echo
  echo "Android refuses to update an app signed by another key: a build signed with a different certificate is not an update of this one."
  echo
fi
echo "### Windows"
echo
echo '```sh'
echo "sha256sum --check ${exe}.sha256"
echo "gh attestation verify ${exe} --repo ${repo}"
echo '```'
echo
echo "## Code signing policy"
echo
if [ -n "$windows_carried" ]; then
  echo "The Windows installer is the one of \`${windows_carried}\`, carried over unchanged: its code signing status is the one stated in the notes of that release."
elif [ "${WINDOWS_SIGNED:-false}" = "true" ]; then
  echo "Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)."
  echo
  echo "The installer is code-signed; Windows shows SignPath Foundation as the publisher. Who may sign, how a request is approved and what the program does with your data: [code signing policy](https://github.com/${repo}/blob/${tag}/docs/CODE_SIGNING_POLICY.md). Even so, SmartScreen may warn at first: reputation builds up with downloads."
else
  echo "The Windows installer is not code-signed yet: Windows SmartScreen may warn. Verifying the attestation tells you which workflow and commit built the file. The project's plan is in the [code signing policy](https://github.com/${repo}/blob/${tag}/docs/CODE_SIGNING_POLICY.md)."
fi
echo
echo "Details: [docs/RELEASES.md](https://github.com/${repo}/blob/${tag}/docs/RELEASES.md#verifying-a-download)."
