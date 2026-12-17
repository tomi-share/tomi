# Design analysis: sending files directly to a contact

Status: **analysis, with its normative spec drafted** (`spec/contacts-v1.md`, `spec/api-v1.md` §4.15, milestone 1; awaiting the owner's approval). **Milestones 1 to 3 are done** (spec, relay, core with its UniFFI surface: §14.7); Android uses it since milestone 4 (§14.8), no other app does yet, and the relay is not deployed. **Revised after a security
review: §13 supersedes §3.2, the import part of §3.4, §4 and §6 wherever they conflict.** Basis: `PROJECT.md`,
`spec/format-v1.md` (§5.8, §8.8, §12), `spec/api-v1.md` (§1.2-1.4, §3.1, §4.6, §4.8, §8.4-8.5),
`spec/pairing-v1.md` (§6-7), `docs/protocol-extensibility.md`, `docs/multi-person-evolution.md`,
`docs/FEATURES.md`, and the app sources (`apps/android`, `apps/apple`, `apps/windows`).
The first draft did not read the relay and core code; **milestone 1 did, and §14 lists what was checked and what changed**. The
marks "to verify" below are resolved in §14.1.

## Summary

- A contact is **another person's space on the same relay**. This is architecture "M2" of
  `docs/protocol-extensibility.md` (one space per person, shared links between them), which the reserved
  `audience` field and the reserved `key_epoch >= 2^31` range were sized for.
- Nothing is written into the recipient's event log. The sender deposits an **offer** in a per-link
  **inbox** that belongs to the recipient's space. The recipient **accepts or refuses** every offer. On
  acceptance the item is re-sealed under the recipient's own space key and becomes an ordinary item.
- Contacts are added **in person or by a live call, never by message**, by reusing the pairing protocol
  (CPace, QR or typed code, 6-digit verification code, double confirmation). The two cases are stored and shown as
  two distinct levels (§13.11). There is no directory, no search and no add-by-handle.
- Format 1 is untouched and the frozen vectors do not change. The relay stays blind to content, but it
  learns the **social graph** (which space deposits to which). This must be disclosed.
- Large piece of work: relay API addition, core (identity, link, inbox import), then three UIs.

## 1. Requirements

1. Send files directly to another person (a "contact"), chosen at send time.
2. Contacts must be managed in a way people can trust.
3. Same relay for sender and recipient (simplifies routing; no federation).
4. **The recipient must explicitly accept every incoming transfer.**
5. Golden rules of `AGENTS.md` still hold: blind relay, secrets are sacred, additive format changes only.

## 2. Starting point

| Fact | Source | Consequence |
|---|---|---|
| One space = one person; no notion of "person" | `format-v1.md` §12 | an identity concept must be added |
| Relay hosts several spaces, one database each; "no request touches two spaces" | `api-v1.md` §1.4 | cross-space delivery is a new relay contract |
| Target scale: fewer than five spaces | `api-v1.md` §8.5 | matches "close contacts on one relay" |
| `audience` payload field and `key_epoch >= 2^31` reserved, ignored by v1 | `format-v1.md` §5.8 | room for recipient and link keys without a `format` 2 |
| No sender authentication between members | `format-v1.md` §12 | not acceptable between two people: must be added |
| Item-state channel ignores unknown types | `format-v1.md` §8.8.2 | can carry contact and link state to a person's own devices |
| Recommended path: one space per person plus shared groups (M2) | `protocol-extensibility.md` §3.2 | this document is the first concrete use of it |
| v1 relay rejects reserved epochs (`stale_key_epoch`) | `api-v1.md` §4.8 | link items cannot go through `POST /v1/items` |

**Correction after review** (`protocol-extensibility.md` §2, row 1 describes this as missing): keeping unknown
payload fields is already implemented (`format-v1.md` §5.4.4, `Item::raw_payload`). For contact offers the need
is the opposite: build the recipient's item from an allowlist (§13.3).

## 3. Architecture

### 3.1 Why an inbox and not the recipient's event log

Writing foreign items into the recipient's log would leave every non-updated device with items in
`KEY_PENDING` forever, and the log is the space's trust boundary. A dedicated **inbox** lives in the
recipient's space database but is a separate resource. v1 devices never see it (they do not announce the
new `capabilities`, `api-v1.md` appendix B.1 no. 29).

### 3.2 Objects

- **Contact identity.** A person-level Ed25519/X25519 key pair, distinct from device keys, shared by all of
  the person's devices through the encrypted item-state channel and the history transfer. It does not derive
  from the space key, so a space-key rotation does not change it.
- **Link.** Created when two people add each other. It holds a symmetric **link key** (identifier in the
  reserved `key_epoch` range), a per-link pseudonymous sending key, and the peer's identity public key.
  Both people's devices receive it. Sealing to a device reuses the existing X25519 scheme (`format-v1.md`
  §7.3) with a new label.
- **Offer.** One transfer: an envelope (format 1, encrypted under the link key) plus its blobs. The envelope
  carries sender, file names, sizes and types, so the relay sees only sizes. The sender signs the envelope
  hash with its identity key; the signature travels beside the envelope, not inside it, so the payload
  format is unchanged.

### 3.3 Offer lifecycle (enforced by the relay)

```
pending ──accept──► accepted      (recipient imported it into its own space)
   │ ├──refuse───► refused        (blobs purged at once)
   │ ├──withdraw─► withdrawn      (sender, only while pending)
   │ └──timeout──► expired        (default 7 days, blobs purged)
```

The relay enforces the transitions (it sees states, never content). `accepted` is terminal: after it,
withdrawal is refused and the sender is told "already received".

### 3.4 Sending and importing

1. Sender encrypts blobs and envelope, uploads both to the recipient's link inbox (authenticated by the
   link's pseudonymous key, no session in the recipient's space), and sees "waiting for answer".
2. Recipient devices are notified (doorbell). Any device may answer; the first answer wins and the others
   dismiss the request.
3. **Accept**: the device downloads, verifies the sender signature, re-seals the payload under the space key
   (new additive provenance field, see prerequisite) and asks the relay to **adopt** the inbox blobs into the
   new item, with no second upload. From then on pin, archive, expiry, search and history transfer apply.
4. **Refuse**: the relay purges the offer. The sender sees "not accepted" (neutral wording).

Upload happens **before** the answer (decided default): the sender may close the app, which matters on
mobile. Cost: a refused file briefly uses the recipient's quota and is stored encrypted without consent.
The alternative (offer first, upload after acceptance) requires the sender's device to stay reachable.

### 3.5 Relay changes (specified in `api-v1.md` §4.15, checked against `apps/relay`: §14.1; §13.4 supersedes the keys and limits below)

- Link registration: the recipient registers the allowed sender key per link; removal revokes at once and
  purges pending offers.
- Sender routes scoped to a link: deposit offer and blobs, read status, withdraw.
- Recipient routes: list inbox, accept (adopt blobs into an item), refuse.
- Limits: per-link quota and cap of pending offers, plus a **total cap across all links** (proposed: 5 offers and 100 MB per contact, 500 MB overall); new `rl_*` buckets keyed by link. The recipient's space
  bears the storage (`api-v1.md` §8.4), which is also the anti-abuse lever.
- Rate and quota keys must not let one person starve another (`api-v1.md` §8.5, shared limits).

## 4. Contacts people can trust

1. **Add in person, or by a live call (§13.11).** Reuse the pairing channel (`POST /v1/pairing/channels`, CPace, SAS) with a new
   purpose "contact". Identity keys travel in sealed frames using new TLV tags
   (`pairing-v1.md` §6.2: tags `0x01`-`0x7F` unknown are ignored, so this is additive). Checked (§14.1): the relay lets a
   joiner that belongs to another space claim a channel without a session; the core refuses a provisioned joiner today, so the contact
   protocol has its own joiner path and its own routes (`contacts-v1.md` §4).
2. **No discovery.** No directory, no search, no invitation by handle: nobody can message a stranger, and
   nobody can enumerate people on the relay.
3. **Safety code.** Derived from both identity keys, shown on the contact sheet, comparable in person or by
   phone. Changing it is never silent.
4. **Key change.** Revoking one of a person's devices rotates the contact identity (the revoked device held
   it). Contacts then see "Alex's safety code changed" and must re-verify. No automatic succession: a
   revocation implies suspicion.
5. **Names are local.** The contact name is chosen by the user (petname). The name the other person
   proposes is shown as "presents themselves as".
6. **Unilateral removal.** Removing or blocking a contact cuts its link at the relay and purges pending
   offers. The other side only observes "not accepted" or a delivery error.
7. **No secrets (default, to confirm).** Hidden items are not sent to contacts in the first version
   (golden rule 3 requires biometric confirmation and an explicit warning for any sharing of a secret).

## 5. Consent: the recipient decides

- Every incoming offer is a **request**. There is **no auto-accept** in this version.
- The request shows only: sender (contact name, plus the safety-code warning if it changed), number of
  files, names and sizes. **No preview and no thumbnail** before acceptance, and no parsing of the content:
  untrusted images are not decoded for someone who has not agreed.
- File names can deceive (`invoice.pdf.exe`): warn on executable types, especially on Windows.
- Actions: **Accept / Refuse / Block** (block = remove the contact).
- Anti-spam: maximum pending offers per contact; expiry of unanswered offers (7 days, relay limit is 30).
- Requests are not part of the feed. They appear in a "Requests" area with a counter; an item enters the
  feed only after acceptance.

## 6. Deletion and expiry semantics

| Action | Effect |
|---|---|
| Sender "delete everywhere" on a sent item | Today's tombstone, signed in the **sender's own space**: erases the sender's devices only. **It cannot affect the recipient**: the sender is not a member of the recipient's space and cannot sign for it. |
| Sender "withdraw" | Possible only while the offer is `pending`. The relay purges it. After acceptance the answer is "already received". |
| Recipient "delete everywhere" | Erases on the recipient's devices only. The sender is unaffected. |
| Expiry chosen at send time | **Revised in §13.8:** only a suggestion shown to the recipient at acceptance, applied if they opt in. It never erases the recipient's copy by itself. |
| "After reading" | Only meaningful after acceptance, in the recipient's space. |

Consequences for the interface: rename the scope "everywhere" to "on all my devices" on sent and received
items, and add the sentence "Alex keeps their copy" to the confirmation. A signed "please delete" request is
possible later but must never run automatically (it would let a contact erase a document the recipient
needs); at most it shows a prompt.

## 7. Privacy and threat model

| Adversary | Sees / can do | Mitigation |
|---|---|---|
| Relay or its operator | Content: nothing. Metadata: sizes, times, **which link deposits to which space**, offer states | Disclose it (`multi-person-shared-relay.md` §2). Per-link pseudonymous keys keep device identities out of the deposit |
| Unknown person on the relay | Nothing: no directory, no way to reach a space without a link | In-person link creation |
| A contact | Whatever they were sent and accepted. Can spam offers | Consent, per-link quota, pending cap, block |
| A contact's stolen device | Can deposit as that contact until the link is cut | Identity rotation on revocation, safety-code warning |
| Network | TLS metadata only | Unchanged |

No forward secrecy, as in v1 (`format-v1.md` §12): whoever gets a link key reads the link's offers still
stored.

## 8. Format, spec and compatibility

- Envelope and payload stay format 1. Frozen vectors in `spec/vectors/v1/` and `pairing-v1/` do not change.
  New statements (contact identity, link, signatures) get **new** vector files, additive.
- `audience` (`{"type":"contact","id":...}`) is used on the sender's own record only for display
  ("shared with Alex"); it is never a confidentiality boundary. It needs a spec meaning first.
- The provenance field on an accepted item must be registered in `format-v1.md` §5.4 before use.
- Deploy the relay **before** the apps, as for attachment removal (`docs/FEATURES.md` §8).
- A `capabilities` entry announces support; older devices ignore the feature and keep working.

## 9. Interface impact

### 9.1 Principle: extend the existing send screens, do not replace them

The send screens already exist on every platform and keep their structure: optional title, text or link,
attachments, the detected type with the line "Vers <devices>" (`detect_to_devices`, `fr.composer.to`), the
"Masquer le contenu" switch, the expiry chips or select, the floating bar on mobile (Coller, Joindre, Envoyer),
the "Envoyé · Annuler · Options" banner, and the share entry points (Android `ShareActivity` with
`SendOptionsSheet`, iOS `TomiShare`, Windows "Envoyer vers"). The feature adds **one section, "Destinataire"**,
built from the same widgets as the expiry section (a label plus chips on mobile, a select-like control on
Windows). Consequences:

- **No contact, no change.** With zero contacts the section is hidden and every screen is exactly today's.
- **The default is always "Mes appareils"**, and it is the only value the quick paths use (share-sheet direct
  send, Quick Settings tile, shortcuts, "Envoyer vers"). Nothing is ever pre-selected from memory.
- The existing line "Vers PC bureau, Pixel 9" becomes "Vers Léa, après son accord".
- "Masquer le contenu" is disabled for a contact (the existing `secretLocked` mechanism); "Après lecture" is
  not offered for a contact (already the rule for files); the expiry caption says it is a request.
- The "Envoyé · Annuler" window is kept. Afterwards, the delivery status is the existing card footer extended
  with "En attente de réponse", "Accepté", "Non accepté".
- New screens only where there is nothing to extend: contact list, add a contact, contact sheet, requests,
  safety-code-changed alert, plus the recipient picker for many contacts.
- Vocabulary: "Ajouter un appareil" and "Ajouter un contact" must not be confusable.

### 9.2 Many contacts

The chip row is fine up to about four contacts, so it never lists everyone:

- The row shows **Mes appareils, the 3 most recently used contacts, and a "Tous · N" chip** that opens a
  searchable picker: on Android the existing full-height `ModalBottomSheet`, on iOS a sheet with search and a
  section index, on Windows a type-ahead listbox driven by the keyboard.
- The picker orders **Récents, then A to Z** with section letters and an index rail. Choosing a row closes it,
  with no confirm button.
- **Favoris** (starred contacts, a handful) come first in the picker and in the Mac sidebar.
- The contact list has search, filters (Tous, Favoris, À revérifier), sections and the index rail.
- Requests are listed most recent first, the first expanded and the others collapsed. There is **no
  "accept all"**: acceptance is per transfer, by rule.
- System share: Android publishes at most 4 direct-share shortcuts (recent contacts, ranked by use, through
  `SharingShortcut`); iOS can use share suggestions the same way. Everything else goes through "Tomi", then
  "Options". On Windows, "Envoyer vers" only gets shortcuts for favourites.
- Limits (proposed): pending offers are capped **per contact (5 offers, 100 MB) and in total (500 MB)**, so
  many contacts cannot fill the recipient's quota.
- The relay sizing note "fewer than five spaces" (`api-v1.md` §8.5) must be revisited if a relay hosts many
  people: the shared per-IP limits, the global quota lock and `rl_global_claim` all assume a handful of spaces.

### 9.3 Per platform

| Platform | Impact |
|---|---|
| **Android** | `SendScreen`: new "Destinataire" section between the detection row and the secret switch, same `FilterChip` style as the expiry chips; "Tous · N" opens a searchable sheet. `ContactsScreen` reached from the feed's floating toolbar next to the existing Devices button, with the feed's search field and chips. Requests screen. `SendOptionsSheet` gets the same section; up to 4 direct-share shortcuts. Actions in the arrival notification; contact QR masked from capture like the pairing QR. |
| **iPhone** | `SendScreen` keeps its form, floating glass bar and `ExpiryChips`-style chips; same "Destinataire" section, and "Tous · N" opens a searchable sheet with a section index. `TomiShare` cannot open the core, so a **names-only contact cache** goes into the App Group (no keys); its `ShareSettings` gets the section, and its default send stays "Mes appareils". Notification actions. Strings in `Localizable.xcstrings`. |
| **iPad** | Already built for iPhone and iPad (`TARGETED_DEVICE_FAMILY = 1,2`) but there is **no iPad-specific layout**: only the 680 pt readable column. Contacts are the first feature that justifies a sidebar split view (list with search, filters and index rail in the middle column, contact sheet on the right), drag and drop of files onto any contact, and popover sheets. |
| **Mac** | **The macOS app exists** (`apps/apple/TomiMac`, `docs/macos-app.md`, `docs/FEATURES.md` macOS column): a **menu bar app**, a popover of about 400 × 600 pt for quick use and a full window on demand, which compile the iOS screens (`#if os(macOS)` or `Tomi/Common/Platform.swift` for what differs, `barControl()` and `screenControls()` on every toolbar item and pushed screen). There is **no sidebar** (decision A2: the iOS screen stack in a 680 pt readable column; a sidebar "can come later"). So: the contact list, a contact's sheet, requests and "Add a contact" are the iOS screens in the full window; the popover shows the "Recipient" section of the send screen and a **requests count** on the menu bar icon (the unread dot already exists); the recipient picker is a sheet with search (`⌘F` convention, no new global shortcut). Already there and reused: the Mac's camera for the QR (`QRScanner.swift`, button disabled on a Mac without one: a typed code or pasted link is the fallback, as on Windows), `TomiMacShare` (Share menu), Services, a global shortcut, windows excluded from capture while a code is shown (`CaptureShield`). Not there yet: dropping files on the menu bar icon (listed as "still to do" in `docs/macos-app.md`), so "drop onto a favourite" is only possible in the full window. The Mac mock-up predates this app: treat it as a proposal and adapt it. |
| **Windows** | `Composer.svelte`: the footer line "Vers {devices}" is replaced by a "Pour" control next to "Expiration", opening a type-ahead listbox (search field, Récents, A to Z, arrows and Enter) that fits the 380 px popover. A "Contacts" tab joins Historique, Réglages and Appareils in `HistoryView`, with search, filters and index rail; pending requests surface through a `StatusBanner`-style banner. No camera scan, so contact exchange by typed code or pasted link, like pairing. "Envoyer vers" cannot list everyone: favourites only, otherwise it opens the popover with the files attached. Toast with Accepter / Refuser. |

Mock-ups are kept out of this repository (`docs/FEATURES.md` §3), in the private archive. They cover every
platform above (Android, iPhone, share sheets, iPad, Mac, Windows) and were drawn from the existing send screens
and the charter tokens (`design/tomi/tokens.json`). They are a **design reference, not a spec**.
`docs/FEATURES.md` must get a new section in the same commit as the first behaviour change. UI strings: **English is
the reference and the fallback**, French is a translation (`AGENTS.md`, `docs/LOCALIZATION.md`); the French words of the mock-ups are the
French of keys still to be written (§14.2 point 9).

## 10. Decisions

Closed:

- Recipient consent is mandatory for every transfer.
- Deletion by the sender never reaches the recipient's copy; withdrawal only while pending.
- Contacts are added in person or by a live call, as two labelled levels (§13.11); no discovery.
- Upload happens before the answer.

Proposed defaults, **to confirm**:

1. No secrets sent to contacts in the first version. **Reopened on 2026-12-16, see §14.13** (hidden content allowed by a send of its own, files included).
2. The sender keeps a metadata-only record (name, size, status), not the file bytes.
3. One shared contact identity across a person's devices (simpler), not a key per device.
4. One recipient per send.
5. A refusal is shown to the sender as "not accepted". Whether the recipient may ignore silently is open.
6. Unanswered offers expire after 7 days.

## 11. Risks and gaps

- **No push on Android and iOS today** (`FEATURES.md` §6): a request is seen only when the app is open or
  syncing. Hence the generous expiry; push becomes much more useful.
- **Many contacts.** Every contact adds a link key distributed to all of a person's devices, a pending-offer
  budget and a row in several lists. The UI scales through recents, favourites and search (§9.2); the relay
  sizing, written for fewer than five spaces, has not been checked for more.
- The relay learns the social graph. Operators who host other people must say so.
- A refused upload briefly consumes the recipient's quota; the disk budget in
  `multi-person-shared-relay.md` §4 must be re-checked.
- Identity rotation on revocation will interrupt every contact; frequency should be low.
- End-to-end behaviour between two real clients is still unproven even without this feature
  (`FEATURES.md`, "Not validated on a device").

## 12. Suggested order

1. Spec: contact identity, link, offer lifecycle, inbox routes, new vectors; keep-unknown-fields in the core. **Done (milestone 1).**
2. Relay: link registration, inbox, adoption, limits, tests; deploy first. **Done, not deployed (milestone 2).**
3. Core: identity and link storage, contact exchange over the pairing channel, offer send/import, FFI. **Done (milestone 3, §14.7).**
4. Apps: contacts, requests, recipient chooser, statuses, notifications, `FEATURES.md`. **Under way (milestone 4: Android is done, §14.8: adapter, contacts, adding a contact, requests, sending from the send screens and the share target, sent offers in the feed and on the contact's page; remaining: Apple, Windows, and the owner decisions of §14.7).**

---

## 13. Revised model after security review

Status: **supersedes §3.2, the import part of §3.4, §4 (identity and key change) and §6 (expiry) wherever they
conflict.** An independent review (26 findings, 17 checked against `crates/core` and `apps/relay`) found holes in
the first model. Decisions taken: **per-device keys certified by the person (no shared secret across devices)**
and **files re-encrypted on acceptance**. The goal is no known compromise; §13.9 lists what is inherent and cannot
be removed.

### 13.1 Identity: per-device keys, no person-level secret

- There is no identity secret key shared by a person's devices. Each device keeps its own signing and key-agreement
  keys (the existing `sign_pk` and `kx_pk`).
- **Person root.** At contact exchange, each side pins the other's founding device certificate and `space_id`.
  The safety code is derived from the pinned roots. **Corrected by §14.2 point 1: the code has no founding certificate to present; the pin is the
  *anchor*, `(space_id, anchor_ed_pk)` of the presenting device.**
- **Device set.** A signed, versioned statement (new label, `space_id`-bound, counter `n` strictly increasing)
  lists the person's active devices. It is verified as a chain from the pinned root, like the trust store
  (`format-v1.md` §8.4). The relay stores only the latest opaque statement per link. **Corrected by §14.1 and §14.2: verified by signature
  continuity from the previously accepted set, stored once per space (at most two for the highest `n`), and it lists every member with a capability bit.**
- **Fork rule, fail closed.** Two valid statements with the same `n` mean the person's space is in conflict
  (a thief and the owner both acted). The link is suspended until a re-verification (§13.11: in person, or by live call with the full safety code).
- **New device.** *(Superseded on 2026-12-09, §14.12.)* A device added by a valid chain is shown to the contact ("Léa a un nouvel appareil"), and
  offers are encrypted to it only after the contact confirms it. Until then offers go to confirmed devices only.
- **Revocation.** The owner publishes `n+1` without the device. Contacts stop encrypting to it and reject its
  signatures. At the relay, a deposit requires a live session of the sender's own space (§13.4), so the revoked
  device is cut at once without waiting for any contact.
- **New root** (all devices lost, new space): never accepted silently; alert and re-verification (§13.11).

### 13.2 Offers: sealed per recipient device, no long-lived link key

- An offer is **not** an item and **not** under a space key. It is a new, separate "offer" format with its own
  label registry and vectors (format 1 items are untouched). The content key is sealed once per confirmed
  recipient device with the existing X25519 scheme (`format-v1.md` §7.3) and new labels.
- No link key exists, so there is nothing to distribute to new devices (the old §4 problem: item states expire
  after 45 days, pairing only provisions the current key, history transfer is optional). A device that joins
  later is simply added to the device set; it cannot read offers sealed before it existed, which is intended.
- The sender's **signature is inside the sealed payload** and covers
  `label || recipient root || offer_id || sender device || created_at || offer hash || blob list`. This binds the
  link, the recipient and the time (no replay of an old offer, no cross-link replay), and the relay cannot test it
  against candidate keys.
- The recipient keeps a **ledger of seen offer ids per link**, so a refused or expired offer cannot be
  re-presented by the relay.
- New HKDF, AAD and signing labels are registered for all of this (`format-v1.md` §4.2); deposits use their own
  signed prefix, distinct from `tomi/v1/sig/relay-auth`.

### 13.3 Files: re-encrypted on acceptance, new item built from an allowlist

- On accept, the recipient builds a **new item** with a **recipient-chosen `item_id`**. Its payload is built from an
  allowlist only: file names, sizes and a locally derived type, plus a provenance field. Everything set by the
  sender is dropped: `secret`, `read_policy`, `expires_at`, `source_device`, `audience`, `thumbnail`, `text.html`
  and every unknown field.
- File contents are streamed chunk by chunk, decrypted from the offer and **re-encrypted as ordinary attachments**
  (new `item_id`, normal upload path), as in the history transfer rule. Cost: the recipient downloads and uploads
  once, and briefly holds both copies in quota.
- The MIME type is never trusted: it is derived locally after acceptance.
- **Accept is two-phase.** `claim` (a lease, one device wins) then import, then `commit`, which marks the offer
  `accepted`, records the new `item_id` as a receipt, and purges the offer's blobs. A crash or a
  `stale_key_epoch` before `commit` lets the lease expire and the offer returns to `pending`, so the sender never
  sees "Accepté" for a file that was lost. The sender's withdrawal cannot cut in after `claim`.

### 13.4 Relay

- **Deposits are authenticated by the sender's own session** (resolved to its space, `api-v1.md` §1.4), naming the
  link. There is no pseudonymous per-link key: it bought little privacy, since the relay sees the graph and the
  timing anyway, and it cannot be cut by the sender after a theft.
- **Own budget for inboxes**, separate from the space quota: per sender space and in total, counting
  **reservations** (a declared size is reserved before any byte arrives). Reservations without an offer expire.
  A per-space quota becomes mandatory whenever the feature is on. The orphan-blob sweep (24 h) is tied to the offer
  lifetime through an `offer_id` column, so a 7-day offer keeps its files.
- Offers are listed only when all their blobs are complete. One link per peer root. One offer state machine,
  enforced by the relay, including `claim` leases.
- Separate rate-limit buckets for contact exchange and deposits, so contacts cannot starve device pairing
  (`rl_global_claim` and the two open pairing channels per space are shared today).
- **Capabilities.** The relay announces a `features` flag; recipient devices register a "contact-capable" flag with
  the link, so a sender knows whether its offer can ever be read. An offer to a person with no capable device is
  refused at once instead of expiring after 7 days.
- Removal or blocking is indistinguishable for the sender from "not accepted". Removing a contact withdraws my
  outgoing offers to it.

### 13.5 Contact exchange

- The purpose is **bound into the CPace transcript** (a new label) or uses a distinct protocol version, never a
  non-critical TLV tag: an old inviter would otherwise ignore the purpose and send `provision` (the space key) to
  another person. Critical tags (0x80 and up) only.
- A separate frame sequence **without `provision`**, and a joiner path for a device that already has a space.
- The relay must be identical on both sides; a QR naming another relay is refused.
- The pairing code is `channel-word-word`; the 6 digits are the verification code, confirmed on both sides.

### 13.6 Consent and what is parsed before it

- Before consent, the core extracts **names, sizes and count only**, from an offer envelope capped at a few KiB.
  No thumbnail, no HTML, no declared MIME type reaches the UI.
- **No "Accepter" action in any notification** (Android, iOS, Windows toast); "Refuser" at most, and only on an
  unlocked device. Notification text is generic ("Nouvelle demande") and names the contact only once unlocked.
  The warnings (executable type, safety code changed, new device) are on the request sheet and cannot be skipped.

### 13.7 Hidden content

- The core, not only the UI, **refuses to send a hidden item to a contact on every path** (share sheet, tile,
  shortcut, "Envoyer vers", forwarding an existing hidden item).
  *(Since 2026-12-17 this is the rule of the ordinary sends; a hidden send of its own exists, §14.13.)*
- On the recipient side, an offer carrying `secret: true` is rejected, not imported.
- Pending offer metadata (names) is stored sealed under the local key, never in clear in SQLite.

### 13.8 Expiry, deletion and the sender's record

- The sender's chosen expiry is **only a suggestion** shown at acceptance ("Léa propose de le garder 7 jours"),
  applied only if the recipient opts in. The default on the recipient's copy stays "Jamais". An unknown
  `read_policy` is ignored for contact offers (it is not degraded to `after_first_read`). This removes the
  contradiction with "the sender never erases the recipient's copy".
- The sender's other devices share the offer through a new **item-state type "outgoing offer"** (offer id, link,
  cached status, names), sealed in the sender's space, so any device can show the status or withdraw.
- The feed shows the **provenance field**, not the relay row's `sender_device_id`, which would display my own
  accepting device.

### 13.9 What cannot be removed (inherent, not holes)

- The relay operator sees **who deposits to whom, when, and the sizes**, and can withhold or delay offers.
- A contact who accepted a file keeps it; no deletion reaches it.
- No forward secrecy for an offer while it is stored (mitigated by per-device sealing and a 7-day lifetime).
- A device stolen **before** its revocation can read what it receives until the owner revokes it.
- Per-contact device confirmation and re-verification add friction by design.
- Verification by live call is only as strong as the recognition of the person on that call: a voice or a video
  can be imitated. This is why the level is labelled and never silent (§13.11).

### 13.10 Corrections to the first version

- "Keep unknown payload fields" is **already implemented** (`format-v1.md` §5.4.4, `Item::raw_payload`); the real
  need is the opposite filtering for contact offers (§13.3).
- `audience` has the reserved form `{"to":[{"type":...,"id":...}]}` and only `device` and `member` types
  (`format-v1.md` §5.8.1); a v1 sender must not write it, so a `contact` type needs a spec first.
- `docs/multi-person-shared-relay.md` is listed as outdated (`FEATURES.md`, open gap 28); the relay sizing must be
  rechecked from `apps/relay/src/config.rs` and `store.rs` (`max_relay_bytes` 1 GiB shared, global reservation lock).
- Item states are limited to 2,048 padded bytes (relay cap 4,096): one statement per link, never a contact list.

### 13.11 Verification levels: in person or by live call

Decision: two people who cannot meet can still add or re-verify a contact, through a live call, as a **distinct,
labelled level**.

- Each link stores a level: **"Vérifié en personne"** (QR scan, or both screens side by side) or **"Vérifié à
  distance"** (live voice or video call). The app cannot detect which happened: the user declares it at the start,
  and the label says so.
- The protocol is the same for both (CPace code, 6-digit verification code compared on both sides, double
  confirmation). What differs is the channel used to compare, which must be out of band.
- **Remote rules.** An explicit screen requires a live call before any code appears. The short code is read aloud
  and **never sent by message**: remote mode has **no share, copy or link button and no QR**. The 6 digits are compared
  aloud, and each side must hear or see the other.
- **Remote re-verification after a suspended link or a new root** (the cases where an account may be compromised)
  requires, **in addition**, the **full safety code** (5 groups of 4 digits) read aloud and compared. Comparing
  only the 6 digits is not enough there. A single mismatch means stop and do not confirm.
- The level is the one of the **latest** verification: re-verifying remotely after an in-person verification lowers
  the label to "à distance". The contact sheet always offers "Vérifier en personne" to raise it.
- The level changes nothing in the cryptography. It is information shown on the contact sheet, in lists and on
  requests ("de Léa · vérifiée à distance").

---

## 14. Revisions after reading the code (milestone 1, 2026-11-30)

Status: written with `spec/contacts-v1.md` and `spec/api-v1.md` §4.15. §13 and this section win over §1 to §12 where they conflict.
The relay (`apps/relay/src`) and the core (`crates/core/src`) **were read**; §14.1 lists what was checked. Where the code disagreed with
this document, the document changed, not the code (§14.2).

### 14.1 Every statement marked "to verify", or about the relay or core, checked against the code

| Statement of the design | Result | Where it was checked | Consequence |
|---|---|---|---|
| One database per space; no request touches two spaces | **True** | `spaces.rs` (one `Space` per database and blob folder), `api-v1.md` §1.4 rule 1 | Contacts need a bounded **exception** (`api-v1.md` §4.15.8): one contact lock, one database at a time, no nested transaction |
| A joiner that already belongs to another space can claim a channel without a session | **True for the relay, false for the core** | Relay: `routes/pairing.rs::claim` has no credential and routes by channel number. Core: `runtime/pairing/join.rs:190` refuses a provisioned device (`pairing-v1.md` §7.3 N0) | The contact protocol has its **own joiner path** in the core; the relay needs only separate routes and buckets |
| The pairing limits are shared | **True** | `pairing_max_open = 2` per space (`create`), one number pool for the relay, `rl_global_claim` is one bucket for the relay (`claim`) | Separate routes, open-channel count and buckets for contacts (§13.4 stands) |
| Item states are limited to 2 048 padded bytes (relay cap 4 096) | **True** | `format-v1.md` §8.8.2 (`k ≤ 8`), `max_item_state_bytes = 4096` | Link and outgoing-offer records are at most 2 047 bytes (`contacts-v1.md` §5); a person with more than 32 contact devices cannot be linked |
| `max_relay_bytes` is shared and reservations are serialised by one lock | **True** | `store.rs` (`Budget`, `check_quota`), `state.rs::reserve`, `spaces.rs::serialize_reservations` | Inbox bytes join the relay total and the disk guard, not the space quotas (`api-v1.md` §8.4) |
| There is no per-space quota by default | **True** | `max_space_bytes` is absent by default (`api-v1.md` §2.8) | Mandatory when the feature is on: the relay refuses to start otherwise |
| The orphan-blob sweep takes a 7-day offer's files at 24 h | **True** | `maintenance.rs`: `blobs WHERE item_id IS NULL AND transfer_id IS NULL AND last_activity <= now − blob_orphan_ttl_secs` | Inbox blobs live in their own table with their own reservation sweep; an attached blob is never swept |
| `features` flag exists | **True** | `store.rs::FEATURES`, announced in `hello` and `SpaceState` | Add `contacts` |
| Devices announce capabilities | **False**: `capabilities` is reserved and unused (`api-v1.md` §3.3, §4.3) | spec and `store.rs::DeviceRecord` | The capability is **one bit of each entry of the signed device set** (`contacts-v1.md` §3.2) |
| Unknown payload fields are kept (§13.10) | **True** | `Item::raw_payload`, `RawPayload` (`lib.rs`), `format-v1.md` §5.4.4 | The recipient item is built from an allowlist instead (`contacts-v1.md` §7.4) |
| `audience` has only `device` and `member` types | **True** | `format-v1.md` §5.8.1 | Not used; offers do not touch it |
| **The device set "is verified as a chain from the pinned founding certificate, like the trust store"** (§13.1) | **False** | `device.rs::TrustStore` is a flat `(ed → x)` map plus a revoked set; `accept_device_cert` and `accept_member_list` check and forget; a device provisioned through a `MemberList` never sees the founder's certificate; `revoke.rs` sets `sign_pk`, `kx_pk` and `certificate` of a revoked device to `NULL` | **Replaced by an anchor and signature continuity** (§14.2) |
| macOS has no target yet (§9.3) | **False** | `apps/apple/TomiMac`, `docs/macos-app.md` | §9.3 corrected |
| The relay announces `attachment_tombstones` only | **True** | `store.rs::FEATURES` | `contacts` is added next to it |
| History transfer ignores unknown index kinds | **True** | `format-v1.md` §8.7.3 | A new `contact` line kind (`contacts-v1.md` §5) |
| `docs/multi-person-shared-relay.md` is outdated | **Not re-read**; `api-v1.md` §8.4 and the code were used instead | | Sizing is in `api-v1.md` §2.8 and §8.4 |
| No push on Android and iOS (§11) | **Not checked here** (the Android push work is in another worktree) | | Re-check at milestone 4 |

### 14.2 Changes to the design

1. **Anchor instead of root** (replaces "founding device certificate", §13.1). The pin is `(space_id, anchor_ed_pk)` of the device
   that presents itself in the exchange; trust in the person's other devices is that device's trust in its own `TrustStore`; later
   statements are accepted only by **signature continuity** from the previously accepted set. If continuity is lost (all listed
   devices gone, new space), the link is suspended and re-verified as a new exchange. Fail closed, as before.
2. **The relay does not check anchors.** An earlier idea of comparing the anchor with the founder's key at the relay is impossible
   (a revoked founder is erased). The relay only compares the two halves of a link byte for byte.
3. **The device set lists every non-revoked member** with a capability bit, so any member of the space can later sign a successor.
4. **Deposits have no signature of their own** (`tomi/…/sig/deposit` of §13.2 is dropped): they are authenticated by the sender's live
   session (§13.4). The signature that matters is inside the seal.
5. **A removed or blocked contact gives the same `404` as an unknown one** at every deposit route; "recipient has no capable device"
   is the only immediate refusal and is answered **after** that uniform `404`.
6. **Nothing is downloaded before consent**: a blob is served only while the device holds the live claim lease (`api-v1.md` §4.15.4).
7. **The envelope cap is 16 KiB** (`contacts-v1.md` §6.1): 20 recipient devices at 136 bytes, a manifest of at most 12 KiB padded.
7b. **Review fixes** (same milestone): a replayed statement is judged before continuity; a statement nobody vouches for is ignored, not a
    suspension; an exchange carries a **session proof** of the anchor key; a fork heals with a higher `n` signed by a device of both
    branches; link records carry a `generation` and `removed` dominates, so a fast clock cannot un-block; answered offers synchronise as
    `OfferOutcome` records; the relay refuses deposits sealed to revoked members.
8. **Files only in v1** (the title says "files"): no text, link or hidden item in an offer.
9. **UI strings**: English is the reference and the fallback; French is a translation (`AGENTS.md`, `docs/LOCALIZATION.md`). The French
   words of §9 and of the mock-ups ("Destinataire", "Mes appareils", "Vers Léa, après son accord") are the French **translations** of English
   keys to be written at milestone 4 ("Recipient", "My devices", …).

### 14.3 Requirement to test matrix

Each line needs a positive and a negative test; milestone 1 freezes the bytes that make them checkable (`vectors/contacts-v1/`).

| # | Requirement | Vector now | Test to write | Milestone |
|---|---|---|---|---|
| 1 | Allowlist import, recipient-chosen id | `projection.json` (`hostile_manifest`, `hostile_names`) | core: import never copies `secret`, `read_policy`, `expires_at`, `source_device`, `audience`, `thumbnail`, `text.html`, unknown fields; the item id is never the offer id | 3 |
| 2 | Sender expiry never erases; unknown `read_policy` ignored | `projection.json` (`nominal`, `nominal_keep_accepted`, `hostile_manifest`) | core: no `expires_at` unless the user opted in; a bogus `read_policy` yields the default policy | 3 |
| 3 | Device set: signed, versioned, continuity, fork suspends, new device confirmed, live session | `device-set.json` | core: all cases replayed; sender seals only to confirmed capable devices. **Relay:** deposit with a revoked session fails mid-upload | 2, 3 |
| 4 | Offer format, own labels and vectors, signature inside the seal, ledger | `offer.json` | core: every case; replay of a ledger id | 3 |
| 5 | Exchange: purpose bound, no provision, critical tags, joiner with a space, same relay, old inviter | `exchange.json` | core: a `PAIR_VERSION 1` inviter fed contact frames fails at the first frame and never builds a batch; a contact machine never emits a key; a QR naming another relay is refused | 3 |
| 6 | Relay budgets, reservations, sweep, mandatory quota, buckets, complete-blob listing, one link per anchor | (none: behaviour) | relay: `api-v1.md` §11.20, one test per line, including the 24 h sweep that must spare an attached blob and the startup refusal without `max_space_bytes` | 2 |
| 7 | Atomic accept | (none: behaviour) | relay: two devices claim, lease expiry, commit without item, withdraw after claim; core: crash and `stale_key_epoch` before commit | 2, 3 |
| 8 | Generic notifications; names, sizes and count only | `names.json` | core: preview built from a 16 KiB envelope without any download; apps: no Accept action, generic text | 3, 4 |
| 9 | Hidden items refused by the core on every path (a new draft: on what the app says of it); secret offers rejected; names sealed locally | `offer.json` (`secret_true`, `secret_not_a_boolean`) | core: `secret_not_allowed` from every send entry point; pending names are not in clear in SQLite | 3 |
| 10 | Removed or blocked looks like "not accepted"; no capable device refused at once; remote mode rules | (none: behaviour) | relay: byte-identical `404`; core: remote mode exposes no copy, share or QR; remote re-verification asks for the full code | 2, 3, 4 |

### 14.4 Proposed wording for `AGENTS.md` (owner decision, not applied) — **applied on 2026-12-04, see §14.11**

Golden rule 2 ("Single user in v1. No ACLs, no effective recipient…") and the first paragraph of "The product" would need one sentence:
*"Contacts are a relation between two single-person spaces (`spec/contacts-v1.md`): an item is never addressed to a recipient inside a space,
and a contact can only deposit an offer that the recipient accepts and re-imports as an ordinary item."* The same sentence belongs in
`SECURITY.md` and in `docs/threat-model.md` (a "Contacts" section) when the feature ships. Golden rule 1 (blind relay) holds: the relay sees
the social graph, the timing and the sizes, which `api-v1.md` §1.2 now lists.

### 14.5 Numbers to confirm (proposed values)

| Number | Proposed | Where |
|---|---|---|
| Pending offers and bytes per contact | 5 offers, 100 MiB | `contact_max_pending_offers`, `contact_max_pending_bytes` |
| Pending bytes per sender space | 128 MiB, and 100 MiB of reservations without an offer (new: a quarter of the relay-wide budget, stops one sender from filling many inboxes) | `contact_sender_bytes`, `contact_sender_unattached_bytes` |
| Pending bytes per recipient | 500 MiB | `contact_inbox_bytes` |
| Relay-wide inbox bytes | 512 MiB (half of the default `max_relay_bytes`) | `contact_inbox_bytes_total` |
| Offer lifetime | 7 days | `contact_offer_ttl_secs` |
| Offer envelope cap | 16 KiB (20 recipient devices, manifest of at most 12 KiB padded) | `contact_max_envelope_bytes` |
| Claim lease | 15 minutes | `contact_claim_lease_secs` |
| Reservation without an offer | 1 hour | `contact_reservation_ttl_secs` |
| Links per space | 500 | `contact_max_links` |
| Safety code | 20 digits (about 66 bits) in 5 groups of 4 | `contacts-v1.md` §4.5 |

### 14.6 Open points for the owner

1. A device paired with "no history" used to start **without contacts** (link records travelled by item state for 45 days and by the history
   transfer only). **Decided (owner, 2026-12-04) and done:** the device that registers the new member queues the signed statement of every
   link again as an item state, whatever the answer about the history (`republish_links`, `spec/contacts-v1.md` §5). The same bytes are
   re-queued, nothing is re-signed; no history index line is involved.
2. A device-set statement is bounded at 64 devices on the wire and 32 in a link record; with `max_devices = 20` this is never reached.
3. After a crash, a **different** device that re-imports an offer can create a second copy of the files (the first one is not lost).
4. The relay's push constants: APNs gains a third fixed text key ("New request", `ios_push_request_body`); FCM is unchanged. **Done** (milestone 4, Apple commit 1: `Urgency::Request` in `apps/relay/src/push.rs`, used by the ring of a new offer, `apns.rs` and the Apple strings).
5. Sending text or links to a contact is out of v1.

### 14.7 Status after milestone 3 (core and bindings, 2026-12-01)

**Done.** The core does the whole of v1 for two people who each have a space on the same relay, and the bindings expose it:

- **Core** (`crates/core/src/runtime/contacts/`): availability of the feature (`contacts_available`), the exchange (invite or join, in
  person or remote, comparison, confirmation, re-verification), device sets (publish, refresh, continuity, fork, new devices confirmed by
  the user), contacts (list, recents, rename, favourite, block, remove), sending (`send_offer`, `send_item_to_contact`, resumable upload,
  status, withdrawal), receiving (`sync_inbox`, requests, two-phase `accept_offer`, `refuse_offer`, recovery after a crash), the records
  the person's own devices share, and the provenance of an accepted item (`item_provenance`).
- **Relay** (`apps/relay`): milestone 2, tested, **not deployed**.
- **Bindings** (`crates/core/src/ffi/contacts.rs`, UniFFI proc-macros, Kotlin and Swift): records `FfiContact`, `FfiContactDevice`,
  `FfiRequest`, `FfiRequestPreview`, `FfiRequestContact`, `FfiOutgoingOffer`, `FfiContactPrompt`, `FfiContactConfirm`, `FfiOfferDraft`,
  `FfiOfferFile`, `FfiInboxReport`, `FfiProvenance`; enums `ContactStateKind`, `VerificationLevelKind`, `ExchangePhaseKind`,
  `RequestStatusKind`, `OfferStateKind`; the object `FfiContactExchange` (blocking waits like the pairing sessions); the methods of
  `RustTomiCore`. No new error variant: every `ContactError` reaches the app as `TomiError.Crypto { code }` with its stable string.
  `FfiOfferDraft` had no `secret` field until 2026-12-16, so the core could not refuse a hidden draft made by an app; it has a mandatory
  one since (the core refuses a hidden item of the space on its own, and a new draft when the app says it is hidden). The demo core answers `contacts_unavailable` to
  every contacts call and `contacts_available()` is false there, with no fake data.
- **Not started** (as of milestone 3; Android has its list and contact sheet since milestone 4, commit 2a, and the add-a-contact flow (in person, remote, re-verification) since commit 2b, the requests screen, the generic "New request" notification and "From <contact>" on accepted items since commit 3, sending from the send screens and the sent offers in the feed since commit 4, see `docs/FEATURES.md` and 14.8): the screens of the apps (Android, iOS, macOS, Windows), the CLI, the deployment of the relay (milestone 4). The
  Android adapter (`core/Contacts*.kt`, `RealContacts`, `RealContactExchange`: the model, the errors and the threading, with no screen
  and no string) is the first commit of the Android part.

**Choices made in the bindings.**

- **Provenance** is a field of the item of the feed since milestone 4 (commit 1): `ItemView.provenance` and `FfiItem.provenance`
  (`Option<FfiProvenance>`, with a default of `None` in the bindings so that an older caller still compiles), computed when the item is
  opened for the view. The payload bytes are searched for the word `provenance` before they are parsed, so the feed pays a JSON parse only
  for the few items that may carry one. It is `None` for an unreadable item and for any item that is not an accepted offer (a hidden one says it since 2026-12-17, §14.13). The
  `Debug` of both views prints only whether there is one, never the name. `item_provenance(item_id)` stays, with the same answer, for an
  id alone. The change is additive; the `ItemView` struct literal in the tests of `apps/windows/src-tauri/src/real_core.rs` gets
  `provenance: None`.
- **Sent offers in the feed, and clearing them** (milestone 4, commit 1b). The apps will show the offers this person sent
  (`list_outgoing_offers`) in a section of the feed and on the contact's page, each with its state (the Android screens are built since commit 4, §14.8), so
  finished ones must be clearable or old cards pile up. The Android adapter has it as `ContactsCore.dismissOffer` (a failed call is
  `ContactFailure.NotFinished` for `offer_not_finished`). `dismiss_outgoing_offer(offer_id)` (engine and bindings) clears one **from the list of this device**:
  - Allowed on a finished offer only (`accepted`, `not_accepted`, `withdrawn`, `failed`). An offer still `uploading` or `pending`
    is `offer_not_finished` (the sender withdraws it first), and so is a `withdrawn` one whose withdrawal this device has not settled at
    the relay yet (the next sync does it): dropping the marker earlier would leave the offer open at the relay. **The views say it in advance**: the
    offer carries `dismissable` (`OutgoingOfferView.dismissable`, `FfiOutgoingOffer.dismissable`, `OutgoingOffer.dismissable` in the Android adapter;
    additive, `true` for a caller built before it), false for `uploading`, `pending` and for a `withdrawn` offer whose staging marker this device still
    holds, true otherwise: the same rule as the refusal. An app offers "Clear" only when it is true and shows an unsettled withdrawal as "being
    withdrawn" (Android: "Being withdrawn", no button). The settling runs only on a relay that offers contacts, so on a relay without them such an offer
    stays blocked until the relay does. An unknown id is `offer_not_found`. Clearing twice is `Ok` while the tombstone exists (30 days
    after the clearing), then `offer_not_found`.
  - **It never leaves the device.** No relay call, no record, nothing for the recipient: the recipient's request and item are never
    touched (the sender never deletes the recipient's copy, §7.5 of the spec). What the device still held for the offer (names, sizes, last
    record, file keys, envelope, blob ids, recipient keys, staged files) is released.
  - **Multi-device: local, by a tombstone.** `OutgoingOffer` records are item states every device merges, so deleting the row would let
    the next record of a sibling (or an event replayed) create it again. The row therefore stays, stripped, with a marker sealed with it
    (a section of the sealed part, so the table and the schema v5 do not change and an existing v5 database opens as it is): ids, link,
    state in the clear, and the time of the clearing (never earlier than the offer's own), nothing else. A merge finds it and does nothing,
    whatever the record says; every list and read treats it as absent; the 30-day prune of ended offers forgets it 30 days after the
    clearing. Each device clears its own list. Syncing the clearing would need a
    third kind of record (a new item-state type or a state code of `OutgoingOffer`, hence a format change and new vectors); it is not done in
    v1, and is the way to go if the owner wants a list shared across devices.
- **Order of the checks in the send calls** (what the engine does, so what an app can see):
  - `send_item_to_contact`: the item is hidden (`secret_not_allowed`, the row and then the sealed item), then not readable
    (`invalid_input`), then not files only (`offer_files_only`); then the relay offers contacts (`contacts_unavailable`); then the contact
    (`not_accepted`, `contact_suspended`, `no_confirmed_recipient`...); then the files themselves (`invalid_input` when one is gone).
  - `send_offer`: a hidden draft, then any path inside the store's `files/` tree (both `secret_not_allowed`, with no relay and no file read);
    then the relay offers contacts (`contacts_unavailable`); then the metadata of each file (`invalid_input` when unreadable); then the
    contact and the limits (`not_accepted`, `offer_too_large`, `offer_limit`, `inbox_full`...).

  - `send_hidden_item_to_contact`, `send_hidden_offer` (§14.13): an item or a draft that is not hidden is `invalid_input`, "after reading"
    `secret_not_allowed`, then as above; a contact with no device that reads a hidden offer is `hidden_not_supported`, before any upload.

  So on a relay without the feature, `send_item_to_contact` can answer `offer_files_only` or `secret_not_allowed`, and `send_offer`
  `secret_not_allowed`, before `contacts_unavailable`. The apps hide the feature when `contacts_available()` is false, so it is never
  reached from a screen; the demo core answers `contacts_unavailable` first.

**Owner decisions still open** (none blocks the core; each changes a document or a number):

1. **`AGENTS.md` golden rule 2 and "The product"**: apply the sentence proposed in §14.4 (and the same in `SECURITY.md` and
   `docs/threat-model.md`, a "Contacts" section) before the feature ships. **Applied on 2026-12-04 (§14.11).**
2. **The numbers of §14.5**: 5 pending offers and 100 MiB per contact, 500 MiB of pending bytes per recipient (and the relay-wide total),
   7 days of offer lifetime, the 16 KiB envelope cap. Implemented as proposed (relay defaults), still to be confirmed.
3. **History transfer**: no `{"kind":"contact", …}` line is written or read. The links reach a new device another way, whatever it
   answered about the history: the device that registers it queues the signed statements again (§14.6 item 1, `republish_links`).
4. **Text and links to a contact** stay out of v1 (§14.6 item 5): offers carry files only (`offer_files_only`).
5. **APNs "New request" text** (§14.6 item 4, `ios_push_request_body`): **done**. PR #37 was merged on 2026-12-01 and the relay now asks
   APNs for its own fixed body when a new offer rings (`Urgency::Request`; the payload is otherwise the one of an item, with no name, size or
   count; FCM and UnifiedPush treat it as `HIGH`). The key is in the 15 `tools/strings-apple/<lang>.json` and in the catalog (the same text as the
   Android `notif_request_title`). Not tried against Apple (no APNs key on a deployed relay yet).

### 14.8 Android: adding a contact, receiving and sending (milestone 4, commits 2b, 3 and 4, 2026-12-03)

The exchange is on screen on Android (`ui/contacts/ContactExchangeFlow.kt`, `AddContactViewModel.kt`, `AddContactScreen.kt`): in person or on a live call, a code shown or typed (scanned in person), the comparison of the 6 digits, and the re-verification of a link from the contact's page. What differs from the mock-ups and from the first brief, and why:

1. **Steps.** The mock-up's step 2 puts the 6 digits, the name field and the buttons on one screen. Here step 2 is the role (show my code, or enter or scan theirs, which the mock-up does not draw) and step 3 the comparison.
2. **A "live call required" screen** comes before any code in a remote exchange (`spec/contacts-v1.md` §4.6, "an explicit screen requires a live call before any code is shown"). The mock-up has the banner only.
3. **The name this person presents** is asked on its own screen the first time (the mock-ups do not draw it). It is checked like the core does: 1 to 64 characters and at most 256 bytes (UTF-8), no control character (`is_valid_presented_name`; `set_presented_name` answers `invalid_input` otherwise), not "1 to 255 bytes".
4. **Where the add action is.** The mock-up has a button in a floating toolbar that this screen does not have, and a floating button would sit over the letters rail. The action is in the top bar of the list, and a button on the empty list.
5. **The relay line** shows the relay of this device: the prompt of the core has no relay field. Both sides must use the same relay; the core refuses a code of another one (`invalid_code`).
6. **A re-verification and its contact.** The core takes no peer: it decides alone whether an exchange is a re-verification (`reverify` in the prompt) and asks for the full safety code in a remote one (`full_code_required`). The screen opened for a contact therefore uses it to title the screen, and to refuse a code of somebody else (the exchange is closed and nothing changes). Whatever the screen was opened for, the contact the code belongs to is looked up (an unknown one is simply not found) so that an existing contact keeps its name: confirming with no name, or with the name they present, would rename it. A flow opened for a contact ends as a re-verification.
7. **No paste blocking.** In a remote exchange Android gives an app no reliable way to refuse a paste into the code field. The rule is the absence of copy and share buttons, of selectable text and of any clipboard write, plus a window excluded from capture; it is not a guarantee that nobody pastes what was sent to them.
8. **Failures.** A wait that fails (expired, taken, wrong code, cancelled...) ends the attempt and closes the session again (closing is idempotent); a failure of the confirmation other than the two below ends it too. `full_code_required` leaves the exchange open and the comparison on screen. **A network failure at the confirmation does not undo it**: the core already stored this side's confirmation and sends it later, so the screen stays on "waiting for the other person" and waits for the link (`awaitDone` retries transient errors itself). While that confirmation is out, the system back is ignored (the "Cancel" and close buttons still leave). A session that the core returns after the person left is closed at once, never lost.
9. **No "verify in person" action on the contact sheet yet.** Spec §4.6 wants the sheet to always offer it, to raise a link verified remotely. It is not built: today the level is raised by adding the contact again in person (the exchange of this flow, which re-pins and takes the level of that exchange), and the hint on the comparison says so. An owner follow-up.
10. **Right to left.** Not handled: no right-to-left locale is shipped (`docs/LOCALIZATION.md`, "Not covered yet").

**Receiving (milestone 4, commit 3).** The Requests screen, the generic "New request" notification and "From <contact>" on accepted items are on Android (`ui/contacts/RequestsScreen.kt`, `RequestsViewModel.kt`, `RequestLogic.kt`, `ExecutableNames.kt`, `notify/RequestNotifier.kt`, `RequestNotifications.kt`, `RequestNotificationContent.kt`, `ui/feed/RequestsBanner.kt`, `CardSourceLogic.kt`). What it does, and what differs from the mock-ups and the spec:

11. **Consent is per transfer, and nothing is shown before it but names, sizes and the count.** The requests are listed newest first, the first pending one expanded, the others collapsed (one tap expands another). A card has the sender (the name this person gave them, or "Unknown sender"), the level (always spelled out), the file names with their sizes, the count and the total, when it came and how long it lives, then Refuse, Accept and "Block <name>". There is no "accept all", no auto-accept, no preview and no thumbnail, and nothing is decoded: a test reads the sources to keep it so (`RequestsSourceTest`). Accept is off while another device accepts (a note says so), while this device imports, while a call of the screen runs, for a suspended contact (a note says so) and for a request that could not be attributed to a contact (`spec/contacts-v1.md` 7.3: a safety net, the core refuses it already). A request another device is accepting (`offer_claimed`) keeps its card and says so; a network failure leaves it pending again (the core already released the claim and left nothing behind); a transfer that ended meanwhile reads "already over" (the recipient's words, not the sender's "Not accepted").
12. **The keep option.** "Keep them for N only" is shown only when the sender suggested a keep time, is **unticked by default**, and is handed to the core as `keep` only when ticked AND suggested: the default copy never expires, and a stale tick never becomes an expiry. The mock-up draws a switch, and so does the screen.
13. **Warnings that cannot be dismissed.** *(The new-device warning is gone since 2026-12-09, §14.12.)* A new device of the contact that nobody confirmed (`RequestSender.fromNewDevice`), a program or script among the files, and an unknown sender (a request the core refused before its signature verified; it is normally listed as answered, never pending). They sit on the same card as the buttons, with no way to dismiss or skip them; a collapsed card shows only a warning mark. **The "program" heuristic (`ExecutableNames.isExecutable`) exists on Android, since Apple commit 5 on Apple (§14.9 item 23) and since Windows commit 4 on Windows (§14.10 item 30).** It is computed by each app from the sanitised names (`spec/contacts-v1.md` 7.1), and `AGENTS.md` ("Duplicated on purpose") wants it aligned: **Apple (`apps/apple/Packages/TomiKit`) and Windows (`apps/windows/src-tauri/src/executable_names.rs`) have it too**, with the same list (exe, msi, msix, bat, cmd, com, scr, pif, ps1, vbs, vbe, js, jse, wsf, wsh, hta, cpl, jar, apk, aab, xapk, app, dmg, pkg, sh, command, lnk, reg, appimage, deb, rpm, run, iso, msp, mst, appx, appxbundle, msixbundle, scf, url, inf, psm1, psd1, ps1xml, vb, wsc, gadget, application, xbap, chm, xll, settingcontent-ms, jnlp, mjs, py, pyw, pl, rb, bash, zsh, csh, ksh, desktop, ipa, workflow, img, vhd, vhdx), the same rule (only the LAST extension counts, case-insensitive, trailing spaces and dots ignored, so `invoice.pdf.exe` warns and `x.tar.gz` does not) and the same cases in their own test suites (`ExecutableNamesTest` is the reference).
14. **Answered requests.** Accepted, refused, expired and refused automatically, newest first, in an "Answered" section with "Clear" (`dismiss_request`: local). Every automatic refusal (`offer_stale`, `offer_malformed`, `offer_sender_unknown`...) reads one line, "refused automatically: it could not be verified", because the reason is not something the person can act on and the sender, the relay or this device's clock may be at fault; a hidden item (`offer_secret_refused`) reads its own line ("hidden content is never accepted"). A local refusal with **no reason** is what removing or blocking a contact leaves behind (`close_requests_of`), so it reads "Refused", not "could not be verified". The preview is dropped by the core once a request is answered, so an answered card shows no file name.
15. **Block = refuse, then block.** The refusal comes first so that the sender reads "not accepted" even if the block cannot reach the relay (`block_contact` sets its flag first and may fail on the network, leaving the contact listed as blocked: blocking again from its page retries). A refusal that fails does not keep the block from going through, because removing the link closes the request all the same. The button asks for a confirmation (the words of the contact's page). The mock-up has the link but no confirmation.
16. **The notification.** One generic "New request" (title) with "Open Tomi to see it" (text), from string resources only: `RequestNotificationSink.show()` takes no argument, so there is nothing to put in it, and the lock screen shows the same two lines. It never names the contact, a file, a size or a count and **never has a button**. `spec/contacts-v1.md` 7.2 allows a "Refuse" on an unlocked device: it is **not offered**, because an answer given from a notification would skip the warnings of the card. Channel `contact_requests` (default importance, private on the lock screen, no badge), one fixed notification id (a second request refreshes it, it never stacks or says how many). `RequestNotifier` follows the requests the core holds: the first emission is history (it posts nothing and completes `awaitPrimed`), then a request id that was not in the previous emission and is pending, while the app is not on screen, posts once; it is taken down when no request is pending and each time the app comes on screen, and the emission where `contacts.available` turns on (the list that was already held shows up) is a new baseline, not news. A wake-up that starts the process also waits for it to be primed, and the count of new requests the sync reported (`TomiCore.sync` now returns a `SyncReport`, `FfiSyncReport.new_requests`) is handed to it too, for a process with no collector yet (it only posts if a request is still pending when the list is read again). Nothing is posted in the demo. The tap is an explicit intent to the main activity with the action `eu.shaffe.tomi.action.OPEN_REQUESTS`; `DeepLink.Requests` exists only for that action and is never parsed from a URI (the activity is exported: any app can send that action, which only navigates). No change to `PushManager`: the relay rings contact-capable devices with the same constant payload (`docs/push-android.md` 5).
17. **"From <contact>" on items.** The accepted item is an ordinary item of the space. Its source device is the device that accepted it, so on that device the feed called it "sent from this phone" and "Sent": the card now says "From Léa" when the item has a provenance (the name this person gave the contact when they accepted, which does not follow a rename), its delivery state is "Received" (unless a delivery failed or expired, which still shows), the detail screen shows the level and the day it was accepted, and the search finds it by that name (a hidden item has no provenance and is still searched by its device only). On the person's other devices it is an incoming item from the accepting device and is announced like any other.
18. **What is not built.** Opening the accepted item from the "Answered" card; a pull to refresh or a read of the inbox when the screen opens (the doorbell and the wake-up already sync); the mock-up's file-type label next to a program ("Programme (.exe)"; the card shows a warning mark and the warning text instead); one list with dividers (each request is its own card, which is easier to read with a screen reader); "Ce n'est pas normal : suspendre le lien" (there is no core call). Right to left is not handled (item 10).

**Sending (milestone 4, commit 4, the last Android commit).** Files can be sent to a contact from the send screen, from the options of the share target and from the menu of a card, and the offers sent show in the feed (`ui/send/RecipientLogic.kt`, `RecipientPicker.kt`, `SendViewModel.kt`, `share/ShareViewModel.kt`, `send/ContactOfferCoordinator.kt`, `ContactOfferWorker.kt`, `OfferStaging.kt`, `OfferManifest.kt`, `ContactSendOutcomes.kt`, `ui/contacts/SentOfferCard.kt`, `ui/feed/SentOffersLogic.kt`). **Not tried on a device.** What it does, and what differs from the mock-ups and the first brief:

19. **One "Recipient" section** between the detection row and the "Hide content" switch of the send screen and of the options sheet of the share target. It is **hidden with no contact and while the relay does not offer contacts** (the screen is then as it always was). The default is **My devices** and nothing restores a choice from memory: a new draft, a new view model or a link that fills an empty draft starts there (after "Undo" the draft comes back with the contact it had: it was chosen a moment ago, in the same session, and is visible). **The quick paths only have the default**: the "Send" of the share sheet and the confirmation of a hidden item have no recipient at all in their state (`ShareUiState.Confirm` has none); only "Options" from the "Sent" banner, which has cancelled the first send, can choose a contact. The row is My devices, up to three contacts (the last ones sent to, then the favourites, then A to Z, until it is full; a contact chosen from the picker takes the first place) and "All · N", which opens a full-height `ModalBottomSheet` (search that ignores accents and case, My devices, Recent, Favourites, A to Z with the index rail of the list; a tap on a row picks it and closes the sheet, no confirm button). When everybody fits in the row there is no "All" chip. A suspended link, a contact with no confirmed device and a half-done block are shown disabled, with the reason in the picker. A contact that is removed, suspended or that cannot receive any more between the choice and the send is **never sent to, and nothing goes to the person's own devices instead**: the recipient goes back to My devices, the person is told, and the draft stays.
20. **Files only, never a hidden item.** With a title, a text or a link the send is blocked with a hint ("Only files can be sent to a contact..."), and with nothing attached it asks for files. While a contact is chosen the "Hide content" switch is off (with a hint) and no contact can be chosen while the content is hidden (a hidden paste under a contact turns the recipient back to My devices, and says so). In the options sheet of the share target the same holds for content that the sending app flagged as sensitive (the switch stays locked on, as in the confirmation, which hands the lock over to the sheet) and for content that only looks like a secret (`looksSecret`): no contact, whatever the switch says. **An offer is all or nothing**: when some of the shared files were left out before the sheet saw them (more than 20, or not readable: `ParsedShare.droppedStreams`), the send to a contact is blocked with a hint instead of going out partly, and so is a file that Tomi cannot copy or read when staging (`FileInvalid`, not "too large"). The files of the compose screen go through the same filter as the path of the person's own devices (`StreamPolicy.isAcceptableUri`): a file of Tomi itself, or anything that is not a content URI, stops the send. The core refuses both too (`secret_not_allowed`, `offer_files_only`): the screens only keep a person from trying. The expiry chips drop "After reading" and read as a **suggestion** ("Léa decides whether to apply this expiry"): Never sends nothing, 1 h to 30 d are sent as `keep_secs` (1 to 2 592 000), and the sender never deletes the recipient's copy.
21. **Staging and the job.** The files are copied to `cache/offer-staging/<draftId>/` with a `manifest.json` (the contact's space id, the keep time, the paths and names; read and written by hand, no JSON library). **Nothing of it goes into the data of the WorkManager job**, which only has the draft id and the deadline (WorkManager keeps it in a plain SQLite database; a test reads the source to keep it so). The job waits out what is left of the 3 s undo window itself, on the real-time clock shared with the banner, and hands the offer to `ContactsCore.sendOffer`, which reads the files before it returns and sets the contact's "last used" itself. The checks before staging (at most 32 files, 25 MiB each, 100 MiB in all; the message says "too many files, or too large" without a number, because the screens send at most 20) are **hints**; a file that the staging cannot copy stops the offer instead of being left out. **Undo before the deadline** stops the job and deletes the staging; after it the offer is the core's and "Withdraw" on its card takes it back while the recipient has not answered.
22. **The job does not retry, and never sends twice.** The core runs a send to its end and resumes an upload after a network failure; an error that leaves nothing behind is told to the person and they send again. The manifest is marked `started` before the call, so a job that is run again does not make a second offer. The call to the core and the deletion that follows run under `NonCancellable`: a job that WorkManager stops while the core has the offer still ends by deleting the files (the core reads them before it returns, and runs a send to its end). **Undo and the job cannot both win at the edge of the deadline**: one mutex makes "check `started`, then mark it" (job) and "check `started`, then delete" (Undo) one step each, and Undo answers "too late" when the marker is already set, whatever the clock says. The job needs the network, so a device that stays offline keeps the staging until it can run. **Real lifetime of the clear copies**: a draft that was NOT handed to the core lives at most 24 h (the purge of the start-up, `FileAttachmentStaging.purgeAll`, keeps one younger than that and deletes an older one); a draft marked `started` is deleted by the next start whatever its age (only a process that died inside the call can leave one, and the core has its own copy); a draft with no readable manifest was never scheduled and is deleted too; leaving the space wipes the folder and cancels the jobs (`LeftSpaceCleanup`). The purge counts the offers that were never handed over and deleted, and the feed tells the person once, after the start, "The upload was interrupted. Send the files again." (`ContactFailure.SendInterrupted`, no name). **AGENTS.md rule 3**: these are clear copies of files that are never hidden, kept at most 24 h unstarted (until the next start once started), next to the existing clear copies of `cache/outgoing/`. **`manifest.json` also sits in clear in the app-private cache for the same lifetime: the id of the contact's space, the file names and the paths.** They are not a secret's attachment, but this is a new clear copy and **the owner should confirm it**.
23. **A failure of the job** is published on a `ContactSendOutcomes` flow of the container and shown by the feed as "The files weren't sent. <reason>" (the messages of `ContactMessages`, none of which names a contact or a file). The last failure is kept until a screen has shown it, so one that happens while the feed is not on screen is not lost; only the latest is kept.
24. **The menu of a card** offers "Send to a contact" only for an item that is files and nothing else: readable, not hidden, not "After reading", with no title, text or link, and while the relay offers contacts. It opens the same picker with no My devices row and calls `ContactsCore.sendItem`; a refusal is a message that never names the contact. It is in the menu of the card and its accessibility actions, **not in the toolbar of the detail screen**. **A row of that picker sends on the first tap, with no undo window** (the choice of the row is the confirmation, and the files are already in the person's space); "Withdraw" on the card of the "Sent to contacts" section takes it back while the recipient has not answered.
25. **"Sent to contacts" in the feed** is a section between the pinned and the recent items: a card per offer (file names, "to <name>", the state, "Withdraw" and "Clear"), hidden when there is none and not shown while filtering or searching. The card is the one of the contact's sheet (`SentOfferCard`), so the wording is the same: **one "Not accepted"** for a refusal, an offer that ended, a removed or a blocked contact; "Being withdrawn" for a withdrawal the core has not settled (no button); "Withdraw" asks first (the files leave the relay and the request disappears for them) and so does "Clear", which says that the card only disappears from this device and that nothing changes for the other person (the sheet cleared at once before). With only sent cards and no item, the feed is not shown as empty.
26. **What differs from the mock-ups.** The mock-up shows a text and a file together under a contact ("Vers Léa, après son accord" with a text field filled): a title, a text or a link **blocks** the send here, as decided (files only). The picker of the mock-up has an "Ajouter" button: not built (the add action is on the list of contacts, item 4). The options sheet of the share target cannot edit a title that the other app sent as the subject of the share, so **when files come with only a subject (no text, no link) and a contact is chosen, the subject is dropped and one line says so** ("Only the files are sent; the subject stays here."; decided in the review of commit 4, the owner is told). A text or a link still blocks the send. "Sent to contacts" is a section, not a card among the items. The mock-up's "Expiré sans réponse" is "Not accepted" (the sender never learns which).
27. **Not built, and still to do.** Sending on **iOS, macOS and Windows** (the same Recipient section, the same rules duplicated in each app: the row of chips, the disabled reasons and the files-only rule are app-side, `AGENTS.md` "Duplicated on purpose"), the iPhone "New request" push text (`ios_push_request_body`, §14.7 item 5), the owner decisions of §14.7 (golden rule 2 and the sentence of §14.4, the numbers of §14.5, history transfer of contacts), the deployment of the relay, and trying the whole on two devices. Android-only: up to four direct-share shortcuts for recent contacts (`SharingShortcut`, §9.2), "Send to a contact" in the detail screen, a notification for a send that failed when the app is closed, and a retry of a job that the core refused.


### 14.9 Apple: the adapter, the list, the contact page, adding a contact, receiving and sending (milestone 4, commits 2 to 6a, 2026-12-03)

The Swift side of what Android did in its first commit: the model, the contract and the adapter of the contacts, with no screen (`apps/apple/Packages/TomiKit/Sources/TomiKit/Model/Contacts.swift`, `ContactsCore.swift`, `Logic/Contacts/ContactErrors.swift`, `Testing/FakeContactsCore.swift`; `apps/apple/Packages/TomiRuntime/Sources/TomiRuntime/RustContacts.swift`, `RustContactExchange.swift`, `ContactsMapping.swift`). **Written without a compiler** (no Xcode on the machine that wrote it): the names of the UniFFI Swift were checked against the bindings generated from the same Rust (`uniffi-bindgen generate --library` on a host build, the features of `build-core.sh`), and nothing else of it was compiled or run. It has to be built and tested on a Mac (`just apple-test`) before it is trusted. What differs from Android, and why:

1. **Observation, not flows.** Android exposes `Flow`s that re-read on every change of the core. Swift observes a state object, like `CoreState`: `ContactsState` (`available`, `contacts`, `requests`, `outgoingOffers`) is filled by `RustTomiCoreAdapter.refresh` with the rest of the feed, after every change the core announces, and again after every write of `RustContacts`, whatever its outcome. A failed read keeps the last list, as Android's `KeptList`.
2. **`TomiCore.contacts` and `TomiCore.syncReport(pushToken:)` are additive.** Both have a default (`UnavailableContacts`; the sync, then `SyncReport.none`), so no double of the tests, no preview and no other conformer changes; `sync(pushToken:)` keeps its signature and calls the report. The report is a count (`newRequests`), never a name, a file or a size, and is `.none` on the demo and outside a space.
3. **Errors.** Every call throws `ContactFailure` directly (like `PairingFailure`), with no wrapper that holds the core's error: nothing printed can carry a code of the core or a name. The conversion is `ContactErrors.failure(of:invalidInput:)` over `TomiCoreError`, the same table as Android, tested the same way.
4. **Queues.** The reads and the short writes go through the adapter's `local` queue; what waits on the relay (an exchange, a send that uploads up to 100 MiB, an acceptance, a removal) goes through a queue of its own, so that it never delays a sync or a send of the feed. A `CoreQueue` runs a call to its end even when the caller goes away, which is what Android's `toTheEnd` is for; an exchange opened for a caller that was cancelled meanwhile is closed at once. The waits of an exchange are the session's own (a wait queue and a cancel queue, a transient error is tried again after 1, 2 and 4 s), as `RustInviteSession`.
5. **The confinement rule.** A generated record prints every field, the verification code and the safety code included. `FfiContactPrompt` and the `sas` field are read in `RustContactExchange.swift` only (a test reads the sources, like Android's `UniffiConfinementTest`); only `TomiRuntime` imports the bindings; the files of the contacts do not log (`print`, `dump`, `NSLog`, `os_log`, `Logger`). Every type of the model that holds a name, a path or a code redacts its `description`, `debugDescription` and `customMirror`, so that `dump` and `String(reflecting:)` stay clean too (`ContactsRedactionTests`).
6. **`FakeContactsCore` is in the package, not in a test target.** The tests of `TomiKit`, the ones of the app and the previews all need it, and a test target cannot be imported by another. It is the port of Android's fake, with `nextFailure`, the recorded calls and the scripted exchange.
7. **Provenance.** `TomiItem.provenance` is filled from `FfiItem.provenance` (nil for any other item and for a hidden one, as the core says); the card still says "From <name>" in a later commit.
8. **What could not be checked without a compiler**: every Swift file above and its tests (syntax, types, isolation and `Sendable` checking under `SWIFT_STRICT_CONCURRENCY = targeted`, the protocol-extension defaults of `TomiCore` under `@MainActor`, the generated initialisers with their labels, `Duration` and `NSLock.withLock` availability, the source scan of the confinement test from the simulator). The tests of the adapter on the demo core need the XCFramework (`just apple-core`).

**Commit 3: the contact list and the contact page, iOS and macOS** (`apps/apple/Tomi/Features/Contacts/`, `apps/apple/Packages/TomiKit/Sources/TomiKit/Logic/Contacts/`). Written without a compiler, like commit 2. The rules are pure and in `TomiKit`, with the tests of Android ported one for one (`ContactListLogicTests`, `ContactSheetLogicTests`, `ContactsViewModelTests`): `ContactListLogic` (the accent and case insensitive search, the three filters and their counts, the letters, the recents, the index, the status line, the pending requests), `OfferCards` and `PetnameInput`, `ContactMessages` (the key of one message per `ContactFailure`), and the two view models. No string was added: every key was already in the catalog (copied from Android with commit 2). What differs from Android, and why:

9. **View models over the observed state.** `ContactsViewModel.ui` and `ContactSheetViewModel.ui` are computed from `ContactsCore.state` on each read, so a view follows every change of the core (§14.9 item 1). The actions are `async` methods (the screen wraps each in a `Task`), one at a time (`busy`); a failure is `ContactSheetFailure` (the key of its message and a sequence number, so that two failures in a row both show). The page reads the contact's devices again from `.task` (`refresh()`), silently. "Gone" needs the contact to have been listed once: that is read when the model is built and each time `ui` is read. What the screens hold (the list model, the page state, the two view models) redacts its description like the model of commit 2 (`ContactViewStateRedaction.swift`: the names and the words typed in the search are never printed), and `ContactsConfinementTests` now names the new files in its no-logging check, lets the contact page (and no other file) read `SafetyCode.groups()`, and checks that no screen of `Features/Contacts/` can copy, share or keep what it shows (no pasteboard, share sheet, text selection or saved state).
10. **Entry point and navigation.** A contacts button in the floating toolbar of the feed, next to Devices, shown only while `core.contacts.state.available` (the relay offers contacts; never in the demo). `Route.contacts` and `Route.contact(String)` are pushed on the same stack as Devices. **On the Mac the screens open in the surface the person is in** (popover or window, like Devices, whose pushed screen shows its title and back button in the bar of the popover), and not always in the full window as the brief of this commit said: a screen that opened a window would be the only one that does, and the iPad gets the iPhone stack (decision A2, no sidebar). Opening the full window from the popover first is a few lines (`MacSurfaceContext.openWindow` and `container.pendingRoute`) if the owner wants it.
11. **The safety code.** Behind "Show", with `.sensitiveScreen(codeShown)` (the capture shield of every screen that shows a secret; the whole window leaves the captures on the Mac), hidden again as soon as the scene is no longer `.active` (Android: `ON_STOP`), laid out in two lines (three groups, then two: `SafetyCodeLayout`), never copied and never selectable. The 20 digits are drawn only while shown.
12. **Left out on purpose until the commit that needs it.** The "N pending requests" row only counts (no requests screen before commit 5; it becomes a button then); "Add a contact" and "Verify again" are absent (commit 4: the screens take them as optional closures, nil hides the button); the recents section follows the same rule as Android. The index rail scrolls to the header by identifier (`ScrollViewReader`), so `ContactListModel.indexOfLetter` and `entries`, which Android's `LazyColumn` needs, are kept and tested for parity but not used by the SwiftUI list. `OfferState` became `CaseIterable` (commit 2's model) for the test that every state has its own words.
13. **What could not be checked without a compiler**: every Swift file of this commit and its tests (syntax and types; the `switch` expressions in a closure and as a value; `@Observable` with an `@ObservationIgnored` variable written by a getter; `UTF8.width`, `decomposedStringWithCanonicalMapping` and `properties.generalCategory`; the implicit member `.none` of `OfferAction`, `OfferDetail` and `ContactStatus` next to `Optional.none`; the `ForEach` over `enumerated()` with two closure parameters), and the screens themselves: the pinned section headers and `scrollTo` on a pinned header, the drag on the index rail, the alerts with a text field (rename) on macOS, the toolbar buttons in the popover (`barControl()` is on each, `screenControls()` is on the destination in `RootView`), the feedback banner over the page, the layout at a large text size, VoiceOver, and the capture shield on the page. Nobody has looked at either screen on a device or a Mac.

**Commit 4: add a contact (in person or on a live call) and verify again, iOS and macOS** (`apps/apple/Tomi/Features/Contacts/AddContactScreen.swift`, `apps/apple/Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactExchangeFlow.swift`). Written without a compiler, like commits 2 and 3. The course of the exchange is pure logic in `TomiKit` (`ContactExchangeFlow`, `AddContactState`, `AddContactMessages`, `PresentedNameInput`), with the tests of Android ported one for one (`ContactExchangeFlowTests`: the steps in order, the name asked first, the live call before any code, no QR code and no link in a remote exchange even if the session hands one out, scanning in person only, an unreadable code consumes nothing, the full safety code gate, a network failure at the confirmation counts as a confirmation, an existing contact keeps its name, a code of somebody else refused in a re-verification, leaving and going back close the session, a session that arrives late is closed, and no state prints a code or a name). `FakeContactsCore` gained `peerGate` and `doneGate` (a `FakeGate`) like Android's. No string was added: every key was already in the catalog. What differs from Android, and why:

14. **The flow is an `@Observable` object, not a view model on a coroutine scope.** The screen holds it in a `@State`; its work is `Task`s of its own, and a session is closed by a `Task` of its own too, so that closing never depends on the screen being alive (Android: `appScope`). `onDisappear` aborts the flow. Starting an exchange runs in a task that does not inherit the cancellation of the caller (Android: `NonCancellable`), and a session that comes back after the person left or went back is closed at once. The tests wait for what they expect (`eventually`) where Android's dispatcher runs everything at once.
15. **Back.** The leading button is a back button (the other screens of the entry have the same), not Android's close icon: it goes one step back, closes the camera first, and leaves from the first step. "Cancel" on the waiting screens goes one step back as on Android, and leaves while this side's confirmation is out. **On the Mac Escape does nothing on this screen** (like the invitation screen), so that it cannot drop an exchange half way; the back button does.
16. **The camera scan is on iOS and macOS, in person only.** It goes through the scanner view the pairing screen already uses (`ScannerPreview`, with `QRScanner.requestAccess()` and `QRScanner.isAvailable`; iOS has its own `QRScanner`, the Mac has `TomiMac/QRScanner.swift` with the same two answers), with no `#if os` in the screen and the same wording on both. Only Windows has no camera (it types the code). A confinement test reads the source: the screen uses no camera or vision API of its own, the scanner is only asked those two answers, and a scan is only offered in person and after a tap. (The first version of this commit kept the scan off the Mac; the owner corrected that, the Mac scanner exists.)
17. **A scanned code joins at once**, like Android and its test (`aScanInPersonJoinsLikeATypedCode`): the scan is the person's own act. The rule that a link never starts anything by itself is about a link opened from outside the app, and nothing here handles one: `RustContacts.join` is only called when the person pressed "Connect" or scanned, and the confinement tests check that no screen of `Features/Contacts/` posts a notification, reads a link (`onOpenURL`, `URL(string:)`, `tomi-share://`) or keeps what it shows.
18. **The codes and the capture shield.** The whole screen is `sensitiveScreen()` (the cover in the app switcher and while captured), and the code, its QR code, the six digits and the 20 digits are also `captureProtected()` (left out of screenshots and recordings), as the invitation screen does. No text of a code is selectable (`.textSelection(.disabled)`), none is copied or shared, nothing typed is in a saved state, and the states and the flow print redacted (`ContactViewStateRedaction.swift`, tested with `dump`).
19. **Wired.** `Route.addContact` and `Route.verifyAgain(String)`; the contacts list's "Add a contact" (top bar and empty list) and the contact page's "Verify again" take the closures that commit 3 left nil, both only while the relay offers contacts. A new contact's page replaces the screen when it is done ("Done"); a re-verification goes back to the page that asked for it. The relay line of the comparison is `core.currentRelay()` through `RelayAddress.authority`.
20. **What could not be checked without a compiler**: every Swift file of this commit and its tests (types and isolation of `ContactExchangeFlow` under `SWIFT_STRICT_CONCURRENCY = targeted`: `Task { try await make() }.value` as the non-cancellable start, the `@MainActor` closures stored in the wrapper core of the tests, `CheckedContinuation` in `FakeGate`; the timing of the `eventually` waits; `ContinuousClock.Instant` as the deadline in an `Equatable` enum; `StepLayout` with two `@ViewBuilder` closures; `@Binding` of the scan state; the source scans of the confinement tests), and the screens themselves: the steps on a device and a Mac, the camera scan and its permission prompt (on the iPhone, the iPad and the Mac), the QR code and the capture shield (`captureProtected` on the code, the QR code and the digits), the popover (an exchange left open when the popover closes is only closed when its screen disappears), the keyboard (`asciiKeyboard`, no capitalisation, no correction on the code; words capitalised nowhere, the name fields keep the default of the platform), large text sizes and VoiceOver. Nobody has gone through an exchange with two people on these apps.

**Commit 5: receiving (the Requests screen, the banner, the notification, "From <name>"), iOS and macOS** (`apps/apple/Tomi/Features/Contacts/RequestsScreen.swift`, `apps/apple/Packages/TomiKit/Sources/TomiKit/Logic/Contacts/{RequestLogic,RequestsViewModel,ExecutableNames}.swift`, `Logic/Notify/RequestNotifications.swift`, `Logic/Feed/CardSources.swift`, `apps/apple/Tomi/Notify/IncomingNotifications.swift`, `apps/apple/Tomi/App/AppContainer.swift`). Written without a compiler, like commits 2 to 4. The rules are pure and in `TomiKit`, with the tests of Android ported one for one: `ExecutableNamesTests`, `RequestLogicTests`, `RequestsViewModelTests`, `RequestNotifierStateTests` (the cases of `RequestNotifierTest` and `RequestNotificationContentTest`), `CardSourcesTests` (`ProvenanceDisplayTest`), and, in `ContactsConfinementTests`, the source scans of `RequestsSourceTest` and of the notification (no preview and no decoding of an untrusted file, no "accept all", one call that imports, no auto-accept, a warning with no button, nothing copied, shared, kept or printed; the notification takes no parameter, uses two fixed keys, registers no action and is posted from the container only; the tap sets an internal route and nothing else). No string was added: every key was already in the catalog (`requests_*`, `notif_request_*`, `source_from_contact`, `detail_from_contact`). What differs from Android, and why:

21. **One card per offer, no accept-all.** The same rules as Android: the newest pending request is expanded and the others collapsed, each answered on its own card; Accept, Refuse and Block follow `RequestLogic` (off while another device accepts, while this one imports, while a call runs, for a suspended contact, and for a request with no contact); **"Keep them for N only" is a switch that is never on by itself** (`kept` starts empty, a test checks it) and has an effect only when the sender suggested a time; **Block refuses first**, then blocks, after a confirmation. The "N pending requests" row of the contacts list is now a button, and so is the banner of the feed (`RequestsBanner`: the count, never who or what, gone once every request is answered). `Route.requests` is pushed on the same stack as the other screens, in the popover or the window on the Mac.
22. **The card follows the IPhoneDemande mock-up and the Android card** (sender and verb, "4,1 MB · 3 min ago · expires in 7 days", the level, the names and sizes of the files, the note that nothing is downloaded, the keep switch, "Accept" and "Refuse" side by side, "Block <name>" under them). The warning mark is the ochre of the charter (`TomiColor.secondary`, "what waits and needs a look", never the red of an error): the palette has no warning colour, and Android's warning is the same ochre. `requests_wants_to_send` is a plural whose count is its **first** argument (`%1$lld ... %2$@`, the name second), so that every platform picks the form from the first number (`L10n.plural`); see 28.
23. **The "this file is a program" heuristic is duplicated, on purpose** (AGENTS.md, "Duplicated on purpose"): Android `ExecutableNames.kt` (reference suite `ExecutableNamesTest.kt`), Apple `ExecutableNames.swift` (`ExecutableNamesTests.swift`, the same extension list, the same cases, the same handling of the last extension, of trailing spaces, dots, no-break and zero-width spaces, and of case, independent of the language of the device) and Windows `executable_names.rs` (its own Rust tests, §14.10 item 30). A change to the list is made in all of them in the same commit; `ExecutableNamesTests` checks the whole list by equality, like Android's, so that a difference shows. It is a hint, never a restriction.
24. **"From <name>" (`CardSources`).** An item accepted from a contact reads "From Léa" on its card (the name given when it was accepted, `source_from_contact`), whichever device made it; the detail shows "Received from Léa, accepted on <date>" and the level (`detail_from_contact`, `LevelBadge`); the search finds it by that name; it has no delivery line (`DeliveryStatus.of` returns `received` for an item with a provenance whose deliveries are all done; a failed or expired one still says so). Never for a hidden or an unreadable item.
25. **The notification.** `RequestNotifierState` (the port of `RequestNotifier`) follows the requests the core holds and decides: post (a new pending request, the app not on screen, not in the demo, not the first reading, not when contacts just turned on) or take down (nothing pending any more, or the app comes to the front). `IncomingNotifications.showRequest()` takes no parameter: title `notif_request_title`, text `notif_request_text`, the same on the lock screen, one identifier that replaces itself, no name, size or count, a category with **no action at all** (never "Accept", not even "Refuse": nothing is answered from the lock screen). The state is read in `itemsChanged` (so the Mac, whose doorbell is open, posts it too, while no surface is in use). **A sync that a push wake-up started** goes through `syncReport`: after the refresh, if `newRequests > 0`, a request is pending and the reading did not already announce, the app posts it (without its sound if the push rang), and `PushRegistration.woken` then removes the relay's alert. **Coherence with the relay's alert** (commit 13142b4): the two alerts share the collapse identifier `tomi`, so on the device the later of "New item" and "New request" replaces the other; nothing is lost, because the app finds both when it syncs and the banner and the Requests screen say what waits. A tap on the app's notification sets `pendingRoute = .requests` (an internal route, taken by the feed like the one of the devices notification; `DeepLinkParser` has no word for it, so nothing outside the app can open the screen); a tap on the relay's alert, which carries nothing, is recognised by its fixed text (`ios_push_request_body`, a push whose body is that text) and does the same, and just opens the app if the language changed since it was delivered.
26. **Not done.** No unread dot on the menu bar icon for a pending request (the icon counts items); no "open the accepted item" button on an answered card (as on Android); no extension that decrypts anything (the notification is the generic one). The mock-up's notification wording ("Nouvelle demande de fichiers / Déverrouille ton iPhone et ouvre Tomi pour y répondre.") is not the catalog's ("New request" / "Open Tomi to see it", shared with Android): the catalog keys were reused as asked, so the words differ from the mock-up.
27. **What could not be checked without a compiler**: every Swift file of this commit and its tests (the isolation of `RequestsViewModel` and its `working` set under targeted strict concurrency; `ExecutableNames` on unicode scalars (`generalCategory`, `isWhitespace`); the `SyncReport` plumbing in `runInBackground`, which now refreshes after a sync that brought a request even without a push; `UNPushNotificationTrigger` and the body comparison of `isRequestAlert`; the source scans of the confinement tests), and everything on a device: the cards, the switch, the alerts, the banner, the tap that opens the screen from a cold start (the route waits in `pendingNotification` until the core is ready), the notification itself on the lock screen (private previews, the category with no action), the replacement of the relay's alert by the app's own after a wake-up, and the Mac (popover, window, notification while no surface is in use). Nobody has received a request on these apps from another person.
28. **Plural with the count first.** The catalog is converted without `substitutions` (`strings-from-android.py`), so the form chosen for a plural is that of its first number. `requests_wants_to_send` was written with the name first and the count second, which left the form to chance on Apple; it now has the count as `%1$d` and the name as `%2$s` in the 15 languages, and the two call sites pass them in that order. A new plural keeps its count first for the same reason.

**Commit 6a: sending from the app itself (the Recipient section, the picker, the offers to a contact, "Send to a contact", "Sent to contacts"), iOS and macOS** (`apps/apple/Packages/TomiKit/Sources/TomiKit/Logic/Send/{RecipientLogic,ContactOfferCoordinator,InAppContactOfferScheduler,OfferStaging,OfferManifest,ContactSendOutcomes}.swift`, `Logic/Feed/SentOffersLogic.swift`, `apps/apple/Tomi/Features/Send/{RecipientViews,SendViewModel,SendScreen}.swift`, `apps/apple/Tomi/App/AppContainer.swift`). Written without a compiler, like commits 2 to 5. The rules, the staging, the coordinator and the job are in `TomiKit` (so that they run under `swift test` with no core framework), with the tests of Android ported: `RecipientLogicTests`, `ContactOfferCoordinatorTests`, `OfferStagingTests` (on a real folder), `SentOffersLogicTests` (with the cases of `ItemMenuLogic.canSendToContact`), `InAppContactOfferSchedulerTests`, and, in the app's tests, `SendRecipientTests` (`SendViewModelRecipientTest`); `ContactsConfinementTests` reads the sources (the job knows a draft id and a deadline and nothing else, the staging is a folder of its own outside `files/`, only the coordinator calls `sendOffer` and only after its marker). No string was added: every key was already in the catalog.

29. **What is ported, and what differs.** `Recipient`, the chip row (3 contacts, then "All · N"), the availability of a contact, `resolve` (a contact that is gone, blocked, suspended or unable to receive is "My devices", and nothing goes there instead), the rules of the form (files only, never hidden, no "After reading" for a contact, the expiry as a suggestion, the subject line) and the picker model are `RecipientLogic`, the same rules as Android, and the screens (native SwiftUI: chips in a scrolling row, a sheet with a search field, pinned letters, the index rail of the contacts list) follow the mock-ups IPhoneEnvoi and IPhoneChoisir. Not built: the "Add" button of IPhoneChoisir (adding a contact is its own screen, commit 4); drag and drop onto a contact (MacDepot, later). The rule "a subject that came with the files is dropped for a contact, with a visible line" is ported and tested (`RecipientRules.subjectDropped`, `recipient_hint_subject_dropped`), and the section shows the line, but on Android it can only happen in the options sheet of the **share target**; the send screen has a title field, which counts as text (the send is blocked with "Only files can be sent to a contact"), so on Apple no screen reaches it while the extensions stay "My devices" only (item 34).
30. **The iOS job (the hard part).** There is no WorkManager. The existing code already schedules a `BGProcessingTask` (`eu.shaffe.tomi.send`, with the network required) when something waits to be sent (`BackgroundWork.schedule(hasQueued:)`), so that is what is used, not a new one. In order: **(1)** the 3 s window and the hand-over are an in-app task per draft (`InAppContactOfferScheduler`, like `InAppSendScheduler`, with the same ~30 s of background time from UIKit so that a send still leaves when the person switches app right after "Send"): it waits out the window on the monotonic clock (the deadline of the banner), then for the network (offline: the task ends and keeps the draft; `retryNow` starts it again when the network is back), then calls `ContactOfferCoordinator.dispatch`. **(2)** At every launch the container purges the staging (`OfferStagingPurge`: a draft handed over goes whatever its age, one with no readable manifest goes, one that waits goes after 24 h and is told once as "interrupted") and then resumes the drafts that are left (`resumeContactOffers`: no window, they start at once). **(3)** With the app closed, `hasQueuedSends` counts the staged drafts, so the processing task is asked for when the app goes to the background; `runInBackground` then hands over the drafts no task of this run is on and waits for the ones that are running. Undo and the job are one check-then-act each on the main actor with no suspension point between (so exactly one wins), the marker `started` is written before the call to the core, and the call and the deletion of the staging are their own task: cancelling the caller changes nothing. **What iOS does not give**: a send that is made and the app swiped away before the window ends waits for the next launch or for the processing task, which iOS runs when it chooses (it may be long); the offer is not lost (the draft stays 24 h), and an upload the core had started resumes at the next sync, as on Android. On the Mac, which has no background task, the app is long-lived and the task of each draft is what sends.
31. **"Send to a contact" in the menu of a card.** *(The first tap no longer sends at once: superseded by §14.11.)* Offered for an item that is files and nothing else (`ContactSending.canSendItem`, the rules of the core), while the relay offers contacts. **The first tap on a contact of the picker sends, with no undo window** (the picker closes on the row, there is no confirm button, as on Android; `ContactsCore.sendItem`): the person takes the transfer back with "Withdraw" on its card while the contact has not answered. The picker of an item has no "My devices" row.
32. **"Sent to contacts".** A section of the feed between "Pinned" and "Recent" (`SentOffersLogic`, `SentOfferCard`, the card of the contact's page): not shown while filtering or searching, shown even when the feed has no item. The state, the date, "Withdraw" (asks first) and "Clear" (asks first, local to this device) are the ones of the contact's page, "Not accepted" for every offer that ended without an answer. A failed job is told once, when the feed is in front: "The files weren't sent. <reason>" (`ContactSendOutcomes`), never a name, a file or a path.
33. **AGENTS.md rule 3, owner decision to record: a clear copy in a new folder.** *(Decided on 2026-12-04: the copy is sealed, §14.11.)* The files of an offer wait, in clear, in `offer-staging/<draftId>/` of the app's private folder (not under the core's `files/`: an `OfferFile` is never a path into it; out of backups; readable after the first unlock because a background task sends from it; protection class of the app's folder) until the core has read them. This is on the same lines as Android's `cache/offer-staging` (§14.8, item 38): at most 24 h while not handed over, deleted at once when handed over or undone, wiped when the device leaves its space, purged at the next start whatever its age once handed over, never for a hidden item (it never goes to a contact). It is a second clear copy of what the person chose (the first is the copy in `PickedFiles`, which goes with the draft), **to be confirmed against rule 3 by the owner**.
34. **Owner decision still open: the share extensions stay "My devices" only in v1.** The iOS `TomiShare` extension and the Mac `Share` extension offer no recipient: a cache of the contacts in the App Group (so that an extension could list them) would put the names of the contacts in clear in a shared container, which rule 3 does not allow without a decision. So the quick paths send to the person's own devices only (`RecipientLogic.quickPath`). To decide: either keep it so, or share a minimal list some other way (a name that is sealed to the app's key like the share inbox, or an open of the app on its send screen).
35. **Other differences.** There is no content URI of another app on Apple: every file of the draft is a copy inside the app (`PickedFiles`), so Android's `StreamPolicy.isAcceptableUri` check has no counterpart (a file that cannot be read is `ContactFailure.fileInvalid`). The limits are the ones of Android (20 files on the screen, 32 and 25 MiB a file and 100 MiB in all as hints; the core enforces them). The staging copies with `FileManager` from the draft's copy (Android streams the bytes of a provider that may lie about its size) and checks the real size after.
36. **What could not be checked without a compiler**: every Swift file of this commit and its tests (the `@MainActor` isolation of the coordinator, the scheduler and the staging; `Task { await self.hand(...) }.value` as the part of the hand-over that no cancellation reaches; the timing of the `eventually` waits; `copyItem`, `.atomic` writes and `modificationDate` on a real folder; `if case` as an expression in the views; the `ForEach` of the picker groups; the source scans of the confinement tests), and everything on a device: the section, the chips and the sheet, the banner and the undo, the job when the app goes to the background right after "Send", the processing task (it runs when iOS decides, and has not been seen to run), the launch that resumes and purges, the network that comes back, and the Mac. Nobody has sent files to a contact from these apps.

### 14.10 Windows: the adapter (milestone 4, Windows commit 1, 2026-12-03)

What Android did in its first commit and Apple in its second, for `apps/windows` (Tauri and Svelte), with no screen: `src-tauri/src/contacts.rs` (the model, the `ContactsCore` trait, `ContactFailure`), `src-tauri/src/real_core/contacts.rs` (the adapter), 32 Tauri commands `contacts_*` (`commands.rs`, registered in `lib.rs`), their wrappers and types in `src/lib/api.ts`, the `contacts-changed` event, and the `error.contact_*` sentences in the 15 languages of `src/lib/i18n/` (taken from the Android strings of the same failures, so the wording agrees).

1. **Native, not UniFFI.** This client calls `tomi_core::runtime` directly (`tomi-core` with `runtime`, `http` and `demo`, no `ffi`), so there is no `ffi/contacts.rs` to call. The adapter is written over the engine (`Engine::start_contact_invite`, `list_contacts`, `send_offer`, `accept_offer`...) and does what the UniFFI layer adds for the others: the demo and a PC in no space answer `Unavailable` and nothing is made up; an offer draft says whether it is hidden (until 2026-12-16 it was always built with `secret: false`), and the copy "Open" made of a hidden file is refused; the typed code is wiped once the engine has read it; timestamps are milliseconds that saturate at `i64::MAX`.
2. **`TomiCore::contacts()`** returns a `ContactsCore` (default: `NoContacts`, for the stand-in core and the test doubles). The calls that would collide with a `TomiCore` method on `RealCore` have another name here: `list` (the contacts), `forward_item` (the files of an item of the feed).
3. **Errors.** Every call returns `ContactFailure` (like Android's `ContactException` and Apple's `ContactFailure`), never a wrapper holding the engine's error, so nothing printed can carry a code or a name. The mapping matches on the engine's `ContactError` itself (one arm per code: a code the core adds does not compile until someone decides what it means), then on the failures the exchange keeps from the pairing, the network, the relay and `Blocked`. It reaches the window as an `AppError` whose code is the sentence (`error.contact_*`) and whose `reason` is the failure's name; two failures that must read the same share a sentence (a refused offer, an offer that ended and an expired one all read "Not accepted"). A network failure and a blocked device use the sentences the app already had (`error.offline`, `error.blocked`).
4. **The exchange stays in Rust.** The window drives it with the calls of Android's `ContactExchangeSession` (`contacts_exchange_await_peer`, `..._confirm`, `..._await_done`, `..._cancel`) on an opaque id; the session, the code and the link never leave Rust but as the view the screen shows (`SecretText`, and the QR code drawn as an SVG path, never the link). One exchange runs at a time (the engine says `exchange_busy`); starting another, from another window, ends the first, whose window then reads "cancelled". The session survives a refused confirmation that leaves it usable (`full_code_required`, a name that cannot be kept) and is dropped after any other failure; quitting the app cancels it.
5. **A device of a contact is confirmed by its fingerprint.** *(Superseded on 2026-12-09, §14.12.)* Android and Apple hand the device key back to the core; here the key stays in Rust and the call names the device by the fingerprint the screen showed, found again among the contact's devices (none, or two that look alike, is refused; an already confirmed one is a no-op).
6. **The files of an offer are paths the app vouches for.** `send_to_contact` (commit 5; `contacts_send_offer` of this commit was replaced by it, so that no offer goes out without the undo window) takes `Attachment`s like `send_draft` and runs them through the same checks (`ingest::validate_attachments`: dropped, picked, staged or "sent to" paths only, read again from the disk, the limits of an item), at most 20 files; the names are the ones on the disk. The core's own store is never in the registry. **Whether a pasted image that the queue deletes after sending needs a copy of its own for an offer was settled with the sending commit: it does not, item 38** (the engine reads the files before `send_offer` returns on the other platforms, and the app here is long-lived, so no durable staging is expected).
7. **Provenance.** `Item.provenance` comes from the engine's item view (`ItemView.provenance` for the page): the name as it was when the offer was accepted, never on a hidden item (the adapter and the view both refuse it); part of what the feed compares, so a change of it is announced like any other.
8. **Events.** `contacts-changed` goes out with `space-changed` (a sync reads the inbox) and only when the relay offers contacts; every call of the adapter that changes something wakes the change stream, so the other window follows.
9. **Tests.** Redaction (`Debug` of every type that holds a name, a code or a file name); the mapping of every `ContactError`; the draft that cannot be secret; the demo, a PC in no space and a relay without the feature; the local reads and the exchange that cannot start (stub relay offering `contacts`); the confinement (only `real_core/contacts.rs` names the engine's contacts, nothing in the contacts files or commands prints or logs, the draft, the typed code and the QR link are wiped or never built another way); every command is registered, written and called by `api.ts`; the sentences exist in the 15 languages. **Not covered without a second device and a relay with contacts: the exchange itself, an offer sent and an offer accepted** (the engine has these tests; here they are not driven end to end), and `to_prompt` (the engine gives no way to build a `Sas` from outside).
10. **Next on Windows** (each commit builds and passes the tests): 2 the Contacts list and the contact page in the window (done, below); 3 adding a contact (typed code, the QR code of the inviter, the two levels, safety code, verify again) (done, below); 4 receiving (requests screen, the generic notification, "From <name>" on the item, `ExecutableNames` with the same list and cases as Android and Apple) (done, below); 5 sending (a recipient in the popover composer, "Send to a contact" in the item menu, undo, "Sent to contacts") (done, below); 6 the tray and the drop ideas (a file dropped on a contact), if the owner wants them.

**Commit 2: the list and the contact page (Windows, 2026-12-04).** The "Contacts" tab of the big window (`views/ContactsPanel.svelte`, `lib/ContactSheetView.svelte`, `lib/SentOfferCard.svelte`, `lib/contacts.svelte.ts`), the rules in `src-tauri/src/contact_view.rs`.

11. **The rules are in Rust, not in the webview.** The project has no test setup for TypeScript (`npm run check` only type-checks), and the heuristics of the Windows app already live in Rust (`detect.rs`), so `ContactListLogic`, `OfferCards` and `PetnameInput` are ported to `contact_view.rs` with the cases of the Android tests (`ContactListLogicTest`, `ContactSheetLogicTest`): the search (every word, in any order, in the name given or the name presented), the three filters and their counts (over every contact, whatever the search says), the letters (`#` last, the index rail from five letters), the recents (three, only on the full list of eight contacts or more, with no search), the status line (suspended, needs verification, new device, level), what a sent offer offers (Withdraw while it can be taken back, Clear only when the core says so, "being withdrawn" while its withdrawal is not settled). The window asks for a `ContactListView` (`contacts_list_view(filter, query)`) and a `ContactSheet` (`contacts_sheet(peer)`) and draws them. **One difference with Android:** the search drops the combining marks of the Latin, Greek and Cyrillic scripts (after an NFD decomposition by `icu_normalizer`, already in the tree through `url`), not every non-spacing mark, so a language that writes its own marks is compared as written; both the query and the names go through it.
12. **No code and no key in the list or the page.** A row has the name, the initial, the status and the favourite mark; the page has the devices as fingerprints and their kind. The safety code is read on its own (`contacts_safety_code`) when the person presses "Show", by the big window only (the popover is refused: `history_only`), after the window is set to be excluded from screen capture again; the page drops it when the window loses the focus, the session is locked, another contact is chosen, the tab is left, or after 60 s. It is shown as five groups in two lines (three, then two), cannot be selected or copied (no selection, `copy`, `cut` and the context menu are refused on it), and is never written anywhere. The `Contact` of the other commands (`contacts_list`, `contacts_get`, `contacts_recent`, `contacts_rename`...) has an empty safety code (`Contact::without_code`); the commands that bring an exchange code (`contacts_start_invite`, `contacts_join`, `contacts_exchange_view`, `contacts_exchange_await_peer`) refuse the popover too. Source tests keep this so.
13. **Screen capture.** The big window is already created with `content_protected(true)` (`SetWindowDisplayAffinity` with `WDA_EXCLUDEFROMCAPTURE`, by Tauri), like for the revealed hidden items, and `contacts_safety_code` sets it again at the point of use, as `reveal_secret` does. A window excluded from capture shows black in a screenshot: the screens were looked at in a browser instead (see below).
14. **The tab is only there when the relay offers contacts** (`contacts_list_view.available`), so the demo space of the real core, a PC in no space and a relay without the feature have no dead tab; a deep link to `contacts` falls back to the history. The count of pending requests was a count with no button until the requests screen of commit 4, where it became a row that opens that screen. ("Add a contact" and "Verify again" came with commit 3, below.)
15. **Not copied from Android:** the contact page has no "last sent" or "added on" line (the mock-up draws them, the core gives only `lastUsed` and Android does not show it either); rename is inline in the page (as the devices screen does), not a dialog; the confirmations are the existing `Dialog` (the focus starts on Cancel, Escape cancels), whose confirm button is drawn as a destructive one (a neutral one since commit 3, used for "Confirm this device"); the page of the first contact opens by itself, as there is room for it. The letters index, the arrows (Up, Down, Home and End in the list, Down from the search) and Ctrl+F are keyboard paths; every control shows the focus ring of the app.
16. **Demo mode.** *(No new device and no confirmation since 2026-12-09, §14.12.)* `fake_core/contacts.rs` is a small address book in memory (eleven fictitious contacts, one with a new device, one suspended, one to verify, five pending requests, four sent offers) for the debug demo (`TOMI_DEMO=1`): favourite, rename, confirm a device, remove, block, withdraw and clear work on it, and since commit 4 so do accepting, refusing and clearing a request (in memory, no file is made); the add flow and sending do not.
17. **What was looked at, and how.** The screens were drawn in a browser against the dev server of Vite with the Tauri side mocked by a throwaway page (the DTOs were dumped from the Rust code, so their shape is the real one), in the dark and the light theme at 1000 and 700 px: the list with Recent, letters, status lines, favourite marks and the index rail; a page with the code shown, the new device and its confirmation dialog, the sent offers; the filters; the keyboard focus ring. **Not looked at: the real window** (excluded from capture, so a screenshot is black), the tray, the keyboard in the Tauri webview, high contrast, a language other than English (the strings are the Android translations, which were not re-read here for their length on a narrow window).

**Commit 3: adding a contact and verifying again (Windows, 2026-12-04).** `src-tauri/src/add_contact.rs` (the course, with the cases of the Android `ContactExchangeFlowTest` in `add_contact/tests.rs`), the 14 commands `contacts_add_*`, `lib/AddContactPanel.svelte`, `Dialog` with a neutral confirm.

18. **The course is in Rust, and its state too.** Like the pairing (`pairing.rs`) and unlike Android, where the view model holds it: `ContactFlow` is a state machine the window drives with its clicks (`contacts_add_continue`, `..._show_code`, `..._submit_code`, `..._confirm`...) and reads as `AddContactView` (`contacts_add_state`). It is told, without a payload, when the state moved (`contacts-add-changed`, sent to the big window only), so a code never travels in an event. The same steps as Android, in the same order, with the same rules; the tests are the Android ones ported, plus the Windows ones (no scan, what the window reads, what is dropped when it leaves).
19. **What was copied on purpose.** A remote exchange never shows a QR code or a link, whatever the session says; nothing is shown or started before "I'm on a call" in a remote one; a name is asked first and sanitised (1 to 64 characters, 256 bytes, no control character); the comparison starts with the name of an existing contact and not the one they present (confirming with the latter would rename it); a flow opened to verify a contact again refuses the code of anybody else (the session is closed, nothing is confirmed, "This code belongs to someone else"); `full_code_required` keeps "Identical" off until the 20 digits are ticked, and a refusal of the core at the confirmation leaves the exchange open; **a network failure at the confirmation counts as confirmed** (the engine kept this side's confirmation and sends it later), so the flow waits for the link; any other failure ends it and closes the session; "Different" ends it with the mismatch sentence; going back, leaving and failing close the session at the relay (closing is idempotent); back is ignored while the confirmation is out; a session that comes back after the person left is closed at once.
20. **No task is aborted half way.** Android cancels its job and shields the creation with `NonCancellable`. Here nothing is aborted: every task runs to its end and a generation counter drops the answer of one that is stale, so a call that creates something at the relay (an exchange) never loses its session (a dropped future would leave the engine's one slot taken until it timed out). A wait that ends because its session was closed ends by itself (`cancelled`).
21. **The adapter had to follow Android on the transient failures (a fix to commit 1).** Android's session retries a transient failure (the network, a relay that is busy or down, a busy database) 1 s, 2 s and 4 s inside `awaitPeer` and `awaitDone`, and keeps the exchange alive after one at the confirmation. The Windows adapter did none of it (it dropped the session on a network failure at the confirmation, which made "a network failure at the confirmation counts as confirmed" untrue). `real_core/contacts.rs` now has `retrying_transient` (read between two tries, cancellation is heard within 100 ms) and keeps the session after a transient failure at the confirmation. Tested without a relay on the pure parts; **the exchange itself is still not driven end to end here**.
22. **Leaving.** The flow is ended and its codes dropped when: the screen is left (the tab, the "Cancel" and close buttons, `contacts_add_close`), the big window is destroyed (`popover.rs`), the Windows session locks, sleeps or disconnects (`session_watch`, which also closes the Hello gate) and the app quits (`RealCore::shutdown`). A lock also closes the screen in the window. Losing the focus does NOT end it: a remote exchange is made on a live call, usually in another window, with the code to read on this one. What the window typed (the name, the code, the tick) is kept in the component only, never in the browser.
23. **Only the big window, never copied or selected.** Every `contacts_add_*` command refuses the popover (`history_only`), `contacts_add_open` sets the window to be excluded from screen capture again at the point of use, and a source test keeps both. The code, the 6 digits and the 20 digits are drawn with `user-select: none` and refuse copy, cut and the context menu; they appear in the accessible name of their element (read aloud by a screen reader, like the pairing's) and in no log, no toast, no link, no clipboard. `AddState`'s `Debug` prints the shape only.
24. **No scan (no camera).** A code is typed or pasted. In person the PC shows the QR code for the other device to scan; the step to type a code has its own sentence ("Type the code they show you", the second half of Android's, in the 15 languages). No command takes a scanned code.
25. **Not ported from Android:** the line "Same relay: ..." of the comparison (the contacts of the core give no relay), and the camera permission and scanner.
26. **"Verify again"** is on the attention card of a suspended contact or one that needs verifying, and, as spec §4.6 wants for any contact, quietly beside "Show" on the contact page (Android has no such entry, §14.8 item 9); it opens the flow for that contact. **Dialog** has a `neutral` confirm (brand colour instead of red) used for "Confirm this device"; the destructive ones are unchanged.

**Commit 4: receiving (Windows, 2026-12-04).** The Requests screen (`lib/RequestsPanel.svelte`), the banner and the row that open it, "From <name>" on the item, the generic toast; the rules in `src-tauri/src/request_view.rs`, `executable_names.rs` and `request_notifier.rs`, with the cases of the Android tests (`RequestLogicTest`, `RequestsViewModelTest`, `ExecutableNamesTest`, `RequestNotifierTest`).

27. **The rules are in Rust, the page only draws.** `RequestLogic` and the view model are ported to `request_view.rs` (the same reason as item 11): the order (newest first), the first pending request expanded and the others collapsed, the warnings (unknown sender, new device, program or script) on the card with the buttons, no way to dismiss one, the status of each answered request, and what a failed call says (the recipient's point of view, not the sender's: "another device is accepting this", "this offer is no longer available"). The window reads one `RequestsView` (`contacts_requests_view`) and sends the answers (`contacts_request_accept`, `..._refuse`, `..._block`, `..._dismiss`); it never sees anything the card does not show.
28. **Consent per offer, enforced in Rust.** There is no "accept all" and no auto-accept: every card has its own buttons, and only an expanded one. The box "Keep them for N only" is shown only when the sender suggested a keep time, is **unticked by default**, and is handed to the core only when ticked AND suggested (`contacts_request_accept` drops a stale tick, so the page cannot turn a suggestion into an expiry on its own). Accept is off while another device accepts, for a suspended contact and for a request that could not be attributed to a contact. **"Block" refuses the request first**, then blocks, after a confirmation: the sender reads "not accepted" even if the block cannot reach the relay (a half-done block stays listed as blocked with a "Block" button, §14.8 item 34). Nothing is downloaded before consent and no preview or thumbnail is drawn: a card has names, sizes, the count and the total.
29. **Window only; a count for the popover.** Every command that carries a name or a request is refused to the popover (`history_only`, a source test lists them), and the four old commands that were not guarded (`contacts_requests`, `contacts_accept`, `contacts_refuse`, `contacts_dismiss_request`) are gone. The popover can ask `contacts_pending_count` (a number) and shows a line that opens the window; the banner at the top of the history and the "N pending requests" row of the contacts list open the screen. The views' `Debug` is redacted like the other types that hold a name.
30. **`ExecutableNames` in Rust, the same list and the same cases as Android and Apple** (`executable_names.rs`, AGENTS.md "Duplicated on purpose"). The list of 68 extensions is the one of `ExecutableNames.kt` and `ExecutableNames.swift`, and a test checks it by equality against a copy of the list, so a difference shows; the cases are those of `ExecutableNamesTest.kt` (the last extension only: `invoice.pdf.exe` warns, `x.tar.gz` does not; case ignored; trailing spaces, dots, no-break and zero-width spaces ignored; a bare word or a name with no extension never warns; look-alikes such as `.exec` or `.jsx` do not; the language of the PC does not change the answer) plus one test for the other invisible characters. **Differences with Android and Apple, none of which changes an answer for a name the core can send** (the core already drops control and format characters, the path characters and the spaces and dots at both ends): (a) "white space" is `char::is_whitespace` (Unicode `White_Space`) or a format character (category `Cf`), and the `Cf` table is written out by hand because the standard library has no general category; (b) Java's `isWhitespace` also counts `U+001C` to `U+001F`, which are control characters the core never lets in, so Rust does not; (c) Rust's `to_lowercase` is locale independent, like `Locale.ROOT` on Android and `lowercased()` on Apple. A name made only of an extension (`.exe`) warns on the three platforms.
31. **The notification: generic, fixed, no action.** `request_notifier.rs` decides (the cases of `RequestNotifierTest`: the first look is the history and never announces, a request already seen is never news again whatever it became, the relay turning contacts on is a new baseline, several requests at once are one announcement, and "nothing waits any more" takes the toast down); `events.rs` shows it, with the pattern of the other toasts of `notify.rs`: a fixed tag (`contact-requests`) so the toast is replaced and never stacked and can be taken back; the person's switch for notifications, nothing for a PC in no space, nothing in the demo, nothing while the person is looking at Tomi (`popover::is_user_active`: the popover shown and, if pinned, focused, or the big window focused). The text is fixed, **with no name, no size and no count** ("New request", "Open Tomi to see it"), written in the 15 `strings/*.rs` of the native toasts, and the toast has **no button**: an answer is given in the window, behind its own lock. It is posted when a sync brings a request (`follow_requests`, called by the same path as the toasts for devices and history offers), and taken down when nothing waits any more, when the Requests screen is shown (`contacts_requests_seen`) and when the big window gets the focus (`popover.rs`). A click opens the Requests screen in the big window through an internal route: `popover::open_history(.., Some("requests"))`, the name `requests` being in the allowlist of tabs of that function; it is not a `tomi-share://` link and no link can name it (`deeplink.rs` has no such route). Focus Assist is not special-cased: like the other toasts it is handed to Windows, which queues it and shows it in the action centre.
32. **"From <name>" on the item.** An accepted item is made by this device (its origin is "sent"), so the card puts the contact first on the source line ("From Léa · ...") and its delivery line reads "received" unless it failed, is queued or expired; the detail has a provenance block with the level and the day the offer was accepted (the name as it was then, §14.10 item 7), and the search finds the item by that name (`view.rs`, never for a hidden item, whose provenance is empty).
33. **What differs from Android and Apple.** The keep option is a checkbox, not a switch; the banner is on the history of the big window and not in the popover; no relay line on a card (the core gives no relay); no "Open the item" on an accepted request; the toast has no "Refuse" either; the "N pending requests" row is a row of the list; the demo address book answers requests in memory. **Not driven end to end: a toast on a PC, an offer received from a second device and accepted against a relay with contacts** (the core has those tests; here the cases are the ones above, with a fake core). The screens were drawn in a browser with the Tauri side mocked (the DTOs dumped from Rust), as in item 17: the banner, the Requests screen with an expanded card (Verified in person, the program warning, Refuse, Accept, "Block <name>"), the collapsed cards with and without a warning mark, the accepted item with "From Léa"; **not looked at: the real window (excluded from capture), the real toast, a language other than English (the strings are the Android translations)**.

**Commit 5: sending (Windows, 2026-12-04).** The Recipient control of the composer (`lib/Composer.svelte`, `lib/RecipientPicker.svelte`), "Send to a contact" in the menu of an item, the "Sent to contacts" section of the feed; the rules in `src-tauri/src/recipient.rs` (`RecipientLogic`) and `sent_offers.rs` (`SentOffersLogic`), the queue in `queue.rs`, with the cases of the Android tests (`RecipientLogicTest`, `SentOffersLogicTest`, `ItemMenuLogicTest`, `ContactOfferCoordinatorTest`).

34. **The rules are in Rust, the page only draws** (the reason of item 11). `recipient::rules` says for the chosen recipient and the form (a text or a link, files, hidden or not, a subject alone) whether the draft can go, with which hint, whether contacts can be chosen, whether the "Hide content" switch can be turned on, the expiry choices and whether they are a suggestion; `recipient::state` also says whether the contact the person chose can still receive (a removed, blocked, suspended or not-ready contact is back to My devices, said once, and nothing is sent); `picker_model` builds the lines of the picker. Rust applies the rules again when it is asked to send (`send_to_contact`): the window is not trusted, so hidden content, a text, a link, no file, or a contact that cannot receive are refused there too, an expiry a contact is not offered is "Never", and every path must be one the app vouches for. **Not ported from Android and Apple, on purpose**: the row of three chips and its "All" chip (the Windows control is one listbox), and the two flags of a share intent (content flagged as sensitive, files left out before the screen saw them): a PC has neither, and the composer lists every file it refused. `keep_secs`, `options_for_contact` and the other expiry rules are in `expiry.rs`, with the Android cases.
35. **The control.** A button "Recipient: My devices" under the text field, opening a listbox in the composer (the popover is 380 px wide, so it is a panel, not a menu): a search field, My devices (the composer only), "Recent" (the three last sent to), "Favourites", then "All contacts · N" by letter with an index rail from five letters; Up, Down, Home, End, Enter, Escape (which does not close the popover); a contact who cannot receive is shown with the reason ("Blocked on this device", "Link suspended", "Can't receive files yet") and cannot be picked. **Up to six contacts (2026-12-14)** the panel is the plain list, My devices then each contact once by name, with no search field, no "Recent" or "Favourites" part and no letters, and the list itself takes the keys; the line chosen carries a check mark, a click outside the panel folds it, and the names of the devices "My devices" means are written next to the button (the footer line "To {devices}" is kept only while the control is hidden). It is hidden with no contact and while the relay does not offer contacts. The popover chooses the recipient and reads **names and nothing else**: no safety code, no device, no key (the types of the picker have none, a test checks the shape that reaches the window and that the three commands carry no code).
36. **An offer is a job of the same queue as an item.** `queue.rs` waits the same 3 s, shows the same "Sending in N s · Cancel", can be cancelled in it and cleans the same copies; the job is handed to `ContactsCore::send_offer` after the delay and ends as "Sent. Waiting for their answer." (the card of "Sent to contacts" says where it stands). **All or nothing** (the cases of the Android coordinator): a file that cannot be read (gone, moved, not a regular file, not a path the app vouched for) is `FileInvalid` and refuses the whole offer, one that is too large or too many (at most 20) is `TooLarge`, and a refusal of the core is shown with its sentence, never with the name of the contact. **Not retried**: an offer that failed shows why and is sent again by the person, because its staged copies went with the failure (item 38). **Double-click safe**: the same files for the same contact, in any order, while the first is still waiting or being sent, are queued once (the first job comes back), and the button waits while its call runs. Leaving the space cancels every job and wipes `staging/` as before (`departure_host.rs`). **Undo** after the window is "too late": the sentence says to withdraw it from "Sent to contacts" while the contact has not answered.
37. **"Send to a contact" in the "⋮" menu of an item.** *(The first click no longer sends at once: superseded by §14.11.)* Offered for an item that is **files and nothing else** (no title, no text, no link), readable, not hidden and not "After reading", and only while the relay offers contacts: `view::can_send_to_contact`, the cases of Android's `ItemMenuLogicTest`; the core refuses the others anyway. It opens the picker (no My devices row) and **the first click sends, with no undo window**: the item is already in the space, the core forwards its files (`forward_item`) and the offer can be withdrawn from "Sent to contacts" until the contact answers. A second click on the same item and the same contact while the first call runs is ignored (`SendQueue::begin_forward`). The detail screen has no such entry, like Android. **Documented difference with the composer**: a send from the composer has the 3 s undo window, this one has none.
38. **The clear copy, owner decision to confirm (AGENTS.md rule 3).** The question of item 6 is settled: an offer needs **no copy of its own**. A file the person dropped, picked or sent to Tomi is read in place, once, when the core takes the offer after the 3 s window (if it was moved or deleted in those 3 s, the offer fails with `FileInvalid`), and never deleted. The only clear copy is the one that already exists for every send, the **staged copy of a pasted image** (`stage_blob`, in `staging/`, registered in `PathRegistry`, the only files the app deletes): it exists while the person composes and during the 3 s window, and it is deleted **when the core has read it, when the send is cancelled, on any failure** (the offer is not kept for a retry) and when the person removes the file or leaves the space; a crash or a kill inside that time leaves it until the next start, which wipes `staging/`. Android's `offer-staging` copy lasts longer (up to 24 h before it is handed to the core, until the next start after); nothing else is copied here and nothing longer-lived than the composer was added. To confirm with the owner: that this is acceptable as "the clear copy of a pasted image", like for an item.
39. **"Sent to contacts" in the feed.** A section after "Pinned" and before "Recent" (Android's order), in the popover and in the window, **never while the feed is filtered or searched** (the cards are not items): `sent_offers::view` gives the rows (newest first, each with the name this person gives the recipient now, or "This contact") and is empty otherwise, so no name goes to a window that does not show it. A card is the one of the page of a contact (`OfferCard::of`, `SentOfferCard.svelte` with "to Léa"): "Withdraw" while the contact has not answered, "Clear" when it is finished, both asking first, and "Clear" is **local to this device**. Since 2026-12-14 "Withdraw" is an entry of the "⋮" menu (and of the right click) and a button of the detail, no longer a button on the card, where Android and Apple keep one: a card is three lines, which the popover needs. **In the popover the section is folded into one line** (2026-12-14, `FeedList` `foldSent`; the window keeps the whole section): "Sent to contacts · 2 waiting", which unfolds on a click. The line counts the offers that wait (being sent or waiting for an answer), or all of them when none waits; an offer that could not be sent is said on the line itself, in the error colour ("1 failed"), so that the fold never hides a failure. The fold is not remembered: the popover shows the section folded each time it comes up. The cards follow `contacts-changed`.
40. **What differs from Android and Apple, and what is not verified.** The control is a listbox, not chips; no relay line; the demo address book (`TOMI_DEMO=1`) takes offers in memory (nothing is sent, nothing is copied); no drag and drop onto a contact and no tray entry (not asked). **Checked in a browser** with the Tauri side mocked, at 400 px (the popover) and 1000 px: the control and its panel, the hints (approval, files only, attach files), a contact chosen then the text that blocks the send, the keys, a disabled contact, the send with its undo and the card that follows, the menu entry and its picker. **Not looked at or driven**: the real window and popover, a real offer, its withdrawal and its acceptance against a relay with contacts, the undo against the real core, a pasted image from the clipboard, a language other than English (the strings are the Android translations, not re-read for their length in a 380 px popover).

### 14.11 Owner decisions of 2026-12-04, and what they changed

Four decisions, taken from the open points of the pull request, all applied in the branch.

1. **AGENTS.md rule 3: the staged copy is sealed.** The first answer was "accept and document" (a clear copy for at most 24 h); the owner chose to
   **encrypt the copy**. The files and the manifest that wait in `offer-staging/<draft>/` are sealed under a key of the device: Android
   `StagingSeal` over the Keystore's AES-GCM (`KeyWrapper`, the key the core's wrap key already uses), Apple `ShareSeal` (the key pair of the
   app in its Keychain, `ShareInboxKey`). A file is cut in chunks of 64 KiB, each bound to the draft, its place and whether it is the last (a
   chunk moved, repeated or dropped, or a file cut at a boundary, does not open); the file names are in the sealed manifest only (`<index>.sealed`
   on the disk). The clear copy made from the picker lasts the time of the copy. At the call to the core the files are opened (`open/`) and deleted
   right after (`delete`). The purge of the start-up has no use of the key: it looks for `manifest.sealed` and the empty `started` file. Windows stages
   nothing for an offer (a file the person picked is read in place). A lost key leaves the waiting offers unreadable and never sent, with
   no message: a known gap. Written in `AGENTS.md` rule 3 and `docs/threat-model.md` ("Contacts (devices)").
2. **"Send to a contact" in the menu of a card has the 3 s undo window**, on the three apps. Android: `FeedViewModel.sendItemToContact` waits the window
   on the container's scope, the banner says "Sending…" with "Undo" (`undoItemSend`; exactly one of the end of the window and Undo wins an atomic swap);
   Apple: `ItemSendWindow` (TomiKit, tested), which also ends the double send (one send waits at a time; the picker closes on the tap); Windows: the
   forward is a job of the send queue (`JobKind::Forward`), shown in the same job bar ("Envoi dans 3 s · Annuler"), the same item to the same contact is
   not queued twice (`begin_forward` is gone). Nothing is staged while it waits (the files are the item's own).
3. **Rule 2 and the threat model** carry the sentence of §14.4 (in `AGENTS.md`, `SECURITY.md` and a "Contacts (devices)" section of the threat model).
4. **A device that joins gets the links** whatever it answered about the history (§14.6 item 1): `republish_links` re-queues the signed statements,
   unchanged, when a device registers a new member (`spec/contacts-v1.md` §5). Tested at the engine; **not tried through a real pairing**.

### 14.12 Owner decision of 2026-12-09: a contact's devices leave the UI

A contact's devices are not the user's business. The core now trusts **every** device listed by a contact's accepted device set, a new one
included: `ContactDeviceView.confirmed` (`FfiContactDevice.confirmed`) is always true, a request is never "from a new device"
(`from_new_device` always false), and `confirm_contact_device` stays in the FFI only as a no-op for older builds (the FFI shape did not change).
This supersedes §13.1 "New device", the new-device warning of §13.6 and §14.8 item 13, the "Confirm this device" of the contact pages
(§14.8, §14.9, §14.10 items 5, 12 and 16) and the device kinds of the Windows page.

On Android, Apple (iOS and macOS) and Windows:

- the contact page has **no "Devices" section** any more (no fingerprints, no "Confirmed", no "Can't receive files yet (older app)" per device,
  no "Confirm this device" and its dialog); the rest of the page is unchanged (safety code with Show and Verify again, favourite, rename,
  the sent offers, block, remove, the suspended or needs-verification card);
- the contact list has **no "New device to confirm" status**;
- the request card has **no "from a new device" warning** (only the program or script and the unknown sender warnings remain);
- the app-side plumbing is gone (`confirmDevice` of the view models and of `ContactsCore` on Android and Apple, the Tauri command
  `contacts_confirm_device`, `RequestSender.fromNewDevice` / `from_new_device`, the Windows `SheetDevice` / `DeviceKind`), and so are their
  strings in every language. The model keeps `ContactDevice` (with `confirmed` and `capable`) for the core's answers; nothing shows it.

A contact that cannot receive files (all of its devices run an older app) keeps the per-contact reason of the recipient picker; the page itself says
nothing about devices.

### 14.13 Hidden content to a contact (approved 2026-12-17)

**Status: the owner asked for the spec on 2026-12-16 and, on 2026-12-17, that it cover files too, then approved its text
(`spec/contacts-v1.md` §7.6).** The core has it, with its vectors; the three apps follow in the same release. The refusals of §13.7 stay in
force for the ordinary sends.

**The use case.** Sending a password or the photo of an identity card to a relative. A first draft allowed the password and not the card, which
would have left as an ordinary file: visible in the feed of both, with its name and its thumbnail.

**Why reopen it.** The exclusion was a proposed default ("to confirm", §4 point 7 and §10), taken when an offer carried only files. Since 2026-12-09 an
offer carries text, and the apps tell the person to turn "Hide content" off to choose a contact: the password then arrives as ordinary
text, shown in the feed, searchable and previewed in notifications. Golden rule 3 asks for an authentication before a secret is
shared, not for a ban.

**What is decided.**

1. Hidden title, text, link and **files**, together or not; an offer is hidden as a whole or not at all. "After reading" items stay refused.
2. It **arrives hidden** and stays so on all the recipient's devices. Before acceptance, the request says "Hidden content" and, for files,
   their number, their total size and the warning about a program; never a name, a type or an image.
3. The sender confirms (the contact is named) and authenticates, each time.
4. A contact whose app is too old is refused, with no unhidden fallback. The manifest fields have names of their own, so an older app
   refuses the offer rather than showing it (§6.6 of the spec).
5. The ordinary sends keep refusing hidden content. The hidden send has its own entry points, so the guards of §13.7 are kept, not relaxed.
6. The sender's record keeps no title, text, link or file name.
7. No thumbnail is made of a hidden image, on either side, as for the person's own hidden items.
8. A clear copy of a hidden file that an app can recognise (opened, or copied and pasted back) goes by the hidden send, never by the ordinary one.
9. A **file** pasted from a source that marks it sensitive turns "Hide content" on and locks it, as text does. Windows looks at the mark for
   text only today.

**What it does not do.** A photo stays in the gallery of the sender; a contact who opens the file in another app or saves it has an
ordinary copy; a file that is not marked hidden leaves as an ordinary one, and no app guesses that it is an identity card. On Windows a pasted
file waits unencrypted in the folder of pasted files until it is sent, as it does for a hidden item of one's own space.

**Alternatives set aside.** Sending the content unhidden after a confirmation (it arrives in clear); `secret: true` in the manifest (refused
by the frozen vectors); a flag beside `message` or on each file (an older app would ignore it and show the secret); hiding only some parts of an
offer (two rules on one card, and the visible part tells about the other); a new `offer_format` (heavier, for the same protection).

**Settled by the owner on 2026-12-17.**

1. **Suggested expiry.** "Never" stays preselected, as for every item (`AGENTS.md`, product decisions); the recipient decides anyway.
2. **No screen lock on the sender's device.** A hidden send is refused there: there is nothing to authenticate with.
3. **Number and total size of the files before acceptance.** Shown, because accepting means a download of up to 100 MiB that
   counts in the recipient's quota. A hidden item of one's own space shows the number only.
4. **No title or note is visible before acceptance.** The recipient sees who sends, "Hidden content" and the point above. A visible note the
   sender would write on purpose can be added later without changing the format.

**Work.** Core: manifest, bit 2, the two entry points and their bindings, sealing, preview, projection without thumbnails, sent record
without names, vectors. Apps (the three, in
the same release): confirmation and authentication, recipient rules, request card, sent card and detail, the hints that say "turn off Hide
content", strings in 15 languages. Relay: no change expected. Documents in the same commits: `AGENTS.md` rule 3 ("never a hidden item" about
`offer-staging/`), `docs/threat-model.md`, `docs/FEATURES.md`.

**Tests required**, besides the vectors (§11 of the spec): each ordinary send still refuses hidden content; no bit 2 means a refusal before any
request to the relay; nothing readable of the message, of a file or of its name in SQLite, in `outbox/`, in the staging, in the sent record, in the
preview, in logs or in `Debug`, an interrupted upload included; a build without the fields refuses the offer; the maker of thumbnails is never
called; the accepted item is hidden, not searchable and has a generic notification.
