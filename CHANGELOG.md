# Changelog

All notable changes are listed here, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

Tomi ships several products with their own tags and versions (see [`docs/RELEASES.md`](docs/RELEASES.md)); this file
tracks the project as a whole and names the products concerned. Protocol compatibility is carried by the `format`
version and the frozen vectors in `spec/vectors/`, not by application versions.

## [Unreleased]

### Changed
- The largest file of an item is 30 MB instead of 25 MB. Windows and Android follow the limit of the space (relay 0.9.0);
  iOS and macOS offer 30 MB. Files offered to a contact keep 25 MB.

## [relay 0.9.1] - 2027-01-02

Relay (`relay-v0.9.1`). Nothing to change for the apps.

### Fixed
- Relay: `tomi-relay admin file-limit` was missing from the command line of 0.9.0. The web panel was not affected.

## [relay 0.9.0] - 2027-01-02

Relay (`relay-v0.9.0`). A new relay alone changes nothing for older apps (they keep 25 MB).

### Added
- Relay: the largest file can be set for one space, from 1 to 100 MiB, in the web panel or with `tomi-relay admin file-limit`.

### Changed
- Relay: the default `max_blob_bytes` is 31,522,816 (a file of 30 MiB), up from 26,279,936. A value set in the configuration
  is kept.

## [0.5.0] - 2026-12-23

Android and Windows apps (`v0.5.0`); the iOS and macOS apps carry the same version number. No change to the core: the relay needs
no update.

### Changed
- Windows: in the item detail, "Delete…" moves from under the information to the toolbar at the top, in red, next to Pin and
  Archive (as in the other screens, where it is at the top). It still asks first.
- Windows: in the delete confirmations (item, file, image), "Cancel" and "Delete from this device" are black (the text colour)
  instead of the brand blue. "Delete everywhere" stays red.

## [0.4.1] - 2026-12-22

Android and Windows apps (`v0.4.1`); the iOS and macOS apps carry the same version number. The core changes below need no update of
the relay.

### Changed
- Windows: the buttons of the confirmation dialogs take the brand colour, like Android's. In "Delete this item?", "Cancel" and
  "Delete from this device" are no longer black and red: only "Delete everywhere", the irreversible choice, stays red.

### Fixed
- All apps (core): the automatic cleanup of old items (off by default) is stricter about when it may delete. It waits until the app
  has shown its notice and for 7 days after, keeps an item whenever it is in doubt (a pin may have arrived, a history is being
  resynchronised, a device clock moved), and a week dated with a clock that is ahead starts again once the clock is corrected.
  The new tables come with database schema 9.

## [0.4.0] - 2026-12-19

Android and Windows apps (`v0.4.0`); the iOS and macOS apps carry the same changes. The core changes below need no update of the
relay.

### Added
- All apps: history transfers can wait for a network that is not metered (mobile data, a hotspot, a capped or roaming connection).
  Off by default: turn on "Metered networks" (Android, iOS, macOS: the ⋮ menu of the feed; Windows: Settings). A transfer that waits
  says so, with "Continue on this connection" (a banner of the feed on the phones and the Mac, the transfer card of the Devices tab on
  Windows). Each app tells the core about the connection at start and at every change, also while the demo is on screen.
- All apps: while a pairing code is typed (joining a space, exchanging codes with a contact), a line says whether it looks right or what
  is wrong, and the words that fit the one being typed are offered. Nothing is blocked.
- All apps: a "Diagnostic report" to copy or share (Windows: save as a file), to give to whoever is helping. It holds only versions,
  counts, sizes and recent events as short codes: no content, title, file or device name, key or identifier. Android, iOS and macOS:
  the ⋮ menu of the feed; Windows: Settings. Not offered in the demo.

## [relay 0.8.0] - 2026-12-19

Relay (`relay-v0.8.0`). Nothing to change for the apps: both additions stay unused until they are asked for.

### Added
- Relay: optional Prometheus metrics, served on a listener of their own (`metrics_bind`, `TOMI_RELAY_METRICS_BIND`, absent by
  default). The API listener never has the `/metrics` route. Totals of the whole relay only: no label names a space, a device, an
  address or a URL. `apps/relay/README.md`.
- Relay: `POST /v1/space/adopt`, with an installation token of this relay, so that a space can move here from another relay without
  pairing its devices again. No app offers the move yet. `docs/relay-migration.md`.

## [0.3.2] - 2026-12-18

Android and Windows apps (`v0.3.2`). The core changes below need no update of the relay.

### Added
- Windows: `tomi send --title "…"` gives a title to what the command sends (one line, 300 characters at most). On a hidden item
  the title is hidden like the rest. An app that does not know the option refuses the send and asks for an update.
- Apps (core): a free-space guard. Below 100 MiB of free disk, attachment downloads, decrypted copies and history transfers wait
  and resume once there is room again; sync, revocation, key rotation and removals are never held back. Partial downloads and
  leftover export or import folders are cleaned up at start and in the periodic maintenance.

### Changed
- Android: a tap on the notification of a text opens it instead of copying it, which was not obvious. Every text (short, long or
  rich) offers the buttons Copy and Share, and the "View" button, which only duplicated the tap, is gone.

### Security
- Apps (core): the diagnostics no longer keep anything that identifies an item (an item that was too old stored its id); rows
  written by earlier versions are rewritten at the next start.

## [0.3.1] - 2026-12-17

Android and Windows apps (`v0.3.1`). The Android app only changes its version number.

### Fixed
- Windows: the text of hidden content that is shown can be selected, to take the user name or the password out of a note.
  Ctrl+C copies the selection with the same protection as "Copy": kept out of the clipboard history and the cloud clipboard,
  and wiped after 30 s.

## [0.3.0] - 2026-12-17

Android and Windows apps (`v0.3.0`). The core changes below need no update of the relay, except where said.

### Added
- Windows: the `tomi` command now comes with the app and is updated with it. Still off by default: turn on Settings > Command
  line, open a new terminal, and `tomi` is there. The option adds the folder of the command to the PATH of your user and takes it away
  when you turn it off or uninstall Tomi. `tomi version` now gives the version of the app.
- Android, iOS, macOS: the name of the device can be changed before it joins a space, as it already could when creating one and on
  Windows. The app used to send the name of the phone without asking.
- Apps (core): the space key is now replaced about every 30 days, not only when a device leaves or is removed, so one stolen key opens
  about a month of items instead of all of them. Automatic and silent, done by one device; the count starts when the app is updated.
  `spec/api-v1.md` §7.6.1.
- Apps (core) and relay: the devices repair a relay restored from a backup older than the last change of key. Before, it refused
  everything they sent until the space was reset. The devices removed since the backup are removed again; a device paired since the backup
  must be paired again (this case needs the update of the relay too). `spec/api-v1.md` §7.5.1.
- All apps: hidden content (a password, an identity document) can be sent to a contact, from the send screen or from the menu of an item
  (on Android, also from the options of a share). It asks to confirm with the name of the contact, then for the fingerprint, the face, the
  screen lock, the password of the Mac or Windows Hello, every time, and it arrives hidden. The contact needs this version too: until then
  they are greyed out for hidden content, and nothing is ever sent unhidden instead. Before accepting, they only see that the content is
  hidden, how many files there are and their size. `spec/contacts-v1.md` §7.6.

### Changed
- Windows: a file or an image pasted from a copy its program marked as sensitive ticks and locks "Hide content", as a text already did.
- All apps: wherever a device is named (create, join, rename), the screen says that the administrator of the relay sees the name too.
- All apps (core): the relay no longer learns the exact size of a file shared between your devices, only a range of a few percent.
  Random bytes follow the encrypted file (about 1 % more data on average, 4 KiB at least), also in a history transfer. Apps already
  installed open these files. Files sent to a contact keep their exact size. `spec/format-v1.md` §6.7.

### Fixed
- Contacts (core, Android, iOS, macOS, Windows): the call that sends a new draft to a contact now says whether its content is hidden, and
  the core refuses it when it is. Until now only the apps refused it. An item of the space was already refused by the core.
  `spec/contacts-v1.md` §7.1.
- Windows: the copy made by "Open" on a hidden file, and a hidden file or image copied from Tomi then pasted in the composer, can no
  longer be sent to a contact. A copy saved in another folder is an ordinary file and is not recognised.

## [relay 0.7.0] - 2026-12-17

Relay (`relay-v0.7.0`). It also takes part in the repair of a relay restored from an older backup, listed under 0.3.0 above: pairing again
a device paired since that backup needs this version.

### Removed
- Relay: `POST /v1/items/{item_id}/read`, which recorded in clear which device read which item. Since 0.2.0 the apps share the read
  state encrypted. **An app older than 0.2.0 keeps working, but what it reads is no longer reported to the relay.**
  `spec/api-v1.md` §4.8.

## [0.2.2] - 2026-12-16

Android and Windows apps (`v0.2.2`). The Windows app only changes its version number.

### Fixed
- Android: something shared to Tomi, an image in particular, could stay on the phone until the app was opened. The send now runs
  as an expedited job as soon as the share screen is gone, and closing that screen while the files are being prepared no longer
  leaves the item queued with nothing to send it.

## [relay 0.6.0] - 2026-12-16

Relay (`relay-v0.6.0`), out of beta after `0.6.0-beta.1` to `0.6.0-beta.16`. Contacts, the install page and the other relay changes
of the beta are listed under 0.2.0 below.

### Fixed
- Relay: an item sent just after a phone left Tomi, or lost its network, could arrive without any notification. The relay
  still counted the phone's connection as open, wrote the doorbell to it and asked for no push. It now checks that the phone
  received each doorbell and sends the push otherwise (after 10 s, or when the connection ends). Needs an update of the relay,
  not of the apps. `spec/api-v1.md` §5.3, §6.3.

## [0.2.1] - 2026-12-16

Android and Windows apps (`v0.2.1`). The Windows app only changes its version number.

### Added
- Releases: every app release now holds two Android APKs. `tomi-android-X.Y.Z.apk` (`foss`, UnifiedPush, no Google services library) is
  the one published until now; `tomi-android-play-X.Y.Z.apk` (`play`) adds notifications through Google (Firebase Cloud Messaging),
  with no other app to install. Same application id and signing key: one installs over the other.
  [`docs/RELEASES.md`](docs/RELEASES.md), [`docs/push-android.md`](docs/push-android.md).
- Android: the `play` build can update itself from GitHub Releases like the `foss` one (opt-in, confirmed each time), with a manifest of
  its own (`latest-android-play.json`): a copy is only ever offered the APK of its own build. [`docs/updates.md`](docs/updates.md).

## [0.2.0] - 2026-12-14

Android and Windows apps (`v0.2.0`, after `0.2.0-beta.1` to `0.2.0-beta.7`). The relay and core changes below are the ones these
apps were built with; the relay itself is still in beta (`relay-v0.6.0-beta.16`).

### Added
- Contacts (Android, iOS, macOS, Windows, relay, core): send files directly to another person's space on the same relay.
  A contact is added in person or on a live call, every transfer is accepted or refused by the recipient and re-imported
  as a new item of their own space, and the notification carries no name, size or count. **Off by default on the relay**
  (`contacts_enabled = false`, which needs `max_space_bytes`): nothing changes for an existing deployment until the
  operator turns it on. `spec/contacts-v1.md`, `spec/api-v1.md` §4.15, `docs/contacts-direct-sharing.md`.
- Relay: contacts can be switched on and off from the web panel (Settings, "Contacts"), without a restart; the setting wins
  over `contacts_enabled` and the panel can go back to it. They still need a default quota of a space, which the same page
  sets: the panel refuses to turn contacts on without one, and to remove it while they are on. `GET`/`POST api/contacts`,
  `apps/relay/README.md`.
- Windows and Android (`foss` build): automatic updates from GitHub Releases, **opt-in** (off by default, with a one-time
  "Keep Tomi up to date?" banner and a switch in the settings; "Check now" always works). Notify, then confirm: nothing is
  installed without a click. Windows verifies a minisign signature of the installer; Android checks the size, the SHA-256, the
  package name, a higher `versionCode` and the same signing certificate, then hands the APK to the system installer. The `play`
  build has no updater. This contacts github.com (IP address and a generic User-Agent, nothing about the space)
  ([`docs/updates.md`](docs/updates.md), [`docs/threat-model.md`](docs/threat-model.md)).
- Releases: the apps can ship as a beta (`vX.Y.Z-beta.N`, starting with `0.2.0-beta.1`). A beta is the repository's "Latest"
  like a stable release, and the Windows updater now follows the semver order (beta to beta, then to the final release)
  instead of refusing every suffixed version ([`docs/RELEASES.md`](docs/RELEASES.md), "A beta release").
- Relay: a built-in install page at `/l/` when the operator provides none, in the 15 languages of the apps.
- CI: the release publishes `latest-windows.json` and `latest-android.json` (they describe files, not the release) and signs the
  Windows installer for the update channel ([`docs/RELEASES.md`](docs/RELEASES.md)).
- Windows: a `tomi` command line (`tomi send [--secret] [-t text | -] [files]`, `tomi status`, `tomi version`) that talks to the
  installed app through a named pipe reserved to the current user. **Opt-in** (setting "Command line", off by default) and
  **write-only**: it can send into the space, never read from it. Not shipped with the installer yet
  (`cargo build -p tomi-cli --release`).
- Community files for the public repository: `SECURITY.md`, `CODE_OF_CONDUCT.md`, `TRADEMARKS.md`, issue and pull
  request templates, `CODEOWNERS`, Dependabot configuration and a dependency audit workflow (`cargo-deny`, `npm audit`).
- `docs/FORKING.md`: where the identity of each platform lives, for forks that distribute their own build.
- Android: the application id can be overridden with `-PtomiApplicationId=...` (default unchanged: `eu.shaffe.tomi`).
- Core: unified core, with a demo mode that is entered and left from the real core (Android, Windows, iOS).
- Windows, iOS: delete a single attachment, on this device only or everywhere.
- CI: stable releases of the Android app and the Windows installer from `vX.Y.Z` tags, one release with both
  (`release-apps.yml`): the tag must match the version files (and `versionCode` must grow), the commit must be on `main`,
  every file is checked and attested before the release is published, and the notes state the protocol compatibility
  ([`docs/RELEASES.md`](docs/RELEASES.md)). Android and Windows share one version number and one release, which is the
  repository's "Latest". A manual run can build only one app: the other file is carried over, unchanged, from the previous release.

- Relay: UnifiedPush wake-ups for Android (`unifiedpush = true`, off by default; `PUT /v1/me/push` accepts `provider = "unifiedpush"`
  with the distributor's endpoint URL). The relay POSTs a constant message to a URL its devices supply, so the endpoint
  is checked (https, public host name only, public addresses only, no redirect, answer ignored): `spec/api-v1.md` §6.5.
- Relay: the push health is kept per service (`fcm`, `apns`, `unifiedpush`): one broken service no longer makes the
  others look broken. The state recorded by the previous version is not carried over: after the upgrade each service
  reads `unknown` until its first send. `admin status` prints `push:` (was `fcm:`); the `fcm` key of `--json` is kept.

- Android: push wake-ups while the app is closed, through UnifiedPush (a distributor such as ntfy; no Google service) or, in the
  `play` build only, Firebase Cloud Messaging. One service at a time, UnifiedPush first. The wake-up has constant content: the app
  syncs and shows its own notifications, never anything of a hidden item. A Notifications screen holds the switch and says which
  service is in use and what it learns. Two build flavors, `foss` (published, no Google services library) and `play`
  ([`docs/push-android.md`](docs/push-android.md)).

- Android: a phone with nothing to wake it through (no UnifiedPush distributor, and no Google service) gets, once, a dismissible
  banner at the top of the feed that says what to install and opens the Notifications screen, which now also links to the list of
  distributors. Shown only in a real space with the switch on; "Later" is remembered.

- Relay, core, Android: the relay announces the push services that can really send in its `features` (`push_unifiedpush`, `push_fcm`,
  `push_apns`; `push_listed` says the list is complete), and the Android app registers nothing, and shows neither the Notifications
  screen nor the hint, when the relay does not send through any service of its build. A relay that does not announce them is used as
  before (`spec/api-v1.md` §4.2 and §4.5).

- Relay: UnifiedPush can be switched on and off from the web panel (Settings, "Notifications push"), without a restart; what the panel
  sets is kept across restarts and wins over `unifiedpush` of the configuration, and the panel can go back to it. The next `hello`
  announces the change in `features`, and the endpoints registered while it was off are kept. Session only, journalled and audited.
  FCM and APNs stay in the configuration (they need a key file). `GET`/`POST api/push`, `apps/relay/README.md`.

### Changed
- Android: new motion between screens. A screen opened from the feed, the send screen included, slides in over the whole width as
  in the system settings, and the back gesture shows the screen below while the finger moves, on Android 14 and 15 too. The send
  screen has a back arrow instead of a cross, as on iOS (its draft was already kept when it is left).
- Contacts (all apps, core, relay): a transfer to a contact can carry a title, a text and a link, with or without files, like an
  item sent to one's own devices; the recipient reads them on the request and gets an ordinary item. Devices and relays of an
  older version keep receiving files (`FLAG_OFFER_MESSAGE`, relay feature `contact_messages`; `spec/contacts-v1.md` §3.1, §6).
  The message is written as the title, the text and the link of an item (`text` is the item's `{plain, markdown,
  source_format}`, without HTML), so an item sent to a contact arrives with the same text; the shape of 0.2.0-beta.2
  (`text{body, format}`) is no longer read. It travels as a blob of its own, up to 1 MiB like an item, instead of in the
  manifest: the former 512 / 10 240 / 2 048-byte limits are gone, and the relay serves that blob to the recipient's devices
  before any claim so that the request shows it (`message_blob_id`, up to 33 blobs per offer).
- Contacts: a contact's devices are trusted without a confirmation, and the apps no longer show them (owner decision of
  2026-12-09, `spec/contacts-v1.md` §3.4); a device keeps its own entry in its contacts' lists current by itself.
- Contacts: an image accepted from a contact gets a thumbnail made by the accepting device; a sent transfer opens a detail.
- CI: each Android run builds two APKs, `foss` (published, as before) and `play` (workflow artifact `tomi-android-play-release.apk`, never
  published).
- Android: `testDebugUnitTest` and `lintDebug` now cover both flavors (aggregate tasks); `installDebug` is `installFossDebug`.
- CI: development builds are immutable pre-releases, one per run (`android-dev-<run>`, `windows-dev-<run>`, the last three kept),
  instead of the rolling `android-dev` / `windows-dev` that the repository's immutable releases refused to update.
- CI: the relay releases are created with `--latest=false`; "Latest" is reserved for the app release.
- iOS: long texts get bounded previews; String Catalog and generated design tokens cleaned up.
- iOS: a card swipes to the right to be pinned (a pinned card, to be unpinned), with the two stages, the tick and the "Undo"
  banner of the swipe to archive, as on Android. On the Mac, pin and unpin are accessibility actions of the card.

### Security
- Core: the epoch-ordering rule no longer relies on relay-chosen positions; a sync page without progress ends the loop; SQLite `secure_delete` and WAL truncation; tombstones kept 90 days and items older than that refused as suspect; space keys erased on a verified signed self-revocation; persisted `rotation_stalled` flag and relay-revocation notices, shown by the three apps (a calm banner while a key rotation keeps failing, and a one-time notice for a device the relay alone removed); relay-announced removals are validated (known verified device, `admin` or `self` only, bounded name and list), and a rotation blocked by a device the relay dropped while this one was away now completes.
- Core: the device that posts a key rotation no longer trusts the position the relay answers for it: it judges the items of the old epoch against the sync cursor it had just before the post.
- Core: the `max_ttl` that a relay announces no longer sets retention windows (tombstones, item age, old keys) beyond one year; a device the space lists as a member stays verified whatever certificate the relay sends along; a revoked device is never put back among the members by a record the relay serves.
- Android, iOS, Windows: the notice of a device removed by the relay alone is taken from the core only while a screen can show it (Android: while the feed is started; iOS: in the foreground; Mac: while the popover or window is open; Windows: when a visible window asks), so a background sync can no longer take it and lose it with the process.
- Android, iOS, Windows: the "new device" alert is raised only for a device whose certificate the space accepted, so a relay cannot make up an alert by listing a device nobody added, and a known device the relay makes look unverified for a moment is not announced again; the device name is bounded in the Android alert like on the other two; Android and iOS show "not verified" next to such a device in the list, as Windows does.
- Windows: a session lock, disconnect or sleep now masks at once the secrets a window had revealed or typed, instead of leaving them on screen until their 15 s end.
- iOS, macOS: the notification of an "after first read" item that is not hidden (another client can send one) says nothing of
  its content and has no button, like the one of a hidden item, and its tap opens the card instead of copying or opening the
  content, which would have deleted it everywhere unseen. A hidden item that holds only files opens its card too.
- iOS, macOS: a `tomi-share://send` link opened from a web page no longer replaces a draft in progress (a secret included): the
  link is added to it and the screen says so, as on Android.
- iOS, macOS: the share inbox is sealed to a key only the app holds (X25519 and ChaCha20-Poly1305, manifest and files, secrets included): nothing waits there in plaintext any more; a share left by an older build is still sent.
- Relay: every `X-Forwarded-For` line is read.
- Android: fresh authentication before adding a device; the screen lock accepted for destructive actions; authentication window closed in the background; guaranteed purge of the decrypted attachment cache; alert when a device joins.
- iOS: share inbox excluded from backups and dropped after 7 days; fresh authentication before adding a device; alert when a device joins; network loads blocked in the HTML web view.
- Windows: authentication window closed on session lock and sleep; fresh Hello before adding a device; a secret left on the clipboard by a crash is emptied at start; longer list of file types never launched; toast when a device joins.
- CI: only non-debuggable, signed Android release APKs are published; checksums and build provenance for published apps.

### Fixed
- Android: a Markdown view whose rendering never lands is recreated.
- iOS, macOS: "Undo" of a send really holds the item for its 3 s. The item was already in the outbox, so a sync that ran during
  the window (the live channel, a wake, another send) sent it and "Undo" came too late; the core now keeps it until the window
  is over (`enqueue_held`), as on Android.
- Core: `expect()` is allowed in the demo mock helper so that `clippy --features demo` passes.

## [0.5.2] - 2026-11-18

Relay and core (`relay-v0.5.2`, Cargo workspace version 0.5.2).

### Changed
- CI: a missing default relay is reported as a notice, not a warning.

## Before 0.5.2

First public state of the repository: the Rust core (protocol, crypto, format, runtime), the blind relay with
multi-space support, the Android, Windows and iOS clients on the real core, the specification and its frozen test
vectors (`spec/vectors/v1`, `spec/vectors/pairing-v1`), and the deployment material in `infra/`.
