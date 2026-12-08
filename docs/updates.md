# Updates

How an installed Tomi learns that a newer version exists, and how it gets it. This page is the contract between the
release workflow (`release-apps.yml`, [RELEASES.md](RELEASES.md#automatic-updates)) and the apps, for **Windows** and for **Android**
(`foss` build). The release side (how the manifests and the signature are produced) is in RELEASES.md.

Decisions (owner):

- **Source: GitHub Releases.** The apps read the release marked "Latest" (the stable `vX.Y.Z` release, never a relay
  release or a development build). No relay is involved: a relay stays blind and needs no copy of any installer.
- **Notify, then confirm. Never silent.** A new version is looked for, downloaded and verified in the background; it is
  installed only when the person presses "Install and restart".
- The check **contacts github.com** (and the download host GitHub redirects to). That is a new network peer for the app,
  which otherwise only talks to its relay; it is recorded in [threat-model.md](threat-model.md) and the person can turn the
  automatic check off.

## Windows

### What the person sees

- Settings > Updates: "Check for updates automatically" (**off by default**: opt-in, since it contacts GitHub), the state of the last check, "Check now", and
  "Install and restart" once a version is ready.
- A calm banner in the popover and the full window when a version is ready: "Tomi X.Y.Z is ready. [Later] [Install and
  restart]". "Later" hides it until the next start (the settings keep the button).
- **A one-time suggestion**, since the automatic check is off by default: a calm banner "Keep Tomi up to date?" ("Tomi can look
  for a new version about once a day. This contacts GitHub, which sees your IP address and nothing about your space. Nothing is
  ever installed without your click." [Not now] [Turn on]). Rust decides when to show it (`updater.rs::should_prompt`): the
  build has an update key, this PC is in a real space that works (paired, active, not the demo), the welcome is over, the
  automatic check is off, the suggestion was not answered yet, and no update banner is up. "Turn on" sets the automatic check on
  and looks at once; "Not now" leaves it off. Either answer is remembered (`update_prompt_answered`) and the suggestion never
  comes back by itself; so does a choice made with the checkbox in the settings. The Settings group stays whatever the answer.
- Nothing else: no toast, no dialog, no error for a failed check (the next one retries).
- A build without an update key (a fork, a development checkout) shows "Updates are not available in this build" and never
  touches the network.

### What the app does (`apps/windows/src-tauri/src/updater.rs`)

1. 45 s after start, then about once a day while the setting is on (debug builds never check by themselves), or on "Check
   now": `GET` the manifest below. The request carries no identifier of the person or the PC.
2. A version is an update only if it is **strictly newer** than the running one **and a final release** (no pre-release
   suffix). Same rule as `Cargo.toml`/`tauri.conf.json` versions, compared as semver.
3. The installer is downloaded **in memory** and its **minisign signature is verified** against the public key compiled into
   `tauri.conf.json` (`plugins.updater.pubkey`). A file that does not verify is dropped; nothing is written to disk before.
4. On "Install and restart" (refused while a send is in flight, so it is never cut): the signature is checked again, the app
   does what a quit does (`lib.rs::shutdown`: wipes a copied secret from the clipboard, erases the decrypted copies of
   attachments and the staged files, stops the core), the installer starts and the app exits. The NSIS installer runs in
   passive mode, **per user (no administrator, no UAC)**, replaces the files and starts the new version with the same
   arguments (autostart keeps its `--autostart`).
5. If the installer cannot be launched after the core was shut down, the app restarts itself rather than stay half closed.

The webview cannot do any of this by itself: the updater plugin has **no permission** in `capabilities/default.json`; the
page reads a state, listens to `update-changed` and sends four commands (`update_check_now`, `update_install`,
`update_dismiss`, `set_update_check`). The CSP is unchanged.

An update is an ordinary reinstall over the same folder: the data (`%LOCALAPPDATA%`), the pairing, the autostart entry and
the `tomi-share://` registration stay; the "Send to" shortcut is kept (`installer-hooks.nsh`, `$UpdateMode`) and rewritten by
the app when the executable file changed (`sendto.rs`).

### The manifest (`latest-windows.json`)

Published by CI as an asset of every stable release; read at
`https://github.com/tomi-share/tomi/releases/latest/download/latest-windows.json` (Tauri's static format):

```json
{
  "version": "0.2.0",
  "notes": "https://github.com/tomi-share/tomi/releases/tag/v0.2.0",
  "pub_date": "2026-12-05T10:00:00Z",
  "platforms": {
    "windows-x86_64": {
      "signature": "<content of tomi-windows-0.2.0-setup.exe.sig>",
      "url": "https://github.com/tomi-share/tomi/releases/download/v0.2.0/tomi-windows-0.2.0-setup.exe"
    }
  }
}
```

- `version` is the version of the **installer file**, which is not always the version of the release: a partial release
  (RELEASES.md, "A partial release") carries the previous installer over unchanged. The manifest of that release then names
  the carried file and its own version, so a PC already on that version sees no update and never loops.
- `signature` is the minisign signature of **the exact file that is published** (after Authenticode signing, if any: sign
  last). A carried installer carries its `.sig` with it (publish `tomi-windows-X.Y.Z-setup.exe.sig` next to the installer
  and next to its `.sha256`).
- The manifest is part of the release, so it is immutable like every other asset; "Latest" always has an installer.

### Keys (owner steps)

One minisign key pair signs the installers:

```sh
npx tauri signer generate -w tomi-updater.key        # asks for a password; prints the public key
```

1. Put the **public key** (the base64 text it prints, or the content of `tomi-updater.key.pub`) in
   `apps/windows/src-tauri/tauri.conf.json`, `plugins.updater.pubkey`, replacing `TOMI-UPDATER-PUBKEY-NOT-CONFIGURED`. While
   the placeholder is there the app reports "updates not available" and makes no request. A unit test checks that the value
   is the placeholder or a well-formed minisign public key.
2. Store the **private key** and its password as secrets of the `release` environment (`TAURI_SIGNING_PRIVATE_KEY`,
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`); never commit it. Keep two offline backups: **a lost key means no installed copy can
   be updated any more** (users reinstall by hand), exactly like the Android key.
3. CI signs the final installer with `tauri signer sign <installer>` (it writes `<installer>.sig`) as the last step before the
   checksum and attestation, and builds `latest-windows.json` from it.

The key is independent of Authenticode code signing: updates are verified by the minisign key even while the installer is
unsigned.

### Forks

A fork changes, in `tauri.conf.json`, the `plugins.updater` endpoint (its own repository) and public key, or leaves the
placeholder to ship without updates. It must never reuse the official key ([FORKING.md](FORKING.md)).

### What is not covered

- The signature does not stop a rollback to an older genuine release by someone who controls the endpoint (the version in
  the manifest is not signed, only the installer is). The app refuses anything not newer than the running version, which
  covers a stale manifest; `requireSignedVersion` can be enabled once the signing step records the version in the signature.
- A compromise of the CI environment that holds the private key is a compromise of every installed copy (see RELEASES.md,
  "Integrity of published artifacts").
- 32-bit and ARM64 Windows are not built; the manifest only has `windows-x86_64`.

## Android (`foss` build only)

Code: `apps/android/app/src/foss/` and `app/src/main/java/eu/shaffe/tomi/update/` (the `play` build has a no-op stub: no updater and no
`REQUEST_INSTALL_PACKAGES`, which Google Play forbids).

- **When:** when the app comes to the foreground, at most once per 24 h (1 h after a failure), and on "Check now"; setting "Check for
  updates automatically" **off by default** (opt-in, since it contacts GitHub; "Check now" works either way). The feed asks **once**
  ("Keep Tomi up to date?": "Turn on" switches it on and looks right away, "Not now" leaves it off; `updateOptInAnswered`, never reset,
  so it does not come back; the Updates screen stays in the menu). Not shown in the demo, nor where there is no updater, nor while an update banner is up. No background job, no notification: a banner on top of the feed and a "Updates" screen in the
  overflow menu.
- **Manifest** `latest-android.json`, read at `https://github.com/tomi-share/tomi/releases/latest/download/latest-android.json`
  (`BuildConfig.UPDATE_MANIFEST_URL`; empty, hence off, for the `play` flavor and for any application id other than the official one
  unless `-PtomiUpdateManifestUrl` is given): `version_name`, `version_code`, `url`, `sha256`, `size`, `cert_sha256`, `notes_url`.
  As on Windows these describe the **APK file**, which may be carried over by a partial release.
- **Trust:** HTTPS only (redirects included); size and SHA-256 equal the manifest; package name is ours; `version_code` strictly higher
  than the installed one; the signing certificate of the downloaded APK equals the one of the installed app (and `cert_sha256` when
  present). The person taps Install; without the "install unknown apps" permission the banner opens that settings page first.
  `PackageInstaller` runs with `USER_ACTION_REQUIRED`: the confirmation is the system's, never skipped. Android refuses a different
  signer again by itself. The downloaded file is deleted after use or failure.
- **No manifest authority:** a hostile manifest can only point to an APK signed with the installed app's key, so it cannot install anything
  foreign; rollback is stopped by `version_code`.
