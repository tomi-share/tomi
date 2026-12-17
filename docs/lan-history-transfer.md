# History transfer over the local network

Status: implemented in `tomi-core` (`runtime::lan_transfer`), **off by default**, not yet used by any app.

A history transfer can be large (up to 1 GiB). When both devices sit on the same network, the recipient may take the
blobs straight from the sender instead of downloading them from the relay.

## Scope

- **Only the blobs of a history transfer**: the index parts and the re-encrypted files. The same bytes the sender uploads
  to the relay, already encrypted (`format-v1.md` §8.7). Nothing else goes this way: no items, no events, no keys.
- **Strictly opportunistic.** The relay stays the source of truth: it holds every blob, the ordered log and the signed
  manifest, and it is told when the transfer ends. The sender uploads everything to it as before, so the shortcut saves
  the recipient's download, not the sender's upload. Any failure on the LAN falls back to the relay.
- **No format change**: the manifest, the index, the relay API and `spec/vectors/` are untouched. A device without this
  feature takes part in the same transfer.

## No discovery on the network

There is no mDNS and no UDP broadcast. Discovery would mean sockets listening in the background all the time (battery),
a multicast entitlement to ask Apple for on iOS, a multicast lock on Android, and it would announce to the whole network
that a Tomi device is there.

Instead the core hands out candidates and accepts them:

- `start_transfer_lan_server(transfer_id)` returns the private `ip:port` candidates of the sender;
- `set_transfer_lan_peers(transfer_id, addrs)` gives them to the recipient's import.

Carrying them from one device to the other is up to the caller, and **must go through an end-to-end encrypted channel**
(an encrypted hint, or a helper the user drives such as a code on screen): the relay never sees a local address. The core
defines no such channel yet.

The candidates are the RFC 1918 IPv4 addresses of the interfaces of the default route, found by connecting a UDP socket
(no packet is sent). The server listens on IPv4 only for now.

## Keys and framing

Only the sender and the recipient know the history key `HK` (it is sealed for the recipient in the manifest). Both ends
prove they hold it before anything is served.

```text
LK = HKDF-SHA256(salt = transfer_id (16 bytes), ikm = HK, info = "tomi/v1/hkdf/lan-transfer-session")

C -> S   "TLN1" || client_random (16)
S -> C   server_random (16)

CK = HKDF-SHA256(salt = client_random || server_random, ikm = LK, info = "tomi/v1/hkdf/lan-transfer-connection")

C -> S   frame(00)                      hello
S -> C   frame(00)                      hello, only if the client's opened
C -> S   frame(GetRange)                repeated
S -> C   frame(Data | NotFound | Error)
```

A frame is `u32be len || ciphertext`, `len <= MAX_LAN_FRAME = 2 MiB + 4096`, sealed with XChaCha20-Poly1305 under `CK`
with the AAD `"tomi/v1/aad/lan-frame"`. The 24-byte nonce is `direction (1) || counter (u64be) || zeros (15)`, with
direction `01` from the client and `02` from the server, and one counter per direction.

- Within a connection, the counter refuses a replayed, dropped or reordered frame, and the direction byte a frame sent
  back to its author.
- Across connections, `CK` changes: the counters restart at 0, so sealing under `LK` itself would reuse a nonce with the
  same key at the second connection. It also means the frames recorded on one connection are refused on another.

| Message | Plaintext |
|---|---|
| `GetRange` | `01 \|\| blob_id (16) \|\| offset (u64be) \|\| len (u32be)` |
| `Data` | `01 \|\| bytes` (1 to `min(len, 2 MiB)`) |
| `NotFound` | `02` |
| `Error` | `03` |

The recipient refuses an answer longer than what it asked.

## The server

- It serves an **explicit list** of blob ids of one transfer, each with its path: a request cannot name a file.
- It answers peers with a private, link-local or loopback address only.
- At most 2 connections at once (the others wait in the backlog), 10 s for a frame or an idle client.
- It belongs to whoever started it: it stops with `stop_transfer_lan_server`, when the transfer ends or is cancelled,
  when the recipient is revoked, when the device leaves the space, and when the engine is dropped. A recipient that never
  accepts leaves the transfer open for days: an app must stop the server when the user leaves the screen that needed it.

Someone else on the same network can see that a port is open and keep its two slots busy, which only disables the
shortcut. They learn nothing but sizes and timing of the encrypted traffic, as any observer of the network does.

## On the recipient

With `lan_transfer_enabled` and addresses set, each blob not yet complete is asked to the sender first (2 s to connect to
an address), and the download resumes from the relay at the byte where the LAN stopped. After a first failure, the rest
of that attempt uses the relay only. An index part, or a file, that does not authenticate is downloaded again from the
relay before it can make the transfer fail.

The addresses are kept in memory. With `auto_import` on, the download starts as soon as the transfer is announced, so
addresses set later only serve the blobs not yet fetched.

## The key kept by the sender

Without the LAN, the sender forgets `HK` once the manifest is signed. With `lan_transfer_enabled` it keeps it, sealed like
the recipient's, until the transfer ends. It opens nothing the sender does not already hold in its own database.

## Operating system caveats

For the apps, when they offer this:

- **Windows**: the first `TcpListener` on `0.0.0.0` raises the Windows Defender Firewall prompt. Refused, the shortcut
  silently does not work.
- **iOS / macOS**: reaching a device of the local network needs `NSLocalNetworkUsageDescription` and the user's consent.
- **Android**: the `INTERNET` permission is enough; a server in the background lasts only as long as the process does.
- A VPN or an isolated guest Wi-Fi can leave no usable address: the transfer goes through the relay.

This is why `EngineConfig::lan_transfer_enabled` is `false` by default: opening a port and dialling the local network are
things a user should choose.
