# Releases

Tomi is a monorepo. The **apps built by CI (Android and Windows) share one version number and ship together in one GitHub
release**, tagged `vX.Y.Z` (or `vX.Y.Z-beta.N` for a beta, see "A beta release"); the relay has its own tag prefix and its own version. macOS is set aside (it cannot be signed and
notarised in CI without a paid Apple Developer account), and iOS goes through the stores, so neither is in the GitHub release.
Client/relay compatibility is carried by the **protocol version** (`format`, frozen vectors in `spec/vectors/vN/`), not by
application versions.

## Tag scheme

| Product | Tag | GitHub release | Trigger | Status |
|---|---|---|---|---|
| Relay | `relay-vX.Y.Z` | Linux binaries | push of the tag (`release-relay.yml`) | **in place** |
| Android, development | `android-dev-<run>` | one immutable pre-release per run, release-signed APKs `tomi-android-release.apk` (`foss`) and `tomi-android-play-release.apk` (`play`) (only when the release key is configured, see "Android release signing") | manual run of `build-apps.yml` | **in place** |
| Windows, development | `windows-dev-<run>` | one immutable pre-release per run, `tomi-windows-setup.exe` (unsigned) with `.sha256` and a build provenance attestation | manual run of `build-apps.yml` | **in place** |
| Android and Windows, stable or beta | `vX.Y.Z`, `vX.Y.Z-beta.N` | non-prerelease, **the repository's "Latest"**: two APKs (`foss` and `play`) signed with the release key and NSIS installer (not code-signed yet), each with `.sha256` and attestation, one set of notes | push of the tag (`release-apps.yml`) | **in place**, not run yet ("Cutting a stable release"); needs the repository variable `ALLOW_UNSIGNED_WINDOWS_RELEASE` until the installer is signed |
| CLI (`tomi`, Windows) | none | none of its own: `tomi.exe` is in the Windows installer, built in the same run and with the version of the app | with the Windows app | **in place** |
| iOS | none | distributed through TestFlight / App Store | | not applicable |

The `*-dev-<run>` releases are development builds, one per run of the workflow (`<run>` is the run number, with `-rN` appended
on a re-run). Each is created as a draft, filled, then published, and from then on it is immutable like every release of this
repository. The workflow keeps the last three of each product and deletes the older ones with their tag (deleting is allowed;
reusing a tag is not, and the run number never repeats). They are always marked as pre-releases and are not stable releases.
To fetch the newest one: `gh release list --limit 5`, or `gh release download android-dev-<run>`. The former rolling
`android-dev` tag is a dead name: GitHub never lets the tag of an immutable release be reused, so it is left
as it is (or deleted) and never written to again.

## Rules

1. The tag must match the version stored in the component's own files. The relay workflow enforces this against the
   Cargo workspace version; `release-apps.yml` does the same for Android (`versionName` in Gradle, and `versionCode` must grow)
   **and** Windows (`tauri.conf.json`, `package.json`, `src-tauri/Cargo.toml` and `crates/cli/Cargo.toml`) at once, with
   `.github/scripts/check-release-version.sh`: both must equal the tag. A pushed tag is never reused: fix forward with a new version.
2. The Cargo workspace version covers the Rust crates (relay, core), except `crates/cli`: the `tomi` command ships in the Windows
   installer and carries the version of the app. Android and Windows share the app version `X.Y.Z`
   (version 0.1.0 was published as `android-v0.1.0` and `windows-v0.1.0`; the grouped releases start at the next version). The Apple
   app's `MARKETING_VERSION` (`apps/apple/Config/Base.xcconfig`) is not checked: keep it at the same number by hand.
3. Release notes are scoped by path, because `crates/core` is shared:
   `git log <previous-tag>..<tag> --oneline -- apps/relay crates/core spec/` for the relay, and `apps/android`, `apps/windows`,
   `crates/core` and `spec` for an app release. A change in the core therefore shows up in every product it affects.
4. Each release states the protocol version it speaks and the minimum compatible relay or client version.
5. Release notes contain no secret and no sensitive detail. For a relay release, keep the original description (binaries,
   pointer to `infra/`) and append the changelog. There is no moving `relay-latest` pointer: releases are immutable on this repository, so assets of a published release cannot be replaced. The deployment script looks up the newest `relay-v*` release itself.
6. **GitHub's "Latest" release is the app release `vX.Y.Z`, and only that.** `release-apps.yml` creates it with `--latest`; the
   relay releases and the development builds are created with `--latest=false`, so that "Latest" always means "the newest Tomi
   app" and never a relay or a test build. (`releases/latest` is therefore usable for the apps, e.g.
   `https://github.com/tomi-share/tomi/releases/latest`; it is not for the relay, which is found by its tag prefix:
   `gh release list --json tagName,isDraft,publishedAt --jq '[.[] | select((.isDraft|not) and (.tagName|startswith("relay-v")))] | sort_by(.publishedAt) | last | .tagName'`,
   by publication date, never the first of the list, as `infra/forge/deploy.sh` does.) A beta of the apps (`vX.Y.Z-beta.N`) is an app release like the others and takes the
   badge too: see "A beta release". Until the first `vX.Y.Z` is published the badge stays on `android-v0.1.0`, which GitHub
   cannot unset; the new release replaces it.
7. Relay release: bump the workspace version in `Cargo.toml`, push `relay-vX.Y.Z`, then check the optional deploy hook step
   (see `infra/forge/` and the `FORGE_DEPLOY_URL` secret) without assuming the deployment has finished.

## Cutting a stable release

Android and Windows together, from `main` only. The repository must be public: the attestations that the release notes tell users
to verify exist only for public repositories.

1. Choose the version `X.Y.Z`. It is the same for both apps. A pushed tag builds and publishes both; to ship only one app, see "A partial release" below.
   - Android: set `versionName = "X.Y.Z"` **and raise `versionCode`** in `apps/android/app/build.gradle.kts`. Android refuses an
     update whose `versionCode` did not grow, so this is a one-way door: never lower it, never reuse it.
   - Windows: set the same `version` in `apps/windows/src-tauri/tauri.conf.json`, `apps/windows/package.json`,
     `apps/windows/src-tauri/Cargo.toml` and `crates/cli/Cargo.toml`, then refresh the two `Cargo.lock` (`cargo update -p tomi-cli`
     at the root, `cargo update -p tomi-windows` in `apps/windows/src-tauri`): the builds use `--locked`.
   - Apple: set `MARKETING_VERSION` to the same number in `apps/apple/Config/Base.xcconfig` (and raise `CURRENT_PROJECT_VERSION`).
     Nothing checks it, since the release does not carry the Apple apps.
2. Add the user-visible changes to `CHANGELOG.md`, commit, and get it onto `main` (rebase, never a merge commit).
3. Optional dry run, no tag needed: **Actions > Release apps > Run workflow**, with the tag you are about to create (for example
   `v0.2.0`), both apps ticked and **Publish** unticked. It runs every check and both builds, and publishes nothing.
4. Tag the commit on `main` and push the tag:

   ```sh
   git switch main && git pull --ff-only
   git tag -a v0.2.0 -m "Tomi 0.2.0"
   git push origin v0.2.0
   ```

5. The workflow stops, with a message, when: the tag is not `vX.Y.Z` or `vX.Y.Z-beta.N`; a version file (Android or Windows) disagrees with the tag
   or did not go up; the commit is not on `main`; the repository is private; `ALLOW_UNSIGNED_WINDOWS_RELEASE` is not `true` (while
   the installer is unsigned); the Firebase project of the `play` APK is not configured (`TOMI_FCM_*`); the Android release signing
   secrets are missing, or an APK is debuggable, debug-signed, unsigned or signed by another certificate; either build fails; a release already exists for the tag; or an attestation does not verify.
   Nothing is published unless every file of the release is good.
6. Otherwise it creates a **draft** release with the files (`tomi-android-X.Y.Z.apk`, `tomi-android-play-X.Y.Z.apk`,
   `tomi-windows-X.Y.Z-setup.exe`, each with its `.sha256`) and generated notes (protocol compatibility, path-scoped changes, verification commands, and for Android the
   certificate fingerprint), verifies the attestation of each file, and publishes it as the repository's "Latest". Then check it:
   `gh release view v0.2.0`, and run the verification commands of the notes on a downloaded copy.

### A partial release (one app only)

When only one app has changed (say a Windows fix), you do not have to rebuild and re-version the other one. **Actions > Release apps >
Run workflow**, from `main`, with the tag `vX.Y.Z`, the box of the app to build ticked, the other unticked, and **Publish** ticked:

- The checks cover only the app being built: its version files must equal `X.Y.Z` and go up. The other app's files are left alone
  (its in-app version stays what it was).
- The file of the app that is not built is **carried over unchanged** from the newest earlier stable release that holds one
  (`tomi-android-0.2.0.apk` stays named `0.2.0`, with its own `.sha256`), after its checksum is verified; a carried APK also goes
  through the APK check again and, like every file, its build provenance attestation is verified before publishing. The two APKs
  (`foss` and `play`) are always carried together, from the same release. The release therefore always holds both APKs and an
  installer, and "Latest" is never missing one.
- **The first release after `v0.2.0` must build Android**: `v0.2.0` and the releases before it hold the `foss` APK only, so there is no
  `play` APK to carry over (the run stops with a message that says so).
- The notes say which file is carried over and from which release, and list only the changes of the built app plus `crates/core` and `spec`.
- Unlike a pushed tag (which always builds both), a manual publish does not need the tag to exist: the release creates it on the
  commit of the run, which must be on `main` and the tip of the branch. The tag must not exist yet.
- The first grouped release must build both apps: there is nothing earlier to carry over. If an earlier file has no attestation
  (it was built while the repository was private), the verification stops the run, and so does a file whose checksum does not match.

Leave **Publish** unticked for a dry run: the same checks and builds, nothing published.

### A beta release

While a version is not final, the apps ship as `X.Y.Z-beta.N` (`-alpha.N` and `-rc.N` are accepted the same way, nothing else).
The procedure is the one above with the suffix everywhere: `versionName = "0.2.0-beta.1"` (and a higher `versionCode`, as for
any release), the same string in the three Windows files, the tag `v0.2.0-beta.1`, the files `tomi-android-0.2.0-beta.1.apk`,
`tomi-android-play-0.2.0-beta.1.apk` and `tomi-windows-0.2.0-beta.1-setup.exe`. What differs from a stable release, and why:

- **The order is semver.** `0.2.0-beta.1 < 0.2.0-beta.2 < 0.2.0-rc.1 < 0.2.0`: the next beta raises `N`, and the final release
  drops the suffix without changing the numbers. The version check, the notes and the Windows updater all compare this way.
- **A beta is published like a stable release: not a GitHub pre-release, and "Latest".** GitHub never gives the badge to a
  pre-release, and `releases/latest` is what the install page of the relay (`/l/`), the README and the update manifests of the
  installed apps point to. A beta marked as a pre-release would leave all three on an older release, or on none. The title and
  the file names carry the suffix, which is how a person sees that it is a beta.
- **The apps update from beta to beta and from the last beta to the final release**: Windows by the semver order above,
  Android by `versionCode` (which is why it must grow for a beta too).
- **Apple**: `MARKETING_VERSION` takes numbers only. Keep it at `X.Y.Z`, without the suffix.
- The relay marks its own betas (`relay-vX.Y.Z-beta.N`) as pre-releases, since nothing reads "Latest" for it.

A published tag is never reused, a stable release is never replaced with `--clobber`, and a mistake is fixed forward with the next
version. When you only want a build to try, run a development build (`*-dev-<run>`) from **Actions > Build apps**.

## How the release pipeline works

Technical reference for the three workflows and the scripts they use. The procedure for a person cutting a release is above.

### Why it is built this way

GitHub's *immutable releases* setting is on for this repository. Once a release is **published**, its assets cannot be added,
removed or replaced, and its tag can never be reused, not even after the release is deleted (deleting is allowed, reusing the
name is not). Everything below follows from that:

- A release is always created as a **draft**, filled, checked, and only then **published** (`gh release create --draft`, then
  `gh release edit --draft=false`). A draft is the only state in which assets can still be attached.
- Nothing is overwritten: no `--clobber`, no rolling pointer (`relay-latest`, `android-dev` and `windows-dev` are dead names).
  Development builds get a **new tag per run**; stable releases are created once and a mistake is fixed with the next version.
- Because a published release cannot be completed, a release is **all or nothing**: every file is built, checked and attested
  before the draft is published.

### The workflows

| Workflow | Starts on | Produces |
|---|---|---|
| `build-apps.yml` | manual run (**Build apps**), or called by `release-apps.yml` | the two Android APKs (`foss`, `play`) and the Windows installer as workflow artifacts (checksums, attestations, signing); when run by hand with *Publish* ticked, one development pre-release per app and per run |
| `release-apps.yml` | push of a `vX.Y.Z` tag, or manual run (**Release apps**) | the stable release `vX.Y.Z` with the two APKs and the installer, marked "Latest" |
| `release-relay.yml` | push of a `relay-vX.Y.Z` tag | the relay binaries, never "Latest" |

`build-apps.yml` is a reusable workflow (`workflow_call`) with the inputs `android`, `android_variant`, `windows` and `publish`.
`release-apps.yml` calls it with `publish: false`, so its development-release job never runs for a stable release; the called
jobs need the `id-token` and `attestations` permissions that the caller grants.

**Development builds** (`build-apps.yml`, `publish` job). One pre-release per run, tagged `android-dev-<run>` and
`windows-dev-<run>` (`<run>` is the run number, with `-rN` on a re-run). The job refuses to publish a tag that already exists as
a published release, deletes a leftover draft of the same tag, creates the pre-release as a draft with `--latest=false`, then
publishes it, and finally **prunes**: the last `KEEP_DEV_BUILDS` (3) releases of each prefix, by run number, are kept, the older ones are deleted
with their tag (`gh release delete --cleanup-tag`). Pruning only matches the `<product>-dev-` prefix, so stable tags are never touched.

**Stable releases** (`release-apps.yml`), three jobs:

1. `prepare`: derives the tag, the apps to build (`android`, `windows`) and whether to publish. A pushed tag means both apps and
   publish; a manual run takes the inputs. It runs `check-release-version.sh <tag> <apps>`, then, when publishing: the commit
   must be on `main` (for a manual run the workflow must run *from* `main` and the tag must not exist yet), the repository must be
   public, for Android the Firebase project of the `play` APK must be configured (`TOMI_FCM_PROJECT_ID`), and for the installer
   `ALLOW_UNSIGNED_WINDOWS_RELEASE` must be `true` unless SignPath signing is on.
2. `build`: calls `build-apps.yml` for the chosen apps (variant `release`).
3. `publish` (only when publishing): stages the built files under their release names (`tomi-android-X.Y.Z.apk`,
   `tomi-android-play-X.Y.Z.apk`, `tomi-windows-X.Y.Z-setup.exe`) with a fresh `.sha256`; for an app that was **not** built, carries over its file from the
   newest earlier stable release (see below); writes the notes; creates the draft; verifies the attestation of every file with
   `gh attestation verify`; publishes with `--latest`. A pushed tag already exists (`--verify-tag`); after a manual run the
   release creates it on the commit of the run (`--target <sha>`).

### Carrying a file over (partial releases)

`carry()` in the `publish` job walks `gh release list` (non-draft, non-prerelease, newest first) and takes the first release that
has an asset named `tomi-android-X.Y.Z.apk` (or `tomi-windows-X.Y.Z-setup.exe`). Pre-releases are skipped, so a development
build is never carried over. It downloads the file and its `.sha256`, checks the checksum, and copies both into the new release
**under their original names**: the version in the file name is the version the file was built at, which is the honest statement
of what it is. The carried APK goes through `verify-android-apk.sh` again; every file, carried or built, must pass
`gh attestation verify --repo <this repository>` or the run stops before publishing. If no earlier release holds the file (the
first release), the run fails with a message: the first release has to build both apps. The legacy `android-v0.1.0` and
`windows-v0.1.0` releases are valid sources.

The `play` APK has no search of its own: it is taken from the release the `foss` one was found in, so the two are always the same
version. If that release has none (`v0.2.0` and before), the run stops and asks to build Android.

The release notes get `BUILT`, `ANDROID_CARRIED` and `WINDOWS_CARRIED`, and say which file is carried over and from which release.
For a carried installer the notes do not claim a signing status of their own; they point to the notes of the source release.

### Version rules (`.github/scripts/check-release-version.sh <vX.Y.Z[-beta.N]> [android,windows]`)

The tag must be exactly `vX.Y.Z`, or `vX.Y.Z` followed by `-alpha.N`, `-beta.N` or `-rc.N`; the suffix is part of the version
and of the file names (`update-manifests.sh` and the `carry()` / `since()` patterns accept the same three). Versions are compared
as semver: the scripts write the hyphen of a suffix as `~`, which `sort -V` places before the end of the string, so
`1.2.3-beta.1` comes before `1.2.3`. For each app **being built** the version files must equal the tag: Android `versionName`
(and `versionCode` strictly greater than the previous release's), Windows `tauri.conf.json`, `package.json`,
`src-tauri/Cargo.toml` and `crates/cli/Cargo.toml`. The version must also be greater than the app's previous version. The previous release of an app is the
highest earlier `vX.Y.Z` tag or, for the first grouped release, the highest `android-vX.Y.Z` / `windows-vX.Y.Z` tag; its values are
read from that tag's tree (`git show <tag>:<file>`). An app left out is not checked, which is what lets a partial release leave
the other app's files at their old version. The script prints `version=` and `previous_tag=` for the workflow.

`release-notes.sh <vX.Y.Z>` reads `RELEASE_SHA` (the range ends at the commit, not at the tag, which may not exist yet),
`BUILT`, the `*_CARRIED` and `*_SINCE` variables, `ANDROID_CERT_SHA256`, `ASSET_APK`/`ASSET_APK_PLAY`/`ASSET_EXE` and `WINDOWS_SIGNED`; the change
list is scoped by path (`apps/android` and/or `apps/windows` with `crates/cli`, always `crates/core` and `spec`).

**Where the change list starts.** For each app the release builds, at the release that last *built* that app
(`ANDROID_SINCE` / `WINDOWS_SINCE`), not at the previous release. After a partial release the two differ: `v1.2.1` built Windows
only, so its notes listed no Android commit, and a list of `v1.2.2` that started at `v1.2.1` would lose the Android commits made
between `v1.2.0` and `v1.2.1` for good. The workflow finds that release from the published files: the newest earlier stable
release that holds the app's file, whose name carries the version of the release that built it (a carried file is copied
unchanged, name included). A commit that several apps share (core, spec) is listed once. When the starting points differ the
notes name both; without the variables, or with a tag that is not fetched, the list starts at the previous release as before.

Both scripts can be run locally from the repository root (`git fetch --tags` first). To try the success path without touching
the real repository, use a throwaway worktree (`git worktree add --detach`), bump the versions there, commit, tag locally, run
the scripts, then delete the tag and the worktree.

### "Latest"

Exactly one kind of release is marked "Latest": the app release, stable or beta ("A beta release"). `release-apps.yml` creates and publishes it with
`--latest`; `release-relay.yml` and the development builds pass `--latest=false`. GitHub cannot unset the badge on a release, so
`android-v0.1.0` keeps it until the first `vX.Y.Z` is published, which takes it over. Because a partial release carries the other
app's files over, `releases/latest` always has both APKs and an installer.

### GitHub settings this depends on (not in the repository)

- **Immutable releases**: on. Keep it on.
- **Environment `release`**: holds the Android signing secrets and the SignPath token. Its deployment rules allow `main` and tags.
  `release-apps.yml` runs from a `vX.Y.Z` tag, so the environment needs a **`v*` tag rule**; without it the Android job cannot read the
  secrets. It was added on 2026-11-27 (`gh api -X POST repos/tomi-share/tomi/environments/release/deployment-branch-policies -f name='v*' -f type=tag`),
  so the rules are now `main`, `v*`, `android-v*` and `windows-v*`. The two former tag rules can be removed.
- **Variables**: `ANDROID_RELEASE_CERT_SHA256` (pins the APK certificate, also for a carried APK), `ALLOW_UNSIGNED_WINDOWS_RELEASE`
  (until the installer is signed), `SIGNPATH_*` (signing), `TOMI_RELAY_URL`, and `TOMI_FCM_PROJECT_ID`, `TOMI_FCM_APP_ID`,
  `TOMI_FCM_SENDER_ID` with the secret `TOMI_FCM_API_KEY` (Firebase project of the `play` APK; a release that builds Android needs them).

### Failure modes worth knowing

| Symptom | Cause | What to do |
|---|---|---|
| HTTP 422 "Cannot upload assets to an immutable release" | something tried to change a published release | never reuse a tag; create a new one (a new version for a stable release, a new run for a development build) |
| Android job refused at start | the `release` environment has no rule for this ref | add the `v*` tag rule (above) or run from `main` |
| `The tag ... already exists` | a manual publish for an existing tag | pick a new version; a pushed tag already builds both |
| `No earlier release holds the ... file to carry over` | a partial release with nothing to carry | build both apps this time |
| `... has no tomi-android-play-...` | a Windows-only release after `v0.2.0` or earlier, which hold the `foss` APK only | build Android in this release |
| `No Firebase project is configured` | the `TOMI_FCM_*` values are missing: the `play` APK would be published without FCM | set them (`docs/push-android.md`), then run again |
| `gh attestation verify` fails on a carried file | the earlier release was built without an attestation (private repository at the time) | build that app in this release instead of carrying it |
| A draft is left over | the run failed after `gh release create` | delete the draft (`gh release delete <tag>`); a draft holds no tag yet |

## Android release signing

What CI publishes for Android is **only** a non-debuggable `release` build signed with the project's dedicated release key.
A debug build is debuggable (anyone with USB debugging authorised can read the app's database and use its Keystore key
through `run-as` or JDWP), and a build signed with a debug key has no safe update path. Neither is ever published.

**Two flavors, both in every release.** The Android app has two product flavors ([push-android.md](push-android.md)): `foss` (push
through UnifiedPush only, no Firebase and no Google Play services library anywhere in it) and `play` (the same app plus Firebase
Cloud Messaging). **CI builds both in the same run and publishes both**, in the stable releases, the betas and the development
builds (decided on 2026-12-16; up to `v0.2.0` only `foss` was published):

| Flavor | Build output | Artifact and development build | Release |
|---|---|---|---|
| `foss` | `app/build/outputs/apk/foss/release` | `tomi-android-release.apk` | `tomi-android-X.Y.Z.apk` (the name it always had) |
| `play` | `app/build/outputs/apk/play/release` | `tomi-android-play-release.apk` | `tomi-android-play-X.Y.Z.apk` |

They share the application id, the version and the signing key, so one installs over the other and the data stays. Both go through
the same APK check, checksum and attestation. Each has its own update manifest (`latest-android.json` for `foss`,
`latest-android-play.json` for `play`), so an installed copy is only ever offered the APK of its own flavor.

The Firebase project of the `play` build comes from repository values (variables `TOMI_FCM_PROJECT_ID`, `TOMI_FCM_APP_ID`,
`TOMI_FCM_SENDER_ID`, secret `TOMI_FCM_API_KEY`; all four or none). Without them it is the same app with FCM switched off: a build or
a dry run still works, but a release that builds Android is refused. The API key ends up in the published APK, as in every app that
uses Firebase: it must be restricted to the application id and the signing certificate in the Google Cloud console. Putting the
`play` build on the Play Store is a separate decision, not taken.

### What the workflow does

`.github/workflows/build-apps.yml` (manual run; input `android_variant`, default `release`):

| Situation | Artifact (workflow artifact `android-apk`) | Published to `android-dev-<run>`? |
|---|---|---|
| `release`, the four secrets below are set | `tomi-android-release.apk` and `tomi-android-play-release.apk`, signed with the release key | **Yes**, both, after the APK check |
| `release`, no secret (a fork, a contributor) | `tomi-android-release-UNSIGNED.apk` (and `tomi-android-play-...`), does not install | No |
| `release`, only some of the secrets | the run fails | No |
| `debug` | `tomi-android-debug-DEBUG-ONLY.apk` (and `tomi-android-play-...`), debuggable, debug-signed | No |

The `preview` Gradle variant (release code signed with the debug key, for judging speed on a developer's phone) is not built
by CI and must never be distributed.

The APK check, `.github/scripts/verify-android-apk.sh`, runs twice on a publishable APK: right after the build, and again in the
publish job on the file that is about to be uploaded. It fails the run if the APK is debuggable (`aapt2 dump badging` and the
manifest attribute), is not signed (`apksigner verify`), has more than one signer, is signed with an Android debug certificate,
or is signed by a certificate other than the expected one. The expected certificate is the repository variable
`ANDROID_RELEASE_CERT_SHA256` if set, otherwise the certificate of the keystore used for the build. It fails closed: a missing
tool or an output it cannot parse is a failure.

### Secrets and variables to configure

Repository secrets (Settings > Secrets and variables > Actions). Set **all four or none**:

| Name | Content |
|---|---|
| `ANDROID_RELEASE_KEYSTORE_B64` | the release keystore file, base64-encoded |
| `ANDROID_RELEASE_KEYSTORE_PASSWORD` | the keystore password |
| `ANDROID_RELEASE_KEY_ALIAS` | the key alias in the keystore |
| `ANDROID_RELEASE_KEY_PASSWORD` | the key password (the same as the keystore password for a PKCS12 keystore) |

Repository variable (public, not a secret), recommended: `ANDROID_RELEASE_CERT_SHA256`, the SHA-256 fingerprint of the release
certificate (see below). With it, a mistake or a tampered secret that signs with another key makes the run fail.

The old secret `ANDROID_DEBUG_KEYSTORE_B64` is no longer used; delete it.

### Creating the keystore (once, on a trusted machine, never in the repository)

```sh
keytool -genkeypair -v -storetype PKCS12 -keystore tomi-release.jks -alias tomi \
  -keyalg RSA -keysize 4096 -validity 10000 -dname "CN=Tomi release signing"
```

Choose one strong password; PKCS12 uses it for both the store and the key. Then:

```sh
# the secrets (GitHub CLI; secrets are stored encrypted by GitHub and cannot be read back)
base64 -w0 tomi-release.jks | gh secret set --env release ANDROID_RELEASE_KEYSTORE_B64      # PowerShell: [Convert]::ToBase64String([IO.File]::ReadAllBytes("tomi-release.jks"))
gh secret set --env release ANDROID_RELEASE_KEYSTORE_PASSWORD
gh secret set --env release ANDROID_RELEASE_KEY_ALIAS      # tomi
gh secret set --env release ANDROID_RELEASE_KEY_PASSWORD   # the same password

# the public fingerprint, to pin
keytool -list -v -keystore tomi-release.jks -alias tomi | grep 'SHA256:'
gh variable set ANDROID_RELEASE_CERT_SHA256   # paste the value, with or without colons
```

Keep **offline backups** of the keystore and its password in two separate places: if the key is lost, installed apps can never be
updated (Android refuses an update signed by another key), and users would have to uninstall and pair again. Never commit it
(`.gitignore` already excludes `*.jks` and `*.keystore`, hence the file name above). When the first release is published, also publish the
certificate fingerprint in the release notes so that users can compare it (see "Verifying a download" below).

Hardening, applied: the four secrets are **environment secrets** of a GitHub Environment named `release`, restricted to the `main`
branch and to release tags (`v*`, plus the former `android-v*` and `windows-v*`; see "GitHub settings this depends on"), and the `android` job of `build-apps.yml` uses `environment: release`
(so does `sign-windows`, for the SignPath token). A workflow file changed on another branch cannot read them: anyone who can push a
workflow to a branch of the repository could otherwise exfiltrate repository secrets. The consequence: a manual **Build apps** run
must be started from `main` (a run from another branch is refused at the Android job). Set the secrets with
`gh secret set NAME --env release`, not at repository level.

### Building a release by hand

The Gradle build reads `TOMI_RELEASE_KEYSTORE`, `TOMI_RELEASE_KEYSTORE_PASSWORD`, `TOMI_RELEASE_KEY_ALIAS` and
`TOMI_RELEASE_KEY_PASSWORD`, as environment variables or Gradle properties (`~/.gradle/gradle.properties` keeps them out of the
repository). Without `TOMI_RELEASE_KEYSTORE`, `assembleFossRelease` (or `assembleRelease`, which builds both flavors) produces an unsigned APK. `-PtomiApplicationId=...` (forks, see
[FORKING.md](FORKING.md)) works with all of this; a fork uses its own keystore, secrets and fingerprint.

## Integrity of published artifacts

Every artifact that `build-apps.yml` publishes (the Android APK, the Windows installer) comes with two things, and the relay
release assets (`release-relay.yml`) carry a checksum as well:

- a **SHA-256 checksum file**, `<asset>.sha256`, in `sha256sum` format. The publish job checks each file against its checksum
  again before uploading, so a corruption between the build job and the release is caught.
- a **build provenance attestation** (`actions/attest-build-provenance`, Sigstore, signed by GitHub): it states that this exact
  file (by digest) was produced by that workflow of this repository at that commit. It is created for public repositories only
  (attestations of private repositories need a paid GitHub plan); the step is skipped, with the build otherwise unchanged,
  while the repository is private. The Android APK is attested only when it is publishable (signed release build).

Limits to know about:

- A checksum next to a download protects against corruption, **not against a tampered release**: whoever can replace the file
  can replace its `.sha256` too. The attestation and, for Android, the signing certificate are the checks that count.
- Attestation says *where the file was built from*, not that the source is free of bugs or that nobody with write access
  changed the workflow. It is evidence for a user, not a substitute for reviewing the repository.
- Development builds (`android-dev-<run>`, `windows-dev-<run>`) are **never replaced**: GitHub's *immutable releases* setting is on
  for this repository, so once published a release cannot get, lose or change an asset, and its tag can never be reused, not even
  after the release is deleted. A moving "latest dev" pointer is therefore impossible; each run publishes a new pre-release
  whose notes state which commit and which workflow run produced it, with its own checksum and its own attestation. Only the
  pruning deletes anything, and only whole development releases (with their tag). No workflow uses `--clobber`; stable
  releases are created once from a `*-vX.Y.Z` tag, a published tag is never reused (rule 1), and a fix is a new version.
  Keep the *immutable releases* setting on: it is what makes a published file impossible to alter after the fact.
- In the Android job the signing secrets are in the environment of the Gradle step that builds and signs the APK, and that step
  also compiles the Rust dependencies. A compromised build-time dependency could therefore read them. What reduces this:
  dependency versions pinned by lockfiles and audited in CI (`security.yml`), actions pinned by commit SHA, and keeping the
  secrets in a protected Environment (see "Android release signing"). If a leak is suspected, treat the key as burned:
  generate a new one and say so in the release notes.

## Verifying a download

Windows installer (replace the repository if you use a fork, and X.Y.Z with the version of the release):

```sh
# 1. checksum (against corruption; the .sha256 file is downloaded from the same release)
sha256sum --check tomi-windows-X.Y.Z-setup.exe.sha256
#    PowerShell: (Get-FileHash .\tomi-windows-X.Y.Z-setup.exe -Algorithm SHA256).Hash.ToLower()  -> compare with the file content

# 2. build provenance (needs the GitHub CLI, gh >= 2.49; the repository must be public)
gh attestation verify tomi-windows-X.Y.Z-setup.exe --repo tomi-share/tomi
#    stricter: also require that the signer is this workflow
gh attestation verify tomi-windows-X.Y.Z-setup.exe --repo tomi-share/tomi \
  --signer-workflow tomi-share/tomi/.github/workflows/build-apps.yml
```

A successful `gh attestation verify` prints the workflow, the commit and the run that built the file; any failure means you
should not install it. The Windows installer is **not code-signed yet**, so SmartScreen will warn: verifying the attestation
is the way to know what you are about to run (see "Windows code signing" below).

Android APK (the same commands for `tomi-android-play-X.Y.Z.apk`):

```sh
sha256sum --check tomi-android-X.Y.Z.apk.sha256
gh attestation verify tomi-android-X.Y.Z.apk --repo tomi-share/tomi
# the signing certificate (Android build-tools) must be the project's one:
apksigner verify --print-certs tomi-android-X.Y.Z.apk      # compare "certificate SHA-256 digest" with the fingerprint below
```

Release certificate SHA-256 fingerprint (the same key signs every Android release, from `android-v0.1.0` on):

```
968d4b1fb3536f34b411f553242bb38162fd64f9fa5aeeb88b080ad2b46ed577
```

In the colon-separated form that `keytool` prints: `96:8D:4B:1F:B3:53:6F:34:B4:11:F5:53:24:2B:B3:81:62:FD:64:F9:FA:5A:EE:B8:8B:08:0A:D2:B4:6E:D5:77`.
The notes of every stable Android release carry it as well. Android refuses to update an app signed with another key, so a build
signed with a different certificate is not an update of this one: if the fingerprint of a download differs, do not install it.

Relay binaries: `sha256sum --check tomi-relay-<target>.sha256` as above.

## Windows code signing

The Windows installer is **not code-signed yet**, and nothing in the repository pretends otherwise: SmartScreen warns, which is
why verification (above) is documented. The project is applying for free code signing from the
[SignPath Foundation](https://signpath.org/); the public side of that is [`CODE_SIGNING_POLICY.md`](CODE_SIGNING_POLICY.md)
(roles, process, privacy), linked from the README and from the notes of every Windows release.

### How it works in the pipeline

Signing is **off by default and switched on by one repository variable**, `SIGNPATH_ORGANIZATION_ID`. Without it, the pipeline is
what it has always been: build, checksum, attestation, unsigned installer. With it (`build-apps.yml`, also used by
`release-apps.yml`):

1. the `windows` job builds the installer and uploads it, unsigned, as `tomi-windows-setup-unsigned.exe`;
2. the `sign-windows` job submits it to SignPath with the SignPath GitHub action (pinned by commit SHA). SignPath checks the origin
   (this repository, this commit, this run, GitHub-hosted runners) and **waits for an approver to approve the request by hand**
   (the job waits up to two hours);
3. the signed file is downloaded and must pass `Get-AuthenticodeSignature` with the status `Valid`, otherwise the job fails and
   nothing is published (it fails closed);
4. only then is the signed file checksummed, attested and uploaded as `windows-installer`, the artifact that the release
   takes. The checksum and the attestation are those of the signed file.

With signing on, `release-apps.yml` no longer needs `ALLOW_UNSIGNED_WINDOWS_RELEASE`, and the notes of the release carry the
attribution that SignPath requires.

### Turning it on (after the SignPath Foundation accepts the project)

Account and project configuration need a SignPath account and cannot be done from the repository.

1. **SignPath, organization:** add the predefined trusted build system *GitHub.com* and link it to the project. Installing the
   SignPath GitHub App is optional but recommended (it lets SignPath evaluate the audit log).
2. **SignPath, project** (its slug becomes `SIGNPATH_PROJECT_SLUG`): set the repository URL for origin verification to
   `https://github.com/tomi-share/tomi`, and create this artifact configuration. The artifact is one `.exe`, not a zip. The
   product name and version must be enforced for every build, which the SignPath Foundation requires:

   ```xml
   <artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
     <parameters>
       <parameter name="version" required="true" />
     </parameters>
     <pe-file product-name="Tomi" product-version="${version}">
       <authenticode-sign />
     </pe-file>
   </artifact-configuration>
   ```

   The workflow passes the `version` parameter from `apps/windows/src-tauri/tauri.conf.json`. A local build of version 0.1.0 has
   `ProductName` `Tomi`, `ProductVersion` `0.1.0` and `FileVersion` `0.1.0` (`CompanyName` is empty), which is what this
   configuration expects. Check it again after a change of the installer settings:
   `(Get-Item .\tomi-windows-setup.exe).VersionInfo | Format-List ProductName, ProductVersion, FileVersion`.
3. **SignPath, signing policy** (its slug becomes `SIGNPATH_SIGNING_POLICY_SLUG`): a release-signing policy where **each request is
   approved by hand** by the approver named in the code signing policy, with origin verification required.
4. **SignPath, CI user:** create a user with *submitter* permission on that policy and an API token for it.
5. **GitHub:** store the token, then the three variables (`SIGNPATH_ORGANIZATION_ID` last, it is the switch):

   ```sh
   gh secret set --env release SIGNPATH_API_TOKEN
   gh api -X POST repos/tomi-share/tomi/actions/variables -f name=SIGNPATH_PROJECT_SLUG -f value=<project slug>
   gh api -X POST repos/tomi-share/tomi/actions/variables -f name=SIGNPATH_SIGNING_POLICY_SLUG -f value=<policy slug>
   gh api -X POST repos/tomi-share/tomi/actions/variables -f name=SIGNPATH_ORGANIZATION_ID -f value=<organization id>
   ```

6. **Test:** run **Actions > Build apps** with only Windows ticked and *Publish* unticked, approve the request in SignPath, and
   check the artifact: the installer is signed (`Get-AuthenticodeSignature`, publisher *SignPath Foundation*).
7. **Then** update [`CODE_SIGNING_POLICY.md`](CODE_SIGNING_POLICY.md) (status and the attribution line, see the comment in that
   file) and the README, and cut a `vX.Y.Z` release.

Even with a certificate, SmartScreen reputation builds up with downloads: a signed installer can still show a warning at first.
If the SignPath route does not work out, the alternatives are Microsoft's Azure Trusted Signing (check current availability and
eligibility) or an EV/OV certificate, wired into the same job. The update channel below is independent of Authenticode: it works
with an unsigned installer too.

## Automatic updates

Installed copies of the Android app (both builds) and of the Windows app look for a newer release on GitHub, tell the person,
and install it **only when they confirm**. Nothing is ever installed silently. The source is the repository's "Latest" release
(rule 6), so the apps never see a development build, a relay release or a draft. What each app sees is one of the small files that
`release-apps.yml` attaches to every stable release:

| File | Read by | Content |
|---|---|---|
| `latest-windows.json` | the Windows app (`tauri-plugin-updater`) | Tauri's static format: `version`, `notes`, `pub_date`, and for `windows-x86_64` the `url` of `tomi-windows-X.Y.Z-setup.exe` and its `signature` |
| `latest-android.json`, `latest-android-play.json` | the Android app, `foss` and `play` build | for the APK of that build: `version_name`, `version_code`, `url` of the APK, `sha256`, `size`, `cert_sha256`, `notes_url` |
| `tomi-windows-X.Y.Z-setup.exe.sig` | (the content is inside `latest-windows.json`) | the minisign signature of the installer, kept as a file so that a later partial release can carry it with the installer |

The URLs the apps use are `https://github.com/tomi-share/tomi/releases/latest/download/latest-windows.json` and `.../latest-android.json` (`.../latest-android-play.json`).
They are written by `.github/scripts/update-manifests.sh` in the `publish` job. **A manifest describes a file, not the release**: a
partial release carries the other app's file over, so the version in a manifest is the version of its file (read from the file name,
and for Android from the APK itself), never the tag. An app updates only to a version higher than its own, so a carried file can
never make an app "update" to what it already runs, nor loop.

How each file is trusted:

- **Windows**: the installer is signed with a minisign key (Tauri's updater key) **after** Authenticode signing, on the exact file that
  is published (step "Sign the installer for the update channel": `tauri signer sign`; the key is only in the environment of that step,
  not in the one that installs the npm dependencies). The public key is in `apps/windows/src-tauri/tauri.conf.json`
  (`plugins.updater.pubkey`) and the app refuses a download that does not verify. A manifest alone cannot make the app run
  something: whoever could replace the manifest on GitHub still cannot sign.
- **Android**: the APK must match the `sha256` and `size` of the manifest, have a higher `versionCode`, the app's own package name and
  **the same signing certificate as the installed app** (and the manifest's `cert_sha256`). Android's installer enforces the
  signing certificate again. The installer screen is the system's.

`update-manifests.sh` refuses an APK that is not the build its name says (only `play` declares the Firebase messaging service): the two
have the same application id, version and signature, so the app could not notice a mix-up.

The manifests are attached to the draft with everything else, so, like every file, they are immutable once published. They are not
attested (they are derived from the files, and the checks above are what the apps rely on); the files they point to are.

### One-time setup (owner)

The key pair is generated on a trusted machine and never enters the repository: the private key and its password become secrets of
the `release` environment (`TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`), the **public** key is committed in
`apps/windows/src-tauri/tauri.conf.json` (`plugins.updater.pubkey`). The exact commands (which print neither the key nor its
password), how the trust works in an open-source repository, the offline backup and what to do if the key is lost or leaked are in
[updates.md](updates.md#keys-and-setup-maintainer-guide). The first stable release after the updater exists must **build Windows**
(a carried installer from before has no `.sig`), and its publish job stops with a clear error otherwise.

### What to know

- The private key is a release-signing key: leaking it would let its holder push an update to every installed Windows copy. That is
  why it lives in the `release` environment (main and `v*` tags only) and why only the final installer ever meets it.
- The apps contact **github.com** (and its download hosts) to check, which the relay-only model did not do before: the request carries
  an IP address and a generic User-Agent, no identifier and nothing about the space. The automatic check is **opt-in** in both apps: off until the person turns it on in the settings ("Check now" works either way). See [`threat-model.md`](threat-model.md).
- A fork that publishes its own builds sets its own manifest URL and key: [`FORKING.md`](FORKING.md).
- Android's `play` build has the updater too, which Google Play forbids (`REQUEST_INSTALL_PACKAGES`): a build meant for the Play Store
  must ship without it.
- Failure modes: a release run stops with "no update-channel signature" when it carries over a Windows installer that has no `.sig`;
  with "TAURI_SIGNING_PRIVATE_KEY is not set" when the secret is missing; the apps themselves stay quiet when GitHub is unreachable
  and retry at the next check.

## Not done yet

- [x] The Android release keystore exists and the `ANDROID_RELEASE_*` secrets and `ANDROID_RELEASE_CERT_SHA256` are configured
      (see "Android release signing"). The certificate fingerprint is published in "Verifying a download" and in the notes of
      `android-v0.1.0`. Keep the keystore and its password backed up: they cannot be recovered from GitHub.
- [ ] Code signing for the Windows installer (SmartScreen currently warns): the pipeline is ready and off by default; the SignPath
      Foundation application and its configuration are owner tasks ("Windows code signing"). Until then a `vX.Y.Z` release
      needs the repository variable `ALLOW_UNSIGNED_WINDOWS_RELEASE=true`, a conscious decision.
- [x] Workflow for `vX.Y.Z` tags, Android and Windows in one release (`release-apps.yml`): version checks, build, draft, attestation
      check, publish, generated notes with the protocol compatibility. Written without a CI run available: the first dry run
      (Actions > Release apps > Run workflow) is its first test.
- [ ] Remove the now useless `android-v*` and `windows-v*` tag rules of the `release` environment (the `v*` rule is in place).
- [ ] Dead tags `android-dev`, `windows-dev` (and `relay-latest`) remain from the rolling scheme: harmless, deletable, never reusable.
- [x] The `tomi` command is distributed with the Windows installer, not by a release of its own.
- [ ] Minimum compatible versions in the notes (rule 4): the notes state the protocol and relay API version and the relay version at
      release time; a stricter "minimum relay version" needs a decision on what counts as incompatible.
- [ ] Decide the first public versions (Android and Windows are at 0.1.0; the crates are at the workspace version in `Cargo.toml`).
- [ ] Optional: repository variable and secret checklist for a new fork: `TOMI_RELAY_URL` and `ANDROID_RELEASE_CERT_SHA256`
      (variables), the `ANDROID_RELEASE_*` secrets and `FORGE_DEPLOY_URL` (secret); documented in this file and in `docs/DEV.md`.
