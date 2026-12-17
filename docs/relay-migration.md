# Moving a space to another relay, without pairing again

A space can change relay: a new host, a new domain, or a relay that is gone. Devices keep their keys and their
local items, and nobody pairs again. The wire contract is `spec/api-v1.md` §3.2.1 (`POST /v1/space/adopt`)
and §7.10 (the declaration and the client rules).

**State: core, FFI and relay. No application has a screen for it yet.**

## What the new relay is given

A new relay knows nothing of the space. One device recreates it there with **an installation token of that
relay** (`tomi-relay admin invite --new`), exactly as when a space is created: the space id, the key epoch,
and for each member its name, platform, public keys and a certificate, plus a member list that the device
signs. The relay checks that all of it holds together. It receives no key and no content, and stays blind.

The log of the new relay starts empty.

## The two flows

### 1. Coordinated migration (the old relay answers)

On one device, `start_relay_migration(new_url, install_token)`:

1. reads the old relay to the end (keys, members, revocations);
2. adopts the space on the new relay;
3. deposits a signed `RelayMigration` declaration, encrypted as an item-state event, on the **old** relay;
4. switches this device, and brings the new relay up to the current space key.

On every other device, the next sync reads the declaration and keeps it as **pending**
(`pending_relay_migration()`). The application shows a banner with the **whole** address of the new relay and
who declared the move. The user then confirms (`confirm_relay_migration()`) or dismisses
(`dismiss_relay_migration()`). **A device never switches by itself.**

`confirm_relay_migration()` only accepts the declaration that `pending_relay_migration()` last returned, so
what is applied is what was shown.

A failure leaves the device on the old relay. Running the same call again finishes the job, also when the
space was already created on the new relay (the token is spent, but the device logs in there).

### 2. Emergency migration (the old relay is dead or lost)

The user acts on each device:

- the first one: `switch_relay_emergency(new_url, Some(install_token))`, which adopts the space;
- the others, afterwards: `switch_relay_emergency(new_url, None)`.

Nothing is announced and nothing is verified about the address: it is what the user typed or scanned. The same
URL is accepted with a token, for a relay that lost its data.

A device paired after the last sync of the first device is not in what it adopts: it must be paired again.
Because the adopting device's certificate is self-signed during adoption, run the emergency switch first on an
up-to-date device that is **already known to every other device** (otherwise an offline device may not trust its
rotations). Note also that adopting from a stale device that missed a revocation temporarily readmits the revoked
device on the new relay until a better-informed device syncs and rotates it out again.

## Keys on the new relay

The space is recreated a few epochs behind the current one (`current − 24`, at least 1). The rotations up to
now are then deposited, with the same mechanism that repairs a relay restored from a backup (§7.5.1). This is
needed because a device only accepts the next epoch: one that had not seen the last rotations of the old relay
would otherwise never catch up. A device more than 24 rotations behind (about two years without a sync) has to
be paired again. As after a restore, one new rotation follows.

While a migration is pending, a device does not make the monthly rotation on the relay it is about to leave:
that key would not be the one the new relay has for the same epoch. A rotation owed after a removal is still
made (see below).

## Threat model

| Threat | What stops it |
|---|---|
| The old relay, or anyone on the network, redirects the devices | The declaration is encrypted under the space key and signed by a member of the `TrustStore`. The relay cannot read, forge or retarget one. |
| An old declaration is replayed to send a device back | `migration_epoch` is monotonic: a device applies only an epoch above the last one it applied. It is at least the time in seconds, so that a device which missed earlier moves still signs a later one. |
| A declaration is applied without the user noticing | Nothing moves without `confirm_relay_migration()`, on exactly the declaration that was shown. |
| A look-alike address | The application shows the whole URL, `https` only, ASCII host, no user information, in canonical form. |
| Someone holding an unlocked phone moves the space | The calling application **must require a fresh strong authentication** (biometrics, or the system password where the platform allows it) before `start`, `confirm` and `switch_relay_emergency`. The core cannot check this. |
| A revoked device declares a move | A revoked signer is refused, when the declaration is read and again when it is shown or confirmed. |
| A stranger fills a relay with the devices of others | Adoption takes an installation token of that relay, and a key or device id already known there is refused. |

Not covered: a **member** device that is compromised and not yet revoked can declare a move to a relay it
controls. That relay still reads nothing it did not already, but sees the metadata and can withhold events.
The confirmation screen, which names the declaring device and shows the address, is the defence.

The installation token is never logged and never stored; the core wipes its copies.

## What does not move

- **Contacts.** Links between spaces live on the relay, in both spaces. After a migration they must be
  **established again** (the contacts list stays on the devices, but nothing can be sent or received through
  the old links). Both people must be reachable on the same relay.
- **Items the old relay still held.** What a device had not fetched before switching stays on the old relay:
  attachments not downloaded yet, history transfers in flight. Items sent to the old relay by a device that
  has not switched yet reach only the devices still there. With a dead relay, what was never fetched is lost to
  the devices that did not have it.
- **A removal made on the old relay after the move.** It does not reach the new one: remove the device again
  after switching. The rotation it caused on the old relay also leaves the device that made it with its own
  key for that epoch: what the others sealed on the new relay at that one epoch can stay unreadable for it.
  The same holds for a device that dismissed the migration, stayed long enough to rotate, then moved by hand.
- **A device away for too long.** Past the log retention of the old relay it gets `cursor_expired` and never
  reads the declaration: use the manual switch.
- **Push registration.** Each application registers its push token on the new relay again.
- **Older versions.** A device that does not know the declaration ignores it and stays on the old relay; once
  updated it reads it (kept raw, `format-v1.md` §8.8.2).
