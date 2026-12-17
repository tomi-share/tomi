# Tomi threat model

What Tomi protects against, and what it does **not**. This page is written for people who want to decide whether to trust
Tomi with their data, and for reviewers. It is based on the specification (`spec/`), the code and `AGENTS.md`. The whole page
was checked against the code as of 2026-11-19, after the security-audit fixes were merged (they are listed under "Fixed since
the review" below); sections added or changed later were written with their feature, and the page has not been checked as a
whole since. On 2026-12-16 only these points were checked again, by reading the code and not on a device: contacts are off by
default on the relay, a contact's new devices are trusted without a confirmation, an offer is signed and verified, a hidden item
was not sent to a contact (changed on 2026-12-17: it can be, on purpose, see "Contacts (devices)"), and the apps no longer send read
receipts; the signature of the published Android APK (`v0.2.1`, `foss`) was checked on the file. Where a protection has only been unit-tested and not tried on a device, the text says so. When
this page and the code disagree, that is a bug in one of them: please report it (see [`SECURITY.md`](../SECURITY.md)).

Tomi is first of all end-to-end encrypted sharing between the devices of **one person** (text, links, files, secrets). A
**blind** relay stores and forwards opaque, encrypted envelopes. There is one *space* per person, one symmetric **space key**
shared by all the devices of that space, no accounts, and no recipients or per-device permissions inside a space.

Sending to **another person** (a *contact*) is an option. It exists only on a relay whose operator turned it on (it is off by
default), and only between two people who added each other, in person or on a live call. A contact has a space of their own and
never receives your space key: they get only what you choose to send them, and they accept or refuse it. This adds people and
metadata to what you have to trust: see "Contacts (relay side)" and "Contacts (devices)" below.

Normative details live in [`spec/format-v1.md`](../spec/format-v1.md) (§1 threat model, §8 trust and rotation, §12 known
limits), [`spec/api-v1.md`](../spec/api-v1.md) (§1.2 what the relay knows, §1.3 transport threat model),
[`spec/pairing-v1.md`](../spec/pairing-v1.md) (§2) and [`spec/contacts-v1.md`](../spec/contacts-v1.md) (§9). Per-platform
behavior is tracked in [`FEATURES.md`](FEATURES.md).

## Summary

| Adversary | Protected? | Short version |
|---|---|---|
| Network attacker | Yes | TLS, and everything is end-to-end encrypted on top of it. They see the relay's address and traffic volume and timing. |
| Relay compromised or malicious (its operator, a hacked server, a stolen backup) | Content: **yes**. Metadata: **no**. Availability: **no** | It cannot read or forge content. It sees who talks when and how much (with contacts, also which space sends to which), and it can delay, drop or replay. |
| Google (FCM), only in the `play` build of the Android app | Yes | Receives an empty wake-up with constant content. It learns the time and the device. See "Push services: what each one learns". |
| A UnifiedPush distributor (ntfy or another), by the person's choice | Yes | Receives the same empty wake-up. It learns the time, and the address it gave the device. See "Push services: what each one learns". |
| Lost phone or PC, **locked** | Mostly the OS's job | Tomi relies on the platform's lock and key storage. Revoke the device from another one. |
| Lost phone or PC, **unlocked** (or someone with a few minutes at it) | **Partly** | Non-secret items are readable. Hidden secrets are behind a local authentication that is a gate in the app, not a cryptographic barrier. Revoking, adding a device and deleting the space need a fresh authentication. |
| Device you revoked | The **future** only | It cannot reach the relay or read items sent after the rotation. It keeps the content it already opened; it erases its space keys when it sees the signed rotation. |
| A contact, or whoever controls one of their devices (only if you use contacts) | Your space: **yes**. What you send to that contact: **no** | They can only make a request: nothing enters your space until you accept it. Once they accept, what you sent is theirs: you cannot delete it or make it expire. Their devices, new ones included, are trusted **without asking or telling you**, so whoever controls one receives everything you send to that contact from then on. See "Contacts (devices)". |
| Malware running as you on a device | **No** | Out of scope. It can read what the app can read. |
| Someone who steals a copy of the space key (or a device with it) later | **No retroactively** | There is no forward secrecy: old copies of items at that epoch are readable. |
| A malicious item (HTML, Markdown, link, file) | Yes, by sandboxing | Rendering has no script and no network access. Nothing executes without a user action. |
| Tampered download of the app | Partly | Checksums and build provenance exist for the Windows installer and the Android APKs. The APKs are signed with the project's release key; the installer is not code-signed. See [`RELEASES.md`](RELEASES.md). |

## What is in the design

- **Cryptography.** XChaCha20-Poly1305 for content, HKDF-SHA256 for derivation, Ed25519 (strict verification) for signed
  statements, X25519 for sealing keys, CPace on ristretto255 for pairing. All are standard primitives from maintained
  libraries; Tomi writes none of them. Every label is domain-separated and every ciphertext is bound to its context
  (`item_id`, `key_epoch`) by its authenticated data. The core forbids `unsafe` code and zeroizes key material. The
  vectors in `spec/vectors/` are frozen and checked by tests.
- **One implementation.** All clients use the same Rust core. The relay depends on the core without its runtime features
  and holds no key.
- **What is encrypted.** The type of an item, its title, text, URL, file names and types, thumbnails and the *secret* flag
  are inside the ciphertext. The title of a hidden secret is encrypted like its content and is not searchable.

## The relay

### What a compromised or malicious relay cannot do

- Read content, titles, file names, the secret flag, which items are pinned or archived. It holds no key.
- Forge or alter an item: an envelope is authenticated, and its authenticated data binds the item identifier and the key
  epoch, so envelopes cannot be swapped between items or epochs.
- Add a device of its own to your space. A device enters the trust store only through face-to-face pairing or a statement
  signed by an existing member (`format-v1.md` §8.4), and the relay never supplies the public key a key is sealed to
  (decision D38).
- Forge a deletion (tombstone) or a key rotation. Both are signed by a member device and verified by every client.
- Take over a pairing: see "Pairing" below.

### What it does see (metadata)

Listed exactly in `spec/api-v1.md` §1.2. In short, per space: the device identifiers, **names** (in clear: they are useful
to the operator who has to choose which device to revoke), platforms, public keys, app versions, activity and presence
times, push tokens; per item: its identifier, the sending device, creation and expiry times, the key epoch, the envelope
size (rounded up to a 256-byte block), and its position in the log; per file: its size rounded up (a file is
padded before it leaves, to at least 4 KiB, and by about 1 % on average above 64 KiB, 3.2 % at most: `spec/format-v1.md`
§6.7), and the number of files; delivery receipts with their time; deletions, with their time; and for pin,
archive and **read-state** changes, that a device emitted *some* state event, and when (not which item and not what the
state means; a state event larger than a pin's is a read state about more than 7 items). The relay does not learn which
device read which item: the route that
recorded it, used by the apps before 0.2.0, is removed (a relay up to 0.6.0 still has it).
It does not see the number of items in a history transfer or their types. A relay hosting several spaces sees the metadata
of all of them. The padding hides the exact size of a file, not its order of magnitude, and three cases keep the exact size:
the files offered to a contact (and their copy once accepted), the files sent by a device that has not been updated, and a
file so close to a limit of the relay that no padding fits. There is no dummy traffic: the pattern of when you send, roughly
how much, and from which device is visible to whoever runs the relay.

Three of these are **kept on purpose**:

- **When and how much you send.** Hiding it needs constant dummy traffic, or sends held back: battery, mobile data and quota on
  every device, and items that no longer arrive within seconds.
- **Which device sends.** The relay accepts a write only from the session of a member device: this is what lets it refuse a
  stranger or a revoked device, and not ring the device that sent the item.
- **Which spaces are linked as contacts.** The relay has to know where to deliver an offer, and refuses those of a space that is
  not a contact.

### What it can do (availability and ordering are out of scope)

- **Refuse service, delay, drop** items, events, tombstones or rotations. The format detects alteration, not omission. A relay
  that withholds a rotation keeps a revoked device effective for emitters that are not up to date. A relay cannot make a
  client loop forever on a page that never advances: a page with `has_more` that moves the cursor by nothing ends the sync
  (it asks again next time), and an event that cannot be parsed is skipped rather than blocking the cursor.
- **Replay.** Writes are idempotent and applying an event twice changes nothing, so replay cannot alter or duplicate an item.
  A client remembers a deletion (a tombstone) for `max_ttl + 60 days` (**90 days** by default). An item that reaches a device
  with an authenticated creation date older than that is shown as "unreadable (suspect)", kept raw, never retried and never
  consumed, so an item you deleted or that was set to disappear after reading is not brought back by a relay that kept the
  envelope. Limits: the check measures age from the moment the device first receives the item, and the relay still chooses
  the order in which it presents events. The age is measured with the **device's own clock**, on purpose: the relay's clock is
  the relay's word, and a relay that could shift it would switch this check off. The same goes for the `max_ttl` the relay
  announces, which sets both windows: a device never uses more than **one year** of it, so a relay cannot stretch the
  windows past that by announcing ten. The price of the device's own clock is that a legitimate item is also refused (and
  stays so) when the clock skew between sender and receiver, plus the time it waited in the sender's outbox, exceeds 60 days
  (between 60 and 90 days depending on how long the relay held it): a visible failure, never a leak.
- **Invent an unsigned revocation** ("by the administrator", "voluntary departure"), by emitting an explicit `device_revoked`
  event. Honest devices follow it with a signed rotation, which makes the removal permanent, so a malicious relay can make
  them drop a legitimate device, which then has to be paired again. This costs you availability, not confidentiality. The
  core now records each such revocation so that the app can tell you (`take_relay_revocations`), and Android, iOS and Windows
  show it as a one-time notice (nothing was tried on a device). The core records a notice only for a device
it already knows and has verified, accepts only the `via` values `admin` and `self`, shows a name stripped of control characters and
limited to 64 characters, and keeps at most 32 pending notices. A device that is merely missing from the relay's device list during a full resync is no longer treated
  as revoked and never triggers a rotation by itself. The one exception: when the relay also says that a rotation is owed, a verified device it no longer lists is handled like an unsigned revocation (reported, left out of the rotation), so that the rotation can complete instead of failing for good. The same applies when the relay went back to an older state (a restore from a backup, `api-v1.md` §7.5.1) or refuses a rotation because of that device. An empty list, or one that omits this device itself, removes nobody. This gives the relay no power it did not have, and no key is erased.
- **Rename devices** (names are not signed).
- Together with a **revoked device** that still has the old key: inject items sealed with the old epoch key. Mitigation: the
  clients write only with the latest epoch, refuse and flag as "unreadable (suspect)" an old-epoch item whose log position
  is after the rotation they applied, and discard old keys after the retention period below. The position the relay assigns
  is no longer taken on trust: a client never applies an event whose position is not above its cursor, and after the relay
  reports a log older than the cursor (a restore from backup) it moves the cursor to that head and treats every item of a
  replaced epoch it sees for the first time as suspect. A window remains (`format-v1.md` §12): an item injected **before**
  the client applies the rotation, with a position lower than the rotation's, is accepted, for as long as old keys are kept
  (up to 31 days by default). The device that posts the rotation does not take the position the relay answers either, nor the
  position at which the relay later serves the event: it places the rotation at the log position it had reached just
  before posting, so an old-epoch item above it is suspect. The price is that an honest item that another device sealed
  under the old key during the round trip of that very post is hidden on the device that rotated.

### Push services: what each one learns

Without push, nothing arrives while the app is closed (the relay's doorbell is a WebSocket that only the open app holds).
With push, a third party carries a wake-up. **No content, no item identifier, no type, no `seq`, no counter goes through
it**: the message is the same bytes for every device and every item (`{"w":"1"}`); the app wakes, synchronizes with the relay
and shows **its own** notifications, and never anything of a hidden item (`spec/api-v1.md` §6.3, §6.5, `docs/push-android.md`).
What each carrier learns anyway:

| Carrier | Chosen by | What it learns | What it cannot learn |
|---|---|---|---|
| **UnifiedPush distributor** (ntfy.sh, a self-hosted ntfy, NextPush...) | the person (they install it and pick it) | the **endpoint** it gave this phone (whoever knows it can wake the phone, and nothing else: ring it with a constant message), the time of each wake-up, whether it must ring (`Urgency`), the address of the relay that sends it | what arrived, from which device, how many items |
| **Google (FCM)**, `play` build only | the build (the `foss` build has no Firebase code) | the phone's **FCM token**, the time of each wake-up, its priority (`HIGH` = it must ring, `NORMAL` = silent update), the package name `eu.shaffe.tomi`, the Firebase project it belongs to | the same |
| **Apple (APNs)**, iPhone | the build | the device token, the time, whether it must ring, the app identifier | the same |
| **The relay** | the person | the registration (provider and token or endpoint) next to the device it belongs to, and the time of every wake-up it sends | content (it never has a key) |

Consequences to know:

- A **leaked endpoint or token** lets someone make the phone synchronize (and, for a `HIGH` message, ring), not read anything. A
  device can be re-registered at any time: turn the switch off and on in Notifications (the old endpoint is dropped).
- **The relay sends requests to URLs that its devices supply** (UnifiedPush). That is a request-forgery vector, handled by the
  relay (`spec/api-v1.md` §6.5: https only, public DNS names only, every resolved address must be public, no redirect, the
  answer is ignored). A compromised **device** of your space can make *your* relay POST a constant message to any public
  https URL; it cannot reach an internal address through it.
- With the open (`foss`) build, **nothing goes through Google**: it contains no Firebase and no Play services library, which
  CI checks (`verifyFossIsGoogleFree`). With the `play` build the phone talks to Google's push service for FCM only when no
  UnifiedPush distributor is installed (one service at a time, UnifiedPush first), and turning push off deletes the FCM token.
- Push timing is metadata the relay already had (it sees when items arrive); the carriers get the same timing for the devices
  that are asleep. If that matters more to you than a prompt notification, turn push off: items then arrive when you open Tomi.
- Nothing here has been tried against Google's servers yet (see `docs/push-android.md`, "What was and was not tried").

### Who is the relay?

Possibly you. The intended deployment is a relay you control (`infra/`). If someone else hosts it, they are in the position of
the compromised relay above, minus the surprise: they see all of your metadata. Tomi does not hide the relay: the pairing
screens show its full address, and a relay named in a link is only kept once pairing succeeds.

## Lost, stolen or unlocked devices

**Locked and lost.** The data on the device is protected by what the platform provides, not by anything Tomi adds on top:
the device lock and the encrypted storage, with the database key held by Android Keystore, the iOS Keychain or Windows DPAPI.
That key is deliberately usable **without the user being present**, because the app must receive and store items in the
background. Consequences: on iOS and Android, a phone that has been unlocked once since boot ("after first unlock") is
exposed to forensic extraction in a way a cold-boot phone is not; on Windows, DPAPI binds the key to the user's logon.
Tomi's remedy is to **revoke the device** from another one (or with `tomi-relay admin revoke` on the relay host), which cuts
its relay sessions at once and rotates the space key. Revoking asks for a fresh authentication, never remembered, every time:
on Android strong biometrics **or the screen lock** (a PIN is enough, so a phone with only a PIN can still revoke; a passive
face unlock needs a confirmation tap), on iOS Face ID or Touch ID only (not the passcode, so an iPhone without enrolled
biometrics cannot revoke from the phone; aligning iOS on the passcode is an open decision), and on Windows Windows Hello or
the account password. Otherwise use another device or the relay's admin command.

**Unlocked, or in someone's hands for a few minutes.** Whoever can use the unlocked app can read every non-secret item, send
as you, and reach the Devices screen. Hidden secrets stay masked until you authenticate with biometrics or the screen lock
(Windows Hello on Windows). Sharing a secret through the system, and copying it, need that authentication. The authentication
window lasts two minutes. It is closed when the screen turns off **and when the app goes to the background** on Android, on
lock and in the background on iOS, and on session lock, disconnect, logoff and sleep on Windows (`session_watch.rs`; the
Windows decision logic is unit-tested, the window was not tried on a PC). There is no app lock yet, and the Recents (app
switcher) thumbnail can show the non-secret feed.

A thief with an unlocked device can also try to revoke your *other* devices before you revoke theirs; the first valid rotation
wins. Revocation requires the fresh authentication above, which is the barrier, and it is a weaker one than the biometrics
alone on Android and Windows, since the screen lock or the account password also opens it. The recourse for you is
`tomi-relay admin` on the relay, and pairing again.

Adding a device is the other sensitive action on a borrowed unlocked device: the history transfer copies **everything**,
secrets and files included. All three clients now ask for a fresh authentication before it: on Android before the invitation
is opened and again before the final "codes identical" tap (strong biometrics or screen lock); on iOS Face ID, Touch ID or the
passcode before the invitation code is made (a device with no screen lock at all cannot add a device); on Windows Windows Hello
when the inviting PC confirms the codes. A device that joins is also announced on the others: a local notification on Android
and iOS (only while the app runs on iOS) and a toast on Windows (not for a device that joined while Tomi was closed; the list
is not persisted). These are detection controls: if you did not add the device, revoke it. None of this was tried on a PC, and
the Android and iOS parts are not verified on a device beyond unit tests ([`FEATURES.md`](FEATURES.md)).

## Revoked devices

When you remove a device, a remaining device creates a new space key (a new *epoch*), seals it for each remaining member, and
signs the rotation together with the list of revoked devices. The relay refuses a rotation that does not move the epoch by
exactly one or whose recipients are not exactly the remaining members, and cuts the revoked device's sessions and
WebSockets immediately. Other devices verify the signature and the recipients before switching.

What the revoked device **keeps**:

- Everything it already stored. When an honest client sees a **verified signed rotation** that lists it as revoked, it marks
  itself blocked and erases its space keys (every epoch). It does **not** erase the content it had already opened, which is
  re-sealed under a local key independent of the space key (`format-v1.md` §8.3 step 6: wiping local data is a separate
  gesture, since any unlocked member can revoke the others). A revocation that only the relay announces (`403 revoked`, an
  unsigned `device_revoked`) blocks the device but erases nothing, because it proves nothing. The erasure is also performed by
  the revoked device's own code: a device that was modified, or that never reconnects, keeps its keys. Treat a revoked device
  as one that has read everything up to the rotation.
- Any space key it copied out, and any old encrypted copy of items it obtained (for example from a relay backup) at those
  epochs.

What it **loses**: access to the relay, and the ability to read anything sealed with a later epoch. A revoked key never
becomes a member again; a reinstalled device gets a new identity.

**A rotation that does not complete.** If the automatic rotation keeps failing because the relay's device set and the client's
disagree (`device_set_mismatch`), the core retries after an hour and sets a persisted `rotation_stalled` flag (cleared when a
rotation succeeds or another member's is applied). Until then the revoked device may still hold the current space key. All three apps show
a calm banner while the flag is set (not tried on a device). A device that left or was removed while another one was offline for more than 45 days (nobody rotated in between) no longer causes this: the full resync that follows the absence sees the relay owing a rotation and the device missing from its list, so it handles that device as removed by the relay and the rotation completes.

**Key retention.** After applying a rotation `e → e+1`, the remaining devices keep the old key `e` for `max_ttl + 1 day`
(31 days with the default 30-day maximum) so they can still read items that were in transit under it, then erase it. Items
you have already opened are re-sealed under a local key that is independent of the space key, so they do not depend on the
old key.

**Periodic rotation.** The key changes when a device is revoked or leaves, and also once it is about 30 days old
(`api-v1.md` §7.6.1): one device replaces it by itself, after a sync. An app that is never opened or rung replaces nothing, and
the count starts when the app is updated to a version that has this rule (not tried on a device).

## No forward secrecy, and what rotation does and does not do

- Whoever obtains the space key of an epoch can read every item of that epoch that is still available, including old
  ciphertext kept by the relay or its backups. Rotation protects the **future**, not the past; the monthly one bounds
  an epoch to about a month of items. A device also holds the previous key for up to 31 days, so what can be taken from it opens
  about two months. The same holds for a history
  transfer: its ciphertext stays on the relay for up to seven days, and whoever later obtains the receiving device's key and
  a copy of those blobs can read it. It also holds for what you send to a contact, with the key of one of *their* devices.
- There is no automatic recovery after a compromise: a compromised device is a reader until you revoke it. The monthly rotation
  does not change that: it seals the new key for every member, that device included.
- Items are not signed per sender. They are encrypted under the shared space key, so one of your own devices can produce an
  item that appears to come from another (`source_device` is only an indication), or from a contact (the mark "from this
  contact" on an accepted item is sealed under the same key). Acceptable between the devices of one person; it is the reason
  a compromised member device is out of scope. It does not extend to contacts: what a contact sends is signed by the sending
  device, and the signature is verified before you see the request, so neither the relay nor another contact can send in their
  name, and a contact cannot pass for one of your devices.
- There is no recovery if **all** your devices are lost (no master password, no recovery kit yet). The space is gone and you
  create a new one.

## Compromised devices and malware as the same user

Out of scope, and the design says so (`format-v1.md` §12): "member device compromised and active". Malware that runs as you,
or an attacker who has root or can inject code into the app, can read what the app can read. Specifically:

- Secrets are decrypted in the app's memory (the feed state holds the decrypted items on Android; on Windows the bridge
  between the core and the interface keeps only a keyed fingerprint per item between two passes since the audit, but the core
  still decrypts the whole feed at each pass and the unsealed database key stays in memory) and are only hidden in the
  interface until you authenticate. A hook on the authentication call, or a memory dump, yields them. A real fix needs the
  sealed-secrets design below.
- On Windows the database key is sealed with DPAPI for your user account. Any process of the same user can unseal it, so the
  "entropy" label in the source is not a secret. Windows Hello only gates the interface.
- Windows toasts and Android notifications for non-secret items carry a preview. Notification listeners, the notification
  history and wearables can see it. Secret and unreadable items get a generic notification with no content, and so does an
  "after first read" item that is not hidden (the first copy, open or share deletes it everywhere: a preview or a button
  would consume it unseen; applied on Android and Windows, see `docs/FEATURES.md` §6 for iOS). On Android the preview of
  a non-secret item is richer (expanded text of 400 characters, a 450 px picture decoded in memory from the thumbnail, the
  host of a link without its path or query); a concealed item is also kept on the phone (`setLocalOnly`, not bridged to a
  watch). Where the lock screen shows previews is the user's system setting: `VISIBILITY_PRIVATE` only hides them when
  the phone is set to hide sensitive content.

Tomi does take measures that help against casual or partial access: the clipboard is marked sensitive and cleared after
30 seconds if it still holds the value (on Windows, a secret left on the clipboard by a crash is emptied at the next start,
only if the clipboard still carries Tomi's secret marker; its content is never read); secret screens use `FLAG_SECURE` on
Android, content protection on Windows (`WDA_EXCLUDEFROMCAPTURE`, read in the source of the windowing library, not tried with
a capture tool) and a capture shield on iOS (to verify on an iPhone); no automatic clipboard reads; secrets never in logs,
URLs or push messages (push messages have constant content). On Android, autofill is excluded from windows that show a
secret and, on Android 14 and later, the window is marked so that only accessibility tools such as TalkBack can read it, and
overlay windows are hidden on the pairing, invitation and creation screens; these Android measures are not verified on a
device.

## Local interfaces: the Windows command line

The Windows app can listen on a local named pipe so that the `tomi` command-line tool (`crates/cli`) sends an item
without a click. It is a new local interface, so it is small, closed by default and write-only:

- **Opt-in.** Off until the person turns on Settings > Command line (`cli_enabled`). While it is off there is no pipe at
  all. Turning it off, or quitting, closes the pipe and drops the connections in flight.
- **On the PATH only while it is on.** The installer always copies `tomi.exe` (in `bin` under the folder of the app), but it
  can do nothing while the option is off. Turning the option on adds that folder at the end of the user's own PATH (never the
  machine's), turning it off or uninstalling removes it. Only that folder is added, not the one of the app, and it goes last: it cannot take the
  place of another program. Like the rest of the installation, it can be written by any program running as you.
- **Only the current Windows user.** The pipe is created with an explicit, non-inherited access list that admits the SID
  of the current user and nobody else (not Everyone, not Authenticated Users), with remote clients rejected (it is not
  reachable over SMB), and as the *first* instance of its name: if the name is already taken, the app does not listen
  rather than join a pipe it did not create. The name carries the user's SID, so two users of one PC do not collide.
- **Write-only.** A request can queue one item (a text and/or files, with an optional title, hidden or not) or ask the status (version, "this PC
  belongs to a space", "can send"). There is no command to list, read, copy, delete, pair, revoke or change a setting, and
  no response carries any content: only counts and the id of the queued item. Nothing of the space can be read back
  through it.
- **Same path as the interface.** An item goes through the same checks as the composer (`build_draft`, the size and
  count limits, a hidden item is its text alone with no thumbnail), into the same queue, so it shows in the app and can
  be cancelled during the 3-second window. Files are given by absolute path and opened by the app, which records them as
  designated by the user like "Send to" does; a relative path or one with `..` is refused.
- **Bounded.** One request and one response per connection, a line is at most 8 MB, four connections are served at a
  time (the others are told "busy"), and every wait has a limit, so a program that connects and stays silent costs one
  slot for a few seconds.
- **Nothing secret in logs or at rest.** The text of a request is kept in memory only and never printed (the request type
  redacts it); the app logs at most that the pipe could not be opened.

What remains, stated plainly: while it is on, **any program running as you on this PC can queue items into your space**,
including a file chosen by path (you have three seconds to cancel it in the app). The items are readable only by your own
devices (the relay stays blind), so this is not a way to take data out to a third party, but it can fill your space with
junk or send your own files to your other devices. A program running as you can already read the database key sealed with
DPAPI (see above), so the channel adds little to what such malware has, which is why it is opt-in rather than forbidden.
Sending a hidden item this way does not ask Windows Hello (sending never did; the gate is on reading). A secret given as
`tomi send -t …` stays in the shell history and the process list: the tool warns and the standard input is the way
(`tomi send --secret -`). A title given with `--title` stays there too, even for a hidden item (in the item it is hidden
with the rest): the help says to put no secret value in it.

## Encrypted backup

A person can have a device write a backup of everything it holds, hidden items and files included, as an encrypted
directory (`docs/encrypted-backup.md`). The relay takes no part in it.

- It is encrypted under a random 256-bit recovery key that is shown once and stored nowhere. The directory alone shows its
  date, the number of files and their padded sizes. **The directory and the key together give everything**, for good:
  revoking a device or leaving the space does not reach a backup already made, and its items do not expire in it (an item
  whose expiry has passed is only left out when the tool extracts it).
- The core cannot tell who asks for an export: every app must ask for a fresh biometric authentication first, or an
  unlocked device lends all its secrets to whoever holds it.
- `tomi backup decrypt` writes the content **in clear** where the person asks; hidden items only with `--include-secrets`.
  That copy is theirs to delete. The recovery key is read from a file or the standard input, never from an argument.
- It is not signed: it shows that its author had the key, not which device wrote it.

## Hidden secrets: the trade-offs, stated plainly

A *hidden* item is a secret in the interface: its title is encrypted and not searchable, it is masked, and showing, copying
or sharing it needs local authentication. The following are **accepted and documented**, not bugs:

1. **Attachments of a secret are decrypted to a cache to be opened.** They are written into `files/cache/` under the core's
   private data directory (the app's own directory, outside backups on Android and iOS), because other apps and viewers need
   a file. This is the one accepted clear copy (`AGENTS.md`, golden rule 3). It is wiped when the app goes to the background
   or at the next start:
   - **Android:** the purge runs **60 seconds after the app goes to the background** (a short grace so that "Open with…" and
     sharing can finish), and the core purges the cache again when it opens at the next start. If the system kills the process
     during those 60 seconds, a WorkManager job scheduled at two minutes (`PlaintextPurgeWorker`, cancelled when the app comes
     back) restarts the process and purges anyway; this guarantee is not verified on a device, and until it runs the clear
     copy stays. The cache directory is not exported; files are handed to other apps only through grants given after an
     explicit Open or Share.
   - **Windows:** purged **one minute** after no Tomi window is in use, when the item is removed, on exit, and at the next
     start after a crash. The opened file is a read-only hard link to the cache entry (one clear copy, not two).
   - **iOS:** purged when the app goes to the background and at the next start; a temporary link is used for viewing.
2. **Secrets in memory.** A decrypted secret is a normal string in the app's memory while it is shown, and, as above, in the
   decrypted feed state on some platforms. Strings cannot be reliably zeroized in Kotlin, Swift or JavaScript.
3. **No other clear copy.** Not in SQLite, in the write-ahead log or in other files; not in logs,
   notifications or an unprotected clipboard. System sharing of a secret needs biometrics first, and the share sheet excludes
   copy, save and print actions where the platform allows it. The **iOS and macOS share extensions** cannot open the core, so what you share to Tomi waits in the app
   group's inbox until the app is next opened and sends it. Nothing waits there in clear: the extension seals each share (its
   manifest and every file, secrets included) to a public key the app published in the group (an ephemeral X25519 key, then
   ChaCha20-Poly1305, one key per part, files in 64 KiB blocks), and only the app, which keeps the private key in its own
   Keychain (this device only, no access group, so the extension never has it), can open it. The inbox is also excluded from
   backups (iCloud, Finder) and a share that nothing sent within 7 days is dropped (you are told once). Limits: the seal
   protects the **confidentiality** of what waits, not who put it there (whoever can write in the group and read its public key
   can deposit a share, as before); the share is in clear again, in the app's own claimed directory, for the moment of the
   sending (the core reads files by path), and the copies the extension makes to read what you share are removed when it
   closes; a share sealed to a key the app lost (a reset Keychain) is dropped; an app not opened since the update has published
   no key, so the extension asks you to open Tomi first.
4. **Local deletion is stronger than before, and still not erasure.** The local database runs with `secure_delete` on for the
   life of the connection, and the write-ahead log is truncated (best effort: a checkpoint blocked by a reader is retried later) right after a deletion and
   periodically during maintenance, so a deleted or consumed record does not stay readable in a free page or in the log. This does not reach
   copies the file system or flash storage may keep, or a backup of the database file. The database is sealed, but its key is
   on the same device.
5. **The relay does not know which items are secret**, and does not know the "after reading" policy either.

## Biometrics: a gate in the app, not a key

On every platform today, "biometrics" or "Windows Hello" is **a check performed by the application**, not something the
encryption keys depend on:

| Platform | Database key held by | Is the key bound to user authentication? | What the biometric prompt does |
|---|---|---|---|
| Android | an AES key in Android Keystore, no user-authentication requirement | **No** (on purpose: the core must open in the background) | `BiometricPrompt` returns success, and the app then reveals the item. No cryptographic object is tied to it. |
| iOS | the Keychain, accessible after first unlock, this device only; data directory excluded from backup | **No** | `LAContext` returns a boolean. |
| Windows | a key sealed by DPAPI for the user | **No** | A Windows Hello (`UserConsentVerifier`) check in the Rust side of the app, with an account-password fallback that is weaker than Hello. |

So the prompt stops a person who has the unlocked device and the app, which is valuable. It does **not** stop someone who
extracts the key (forensics on a phone in the "after first unlock" state, same-user malware on Windows, root on Android)
or hooks the check. The specification already records the gap (`api-v1.md` §7.1 asks for user presence at each use of the
key; the clients do not provide it yet). Enrolling or removing a fingerprint has no effect on any key, because none is bound.

## Pairing

Pairing is the one moment trust is created outside the certificate chain, so it is specified and tested closely
(`spec/pairing-v1.md`). The inviter shows a code `<channel>-<word>-<word>`; the new device types or scans it.

- **CPace** (a password-authenticated key exchange on ristretto255) derives session keys from the two words. The words carry
  22 bits of secret. That is low for a password, which is why the protocol allows **one attempt per channel**: a wrong guess
  fails the session and closes the channel, so a guess succeeds with probability about 2⁻²² and there is no offline attack
  against a transcript, even for the relay.
- A **6-digit verification code** is derived from the session and shown on both devices; you confirm on **each** that they
  match. It protects against a code someone saw (a photo of the QR, screen sharing) combined with an attacker who is also the
  relay: with a commitment made before the code is revealed, the chance that the two codes coincide for an attacker is about
  10⁻⁶.
- The inviter sends the space key only after you confirm on both devices, and the new device is registered on the relay only
  after it verified and accepted the batch.
- A link or QR code can only *propose* a relay. A page that opens a `tomi-share://` link cannot start pairing or send
  anything: it can only pre-fill fields. The relay named in a link is displayed in full and kept only if pairing succeeds,
  but **if you are tricked into joining an attacker's space you will send your items to the attacker**. Read the relay address
  on the verification screen, and only join a space you started or one you recognize.
- Out of scope: a compromised inviter or new device, and a user who confirms a verification code that differs.
- Pairing hands over the whole history, secrets and files included (one yes/no choice, no checkboxes). That is why adding a
  device is a sensitive action.

## Expiry and deletion

Expiry and deletion are **best effort** (`format-v1.md` §12). Exported or copied files, backups, offline devices and copies
transferred to another device are not reached. The default is **no expiry**, secrets included; options are After reading
(hidden items only), 1 hour, 1 day, 7 days, 30 days. The relay purges what it holds at the latest after its maximum retention
(30 days by default).

## Contacts (relay side)

Sending to a contact (`spec/contacts-v1.md`, `spec/api-v1.md` §4.15) is off by default on the relay (`contacts_enabled`, or the switch of its web panel); the apps have it only on a relay that offers it (`docs/FEATURES.md`).
The relay learns the **social graph**: which spaces are linked, when, and when an offer is deposited, claimed, accepted, refused,
withdrawn or expires, with its size and number of blobs; the content, the name of the contact and the files stay sealed. The push
providers (Google, Apple, and a UnifiedPush distributor) learn the **time of a request**, as they do for an item; with the distinct
iOS text of a new request (`ios_push_request_body`), Apple also learns whether an alert is an item or a request (`api-v1.md` §1.3). A contact can only cause
wake-ups of the recipient through offers, and that is bounded: a pending cap per link (`contact_max_pending_offers`), the offer
rate limit per device, one wake-up per device per anti-burst window, and no ring at all for a call that changes nothing, for the
author, or for a device that is not contact-capable.

## Contacts (devices)

*Added with the owner decision of 2026-12-04.* What a device keeps for sending to a contact (`docs/contacts-direct-sharing.md`):

- **Nothing in clear at rest.** The files chosen for an offer are copied, then sealed at once under a key of the device (Android
  Keystore AES-GCM; on Apple `ShareSeal`, ChaCha20-Poly1305 to the app's key in its Keychain), in chunks bound to the draft, their
  place and the end of the file, with the manifest (contact, names) sealed too and no file name on the disk. They wait in
  `offer-staging/` for the end of the undo window and for the job that hands them to the core, **24 hours at most** (the job
  survives a restart and waits for the network); the next start after that deletes them, and tells the person once that an offer was not sent. They are opened (into `offer-staging/<draft>/open/`)
  only for the call to the core, which reads and encrypts them into its own store, and deleted right after. The clear copy made
  from the system picker lasts the time of that copy.
  Losing the key (the Keystore or Keychain entry is gone) makes the waiting offers unreadable: the job finds nothing and they are
  never sent (nothing tells the person, which is a known gap).
- **Hidden content goes to a contact only on purpose, and arrives hidden** (owner decision of 2026-12-17, `spec/contacts-v1.md` §7.6).
  The ordinary sends refuse it in the core: for an item of the feed it reads the mark itself, for a new draft it relies on what the app
  declares. The hidden send has calls of its own. An item set to disappear after reading goes by neither. Before each hidden send the app names the contact and asks for a fresh
  local authentication; a device with no screen lock sends none. The core cannot check that the app asked. Only the contact's devices
  that announce they read hidden offers receive it; with none, nothing leaves, and it is never sent unhidden instead.
  - **It protects from eyes, not from the contact.** Once they accept, they can show it, copy it, save the files elsewhere and keep
    them, and nothing you do reaches that copy.
  - **The mark is what counts, not the content.** A password or the photo of an identity card sent without "Hide content" goes like any
    other text or file. A hidden file saved in another folder is an ordinary file: Tomi does not recognise it.
  - **The sender's record is short.** Once the offer is sent, it holds no title, text, link or file name, only the number of files and
    their size. What the upload needs waits sealed until it is done.
- **Sending an item of the feed** (the card menu) stages nothing: the core reads the item's own files. It has the same 3 s undo
  window as every send.
- **The recipient decides every time.** A request shows its message (title, text, link) and the names and sizes of the files, never a file. For hidden
  content it shows only that it is hidden, the number of files, their total size and whether one of them is a program. No
  file is downloaded before the answer (the blob of the message is, see below). Its notification is generic (no name, size or count, never an "Accept" action). The sender never
  deletes the recipient's copy.
- **A new device** of a person receives the signed link statements of the contacts when it is paired, whatever it answered about the
  history (it would otherwise start with no contact). They are the statements already signed, never re-signed.
- **A contact's devices are trusted without a confirmation** (owner decision of 2026-12-09, `spec/contacts-v1.md` §3.4). How
  another person manages their devices is not their contacts' business, and no app shows them. What protects the link is the
  signature continuity from the device met at the exchange (§3.3): a device set is accepted only when a device already trusted
  signs it, and a set that breaks the chain suspends the link. Trade-off: whoever controls one of the contact's devices (or pairs
  one into their space) receives what is sent to that contact from then on, with nothing shown to the sender; before, an
  unconfirmed device was left out until the sender confirmed it. Removing the contact, or exchanging again, is the answer.
- **An offer may carry a message** (a title, a text and a link) besides or instead of files, with the room of an item (1 MiB
  padded). It travels in a blob of its own, encrypted like a file under a key that only the sealed manifest holds: the relay
  sees one more blob and its size (padded to 256 bytes, so it learns the length of the message to within 256 bytes, as it
  does for an item), never its text. The relay serves that blob before any claim to the devices the offer is sealed to, so
  the recipient's device fetches it when the offer arrives and shows the message on the request before answering (not when it is hidden); a blob
  that does not authenticate refuses the offer. The text is plain or Markdown and is rendered like any received text (never
  HTML). Staged for upload, the message is encrypted in `outbox/` like the files, its key sealed with the offer's row. The
  sender's devices keep it sealed in the store (the detail of a sent offer), except when it is hidden: it is not kept; the record that tells the sender's other devices
  carries the title only when there is no file.
- **Thumbnails of received images are made by the recipient's device** when it accepts (the sender's never travels): the app
  decodes the decrypted image in memory, never on disk. Decoding an image a contact chose is a new surface at that moment; the
  same decoder would read it when the person opens the file.

## Malicious content

Hostile content can reach you from a compromised paired device or, if you use contacts, from a contact: the message of a request is
shown before you answer (unless it is hidden), the files arrive only if you accept. A relay cannot forge either. Received
HTML and Markdown are sanitized and rendered without JavaScript and without network access, so there is no tracking pixel.
On iOS the HTML web view also carries a content rule list that blocks http(s), ws(s) and ftp loads (the sanitizer itself is
hand-written; the page's JavaScript is disabled and a CSP applies). Links open only as http, https, mailto or tel, on a user
gesture; tapping a notification for a link on iOS opens it only if it is http(s). A `tomi-share://send` link from outside never
replaces a draft on Android (the link is appended and you are told), and a pairing link on Android shows the relay it names in large type.
Files from other devices are not run on open (on Windows, a deny list of executable and script-carrying types, extended after the
audit, is revealed in Explorer rather than launched, and files carry the Mark-of-the-Web; a deny list can still miss a type). A
decryption error never deletes an item: it is shown as unreadable.

## Distribution and updates

- **Android:** CI publishes only non-debuggable `release` APKs signed with a dedicated release key, checks that again in the
  publish job (`verify-android-apk.sh` fails on a debuggable, unsigned or debug-signed APK, or one signed with another
  certificate than the pinned one), and publishes a checksum and a build provenance attestation with it. Without the signing
  secrets the build is a labelled, unsigned or debug-only workflow artifact and is never published. Every release after `v0.2.0` holds
  two APKs held to the same rules: `foss` (no Google services library) and `play` (with Firebase Cloud Messaging).
- **Windows:** the installer has a checksum and a build provenance attestation, but is **not code-signed** (SmartScreen warns).
  Self-update: see below.
- **Updates (Android and Windows):** the apps check GitHub Releases (`latest-android.json`, `latest-android-play.json`, `latest-windows.json`, attached to every stable release) and install nothing without the person tapping Install. This makes **github.com a new network peer** (before, an app only talked to its relay): it sees an IP address and a generic User-Agent, no identifier and nothing about the space; the automatic check is **opt-in** in both apps (off until the person turns it on, in the settings or when a one-time banner asks; "Check now" works either way), and forks without a manifest URL have none. The manifest is a pointer, not an authority. Windows: the installer must verify against a minisign public key compiled into the app (the private key is a CI secret of the `release` environment: its compromise lets its holder push an update to every installed copy; the manifest version is not signed, a rollback is limited by the "strictly newer" rule). Android: the APK must match the manifest SHA-256 and size, have a higher `versionCode` and be signed by the key of the installed app (Android enforces it again), so a hostile manifest cannot install a foreign APK. See [`RELEASES.md`](RELEASES.md#automatic-updates).
- **Relay binaries:** a checksum only; no attestation.
- **iOS:** built from source; TestFlight or App Store distribution is planned.
- How to verify a download: [`RELEASES.md`](RELEASES.md#verifying-a-download). Dependencies are pinned by lockfiles and
  audited in CI. Anyone can fork and distribute their own build; forks must use their own identifiers and keys
  ([`FORKING.md`](FORKING.md)).

## Fixed since the review

A security review of the specification, the core, the relay and the three clients found the points below, which are now
fixed in the merged code (see also [`CHANGELOG.md`](../CHANGELOG.md) and the rows of [`FEATURES.md`](FEATURES.md)). Fixed
means the code does it and a test covers the decision; it does not mean it was tried on every device.

- **Core:**
  - The epoch-ordering rule no longer trusts a relay-chosen position: the cursor is monotonic, and a log rewind freezes
    superseded epochs (`api-v1.md` §7.3, §7.5).
  - A sync page that makes no progress ends the loop, and a malformed event no longer blocks the cursor (`api-v1.md` §7.2).
  - SQLite `secure_delete` stays on and the write-ahead log is truncated after deletions (`format-v1.md` §7.2).
  - Tombstones are kept `max_ttl + 60 days` (90 days by default) and an item older than that when it first arrives is refused
    as suspect (`format-v1.md` §9.4, age rule).
  - A device erases its space keys on a verified signed rotation that revokes it (`format-v1.md` §8.3 step 6).
  - The core persists a `rotation_stalled` flag when the automatic rotation keeps failing, and records revocations that only
    the relay announced (`rotation_stalled()`, `take_relay_revocations()`). Only an explicit `device_revoked` event, or a device
    missing from a resync list while the relay says a rotation is owed, starts a rotation.
- **Relay:** every `X-Forwarded-For` line is read and a malformed entry is distrusted (`api-v1.md` §8.5).
- **Android:** a fresh authentication before adding a device; the screen lock (PIN) accepted for revocation, space deletion and
  "erase anyway"; the authentication window closed when the app goes to the background; the clear-text attachment cache purge
  backed by a WorkManager job; an alert when a device joins; autofill, accessibility and overlay hardening (not verified on a
  device); a deep link no longer discards a draft; the demo mode refused on a provisioned device.
- **iOS:** the share inbox is sealed to a key only the app holds, excluded from backups, and shares older than 7 days are dropped; a fresh Face ID / Touch ID /
  passcode check before a device is added; an alert when a device joins; a notification's link is opened only if it is http(s);
  a content rule list blocks network loads in the HTML web view; the `Tomi Dev` scheme archives with `Release`; the demo mode
  is refused on a provisioned device.
- **Windows:** the Hello window is closed on session lock, disconnect, logoff and sleep; a fresh Hello when the inviting PC
  confirms a new device; a secret left on the clipboard by a crash is emptied at the next start; the list of file types never
  launched is much longer; the bridge no longer keeps decrypted items between passes; a toast when a device joins; the demo
  space is refused by the command itself. None of the Windows items was tried on a PC.
- **Release:** CI publishes only signed non-debuggable Android release APKs, with checksums and build provenance for the apps
  it builds.

## What is still NOT protected

Open at the time of writing. [`FEATURES.md`](FEATURES.md) (section "Open gaps") has the current state.

- **Hidden secrets are a gate, not a key.** Biometrics and Windows Hello are checked by the app; no key is bound to them (see
  "Biometrics: a gate in the app, not a key"). Extracting the database key, hooking the app or same-user malware yields the
  secrets.
- **No optional app lock** with a timeout, and the Recents thumbnail can show the non-secret feed.
- **No per-message forward secrecy.** The space key of an epoch opens every item of that epoch, including relay backups and
  history-transfer blobs. The key changes when a device is revoked or leaves, and about once a month.
- **A relay restored from a backup forgets the removals made since.** A device removed after the backup is a member again, until
  one of your devices that knew of the removal comes back and replaces the key (`api-v1.md` §7.5.1; tested in code only), or until the
  operator revokes it ([`infra/backup.md`](../infra/backup.md)). If another of your devices, which had not heard of the removal,
  changes the key meanwhile, the removed device gets that key, until the next one.
- **No hardware-bound keys.** The database key is wrapped by the OS key store but is usable without the user, and is not a
  Secure Enclave, StrongBox or TPM key bound to user presence.
- **iOS data protection is the "after first unlock" class** for the database and the Keychain item, because the app must work
  in the background.
- **Metadata is visible to the relay:** device names (in clear, unsigned), platforms, public keys, activity and presence
  times, file sizes (rounded up; exact for the files offered to a contact), the number of files, envelope sizes, delivery
  times, deletion times, and the fact and time of pin, archive or read-state changes (not which item). With contacts, also which
  space sends to which, when, how much, and the answer. There is no dummy traffic.
- **A contact's devices are not shown and not confirmed.** If one is stolen, or one is added by somebody else, what you send to
  that contact reaches it until they remove it, and nothing tells you (see "Contacts (devices)").
- **The two notices are best-effort.** The `rotation_stalled` banner and the "removed by the relay" notice are shown by the
  three apps, but the core hands a revocation notice over only once and the apps keep it in memory: if the process dies
  before it is displayed, the notice is lost. Notices are built from unsigned relay events, so a hostile relay can fake one
  (it can already block a device; the core ignores an unknown device or an unknown cause, so it cannot invent a notice about a device you never had). The "new device added" alerts are raised only for a device the space accepted (verified), so a relay cannot make one up by listing a device nobody added.
- **iOS:** revocation needs Face ID or Touch ID (the passcode is not accepted, unlike Android); the share inbox is sealed
  (confidentiality only) and the app's key is as safe as its Keychain; HTML sanitization is hand-written.
- **Android:** the app exposes a share target that any app can call; it sends immediately and offers a 3-second undo.
- **Windows:** while the command line is on (opt-in), any program running as the same user can queue items into the space
  (see "Local interfaces"); the Hello fallback to the account password is weaker than Hello; the clear-text attachment cache is kept one
  minute after last use; the file types never launched on open are a deny list; the new-device toast misses a device that
  joined while Tomi was closed.
- **Transport:** the relay's login signature is not bound to the relay's address (exploiting that needs a TLS
  man-in-the-middle).
- **No recovery** if every device is lost.

## Planned or under consideration

Not commitments. In rough order of value for cost:

1. **Sealed secrets** (device-key-bound secret storage). Each device holds a key pair for hidden secrets; incoming secrets are
   re-sealed to its public key (which needs no authentication, so receiving in the background keeps working) and opening one
   needs a private key that requires user presence: a Secure Enclave key with user presence on iOS, a Keystore key with a
   user-authentication timeout on Android, a Windows Hello–bound key on Windows. Biometrics or Hello would then gate the key
   rather than the interface, a real cryptographic barrier against bulk extraction. It is a core and specification change,
   and the only real fix for the decrypted feed the Windows core still builds at each pass.
2. **Optional app lock** with a timeout, and hiding the app in the recents list.
3. **iOS "protection renforcée"** (stronger protection): an optional mode with a stricter data-protection class, trading
   background receipt for keys that are unavailable while the phone is locked. Not designed in the repository yet.
4. **Hardware-bound keys** where the platform offers them (StrongBox, Secure Enclave, TPM), together with sealed secrets.
5. **Making the notices reliable** (acknowledge only after display, announce verified devices only), and a **safety
   number** for the member list, comparable between devices, to detect a rogue member.
6. **An optional printable recovery key** for the "all devices lost" case (`format-v1.md` §13).
7. **Windows code signing** (SignPath Foundation or an alternative), the update channel (done, see above; its key and the first real update still to be tried),
   and an attestation for the relay binaries.
8. **Less metadata for the relay** (for example signed or hidden device names, padding of the files offered to a contact). This changes the
   protocol and the operator's ability to choose which device to revoke.
9. Longer term, groups of people on top of one space per person (contacts link two spaces, not more)
    ([`multi-person-evolution.md`](multi-person-evolution.md)): a different threat model, to be written when it exists.

## Out of scope

A device that is already compromised or rooted; physical access combined with the device PIN; social engineering; traffic
analysis beyond what is listed above; a misconfigured self-hosted relay (open ports, no TLS, weak host hardening) and volumetric
denial of service; metadata the relay needs by design. Reporting a vulnerability: [`SECURITY.md`](../SECURITY.md).
