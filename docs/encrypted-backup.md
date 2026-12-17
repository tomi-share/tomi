# Portable encrypted backup, version 1

A directory holding everything one device has (items, hidden items and attached files), encrypted under a **recovery key**
that only the person holds. It is read **offline**: no relay, no paired device, no database.

- Written by `Engine::export_backup` (`crates/core/src/runtime/backup.rs`; UniFFI: `export_backup`).
- Read by `verify_backup` / `extract_backup` (`crates/core/src/backup.rs`, no cargo feature needed) and by
  `tomi backup verify|decrypt` (`crates/cli`).

It adds nothing to the protocol: the content is the history index of `spec/format-v1.md` §8.7.3, and the encryption is the
STREAM construction of §6 and §8.7.2. The relay never sees a backup.

## Layout

```
<backup>/
  manifest.json          in clear: no content, no name, no identifier of the space or of a device
  parts/part-0000.enc    the index, cut in parts (part-0001.enc, ...)
  blobs/<uuid>.enc       one per attached file
```

### `manifest.json`

```json
{
  "format": "tomi-backup",
  "version": 1,
  "backup_id": "3f1c…",
  "created_at_ms": 1797500000000,
  "part_count": 1,
  "parts": [{ "file": "parts/part-0000.enc", "nonce_prefix": "<base64, 19 bytes>" }]
}
```

| Field | Meaning |
|---|---|
| `backup_id` | Random UUID of this backup. It takes the place of the `transfer_id` of the history format. |
| `created_at_ms` | Creation time. Authenticated: the index header carries it too. |
| `parts[i].file` | Must be exactly `parts/part-<i on 4 digits>.enc`; a reader opens no other path. |
| `parts[i].nonce_prefix` | Random STREAM nonce prefix of the part. |

Unknown fields are ignored (additive changes). A reader refuses a `version` it does not know.

## Keys

- **Backup key `BK`**: 256 random bits from the OS generator, new for every backup. It encrypts the index parts only, as
  the history key `HK` does: part `i` of `n` under `BK` with the AAD of `format-v1.md` §8.7.2 for
  `(backup_id, i, n)`. Parts cannot be reordered, dropped, added or moved to another backup.
  *(Deliberate reuse of `tomi/v1/aad/history-chunk` so `HistoryPartEncryptor` stays untouched: cross-protocol confusion
  is still prevented because `BK` is a fresh random key, the index header sets `device` to all zeros and `space_id` to
  `backup_id`, and a relay transfer additionally requires a signed `HistoryTransfer` manifest.)*
- **File keys**: each file is re-encrypted under its own fresh key with the attachment STREAM (§6), bound to the item id
  and the position of the attachment. The keys are in the index.

No password, hence no key derivation function: a generated 256-bit key leaves nothing to guess, and no dependency to add.

## The index

The JSON Lines index of `format-v1.md` §8.7.3 (header, device lines, one line per item, end line), in plaintext inside the
parts, with these header values:

| Header field | Value in a backup |
|---|---|
| `transfer_id`, `space_id` | `backup_id` (the real space id is not stored) |
| `as_of_seq` | `created_at_ms` of the manifest |
| `source_device` | 32 zeros |

An item line is that of a history transfer: the item payload unchanged (unknown fields included), pin, archive and read
states, and for each file its blob id, key, nonce prefix and padded length, or `null` when the file was not available.

Each blob is padded like a file on the relay (`format-v1.md` §6.7), so that its length does not give the exact size of the
file. A reader requires exactly that length: a shorter or a longer blob is refused.

## Recovery key

256 bits written in Crockford Base32 (`0123456789ABCDEFGHJKMNPQRSTVWXYZ`), most significant bit first: 52 symbols (the
last one padded with 4 zero bits), in **13 groups of 4 symbols, each followed by a check symbol** (Luhn mod 32 over the 4):

```
XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC-XXXXC
```

When reading: case does not matter, hyphens and spaces are ignored, `O` reads as `0`, `I` and `L` as `1`. A check symbol
catches any single wrong symbol in its group and says which group. It protects against typing mistakes only; authenticity
comes from the encryption.

The key is **shown once and stored nowhere**. Without it the backup cannot be opened: there is no other way in.

## What goes in, what stays out

In: every readable item of the device, including hidden items, archived items and items still waiting to be sent; their
files (a file of the relay this device never opened is downloaded first; offline, the export fails rather than leave it
out silently).

Out:

- items whose expiry has passed; items with a later expiry are included, and **left out at extraction** once it has passed;
- removed attachments;
- items the device cannot read, and files gone everywhere or damaged on this device (both are counted in the result);
- keys, the space, the device list as a trust statement, settings and contacts. A backup is a copy of content, not of a
  device: it cannot be used to join the space. There is no restore into Tomi yet.

An "after reading" item not yet read is included: a backup keeps it although Tomi would erase it once read.

The directory is complete once `manifest.json` exists (written last, each file through a temporary name). A failed export
removes what it wrote. The destination must be empty or not exist.

## Reading

`verify` decrypts and authenticates every part and every file referenced, and writes nothing.

`decrypt` verifies first, then writes into an empty directory:

- `items.jsonl`: one JSON object per item (`id`, times, `secret`, `title`, `text`, `url`, `source_device_name`, `pinned`,
  `archived`, `read`, `files[] {name, mime, size, path}`);
- `files/`: the attached files.

**The output is in clear.** Hidden items and their files are written only with `--include-secrets`. File names come from
whoever sent the item: only their last component is used, without control or direction characters, never a reserved
Windows name, and numbered when two collide, so nothing is written outside `files/`.

## Rules for the apps

- **Ask for a fresh biometric authentication before every export** (same level as revoking a device). The core cannot tell
  who calls it, and the result holds every secret of the space.
- Show the recovery key on a screen that cannot be captured, never put it in a log, a notification, a preference or an
  unprotected clipboard, and tell the person that it cannot be recovered.
- Do not offer to save the key next to the backup.
- On the command line the key is read from a file (`--key-file PATH`) or one line of standard input (`--key-file -`),
  **never** from an argument.

## Security notes

- Whoever holds the directory sees: that it is a Tomi backup, when it was made, the number of files, their padded sizes and
  the size of the index. Nothing else.
- Whoever holds the directory **and** the key reads everything in it, hidden items included. Revoking a device or leaving
  the space changes nothing for a backup already made: it does not expire.
- A backup is not signed: it proves that its content was written by someone who had the key, not by which device.
- `manifest.json`, parts and blobs altered, missing or swapped are refused. Extra files in the directory are ignored.
