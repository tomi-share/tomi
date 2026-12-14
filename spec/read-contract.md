# Read state: core contract for the apps (Android, Apple, Windows)

Status: **frozen contract** for clients. Sibling of [`pin-contract.md`](pin-contract.md) and
[`archive-contract.md`](archive-contract.md).
Format and protocol: `format-v1.md` §8.11 (and §8.8.2 for the item state envelope),
`api-v1.md` §1.2, §4.8 (`POST /v1/item-states`), §7.3. Vectors: `vectors/v1/read.json`.

A space belongs to one person: **an item read on one device is read on all of them**, and it can be
marked unread again, also on all of them. Apps **never** handle the signed statement, the encrypted
envelope or the timestamp: they call the five functions below and read `read` on the item. What
counts as "seeing" an item (on screen for a moment, opened, copied) is decided by each app; the core
only records and shares the decision.

## 1. What the apps call

| Call | When | Effect |
|------|------|--------|
| `markSeen(ids)` | the cards merely **stayed on screen** (no gesture) | marks them read everywhere, in **one** decision for every 100 items, **except an item the person marked unread**; never consumes anything |
| `markRead(id)` | a **deliberate** act that is not a use of the content: a tap on the card, "Mark as read", the action of a notification | marks it read everywhere; **never consumes** anything |
| `markReadMany(ids)` | "mark all as read" | the same, in one decision for every 100 items |
| `markUnread(id)` | the person asks for it ("Mark as unread") | marks it unread everywhere |
| `consume(id)` | the person **used the content**: revealed, copied, opened, shared, saved | an "after first read" item received from another device is **erased everywhere**; any other item is marked read, as by `markRead` |

Rust core side: `Engine::mark_seen(&self, item_ids: &[String])`, `Engine::mark_read(&self, item_id: &str)`,
`Engine::mark_unread`, `Engine::mark_read_many(&self, item_ids: &[String])`, `Engine::consume`, all
`-> Result<()>`; `ItemView.read: bool`. FFI (`RustTomiCore`): `mark_seen(ids: Vec<String>)`,
`mark_read(id: String)`, `mark_unread(id: String)`, `mark_read_many(ids: Vec<String>)`,
`consume(id: String)`; `FfiItem.read: bool`.

The rule that replaces the earlier single `markRead` (which also consumed): **a card that is only
visible calls `markSeen`, a use of the content calls `consume`**, and `markRead` is for the
deliberate acts in between. An app must never call `consume`, nor `markRead`, because a card is
merely visible: `markSeen` is what keeps "Mark as unread" from being undone by the next device
that displays the feed.

## 2. Semantics guaranteed by the core

| Case | Behavior |
|-----|--------------|
| `markRead` on an item shown read (or `markUnread` on one shown unread) | nothing is sent, normal return |
| `id` unknown locally (or deleted) | no effect, normal return |
| Offline | immediate local effect; the decision leaves through the outgoing queue as soon as the network is back |
| Concurrent decisions | all devices converge, item by item, to the most recent one (last-writer-wins, tie → read) |
| `items` stream | the modified item is re-emitted (change event) with `read` up to date |
| An item nobody decided about | **read on the device that sent it, unread on the others**; an imported item is as the sending device showed it. The first decision, on any device, applies to all |
| An item this device sent | `markUnread` works on it too (it is then unread everywhere, this device included), and so does `markRead` afterwards |
| An item marked unread | it stays unread, on every device, until a deliberate act: `markSeen` skips it, `markRead`, `markReadMany` and `consume` read it |
| "After first read" item | `markSeen`, `markRead`, `markReadMany` and `markUnread` **leave it untouched**: it is never "read" while it exists. `consume` erases it everywhere, **except on the device that sent it**, where it does nothing (its author looking at it is not the reading it waits for) |
| Unreadable item (`Unreadable`) | none of the five calls does anything (nothing was read here); a decision made on a device that can read it is still shown |
| Hidden item (secret) | marked like any other by these calls; **the app** never calls `markSeen` or `markRead` for one because its card is on screen or tapped: only the reveal (`consume`) reads it |
| Item imported by a history transfer | synchronized like any other; no ack, no release |
| Item purged from the relay | synchronized like any other |
| More than 100 ids in `markSeen` or `markReadMany` | split by the core, one decision per 100 |
| Download, relay purge, expiration, pin, archive | unchanged: a read decision downloads nothing and changes neither the relay purge, nor `expiresAt`, nor the pin or archive state |
| Deletion (local or everywhere, expiration) | the item and its read state disappear; a decision received for a deleted item is ignored |
| History transfer | the read state is transferred with the item (or merged if the item is already present) |
| Local notification | the app removes it when `read` becomes true, **wherever the item was read** (the core does not touch notifications) |
| A device still running an earlier build | it shows its own readings only, and its readings do not reach the others, until it is updated; it then catches up on the decisions made meanwhile |

Errors: a network error is never an error of these calls. The following can be raised
(`TomiCoreException`): `Storage`; `InvalidInput` if the device is not in a space; `Crypto` with the
code `malformed_statement` (timestamp beyond 2^53 − 1 ms) or a trust code (device plus an unrecognized
signer).

## 3. What the UI must do with `read`

- The "unread" dot, the badge and the pending notification follow `read`, for an item this device
  sent as well: after `markUnread` it shows the dot like any other.
- **The count of unread items** (badge, tray, Dock) leaves out the items that nothing on screen could
  clear: an **archived** item (it is no longer in the feed) and an **unreadable** one. Archiving still
  does not mark as read: the item keeps its dot under "Archives". Until a decision is made, an item
  this device sent is read, so it is not counted either.
- Never call `markSeen`, `markRead` or `consume` when archiving, pinning or deleting.
- "Mark as unread" is offered on a readable item shown read that is not an "after first read" item.

## 4. What the Rust core provides (`crates/core`, module `read`)

```rust
pub struct ReadState { pub read: bool, pub at_ms: u64 }
impl ReadState {
    pub fn supersedes(&self, current: &ReadState) -> bool;      // order (at_ms, read)
    pub fn merge(self, other: ReadState) -> ReadState;
    pub fn next_at_ms(current: Option<ReadState>, now_ms: u64) -> Result<u64>;
}
pub const READ_AT_MS_MAX: u64 = (1 << 53) - 1;
pub const READ_MAX_ITEMS: usize = 100;            // items of one statement
pub const READ_ITEMS_IN_ONE_BLOCK: usize = 7;     // beyond, the envelope is larger than a pin's
pub const READ_STATEMENT_BASE_LEN: usize = 139;   // + 16 per item
pub const fn read_statement_len(items: usize) -> usize;

pub struct ReadStatement { pub space_id, pub at_ms: u64, pub read: bool, pub item_ids: Vec<String>,
                           pub signer_ed25519: Vec<u8>, pub signature: Vec<u8> }
impl DeviceKeys { pub fn sign_read(&self, space_id, item_ids: &[String], at_ms, read) -> Result<ReadStatement>; }
impl TrustStore { pub fn verify_read(&self, s: &ReadStatement) -> Result<()>; }

pub struct ReadBook;                                             // item_id -> ReadState
impl ReadBook {
    pub fn state(&self, item_id: &str) -> Option<ReadState>;
    pub fn set_read(&mut self, keys, trust, current_key, item_ids: &[String], read: bool, now_ms: u64)
        -> Result<Option<OutgoingItemState>>;
    pub fn apply_statement(&mut self, trust, s: &ReadStatement, keep: impl FnMut(&str) -> Result<bool>)
        -> Result<Vec<String>>;                                  // the items whose state changed
    pub fn merge(&mut self, item_id: &str, state: ReadState) -> Result<bool>;    // history import
    pub fn forget(&mut self, item_id: &str) -> Option<ReadState>;                // tombstone
}

pub enum ItemStateKind { /* … */ Read(ReadStatement), /* … */ }   // open_item_state
pub enum StateStatement { /* … */ Read(ReadStatement), /* … */ }  // OutgoingItemState.statement
pub struct HistoryItem { /* … */ pub read: bool, pub read_at_ms: Option<u64> }
```

SQLite persistence: table `reads` (schema v6, additive migration). `items.is_read` stays what the
feed shows: a decision that wins in `reads` is copied there, and an item that arrives after its
decision is born in that state. A `read` operation left in the outbox by an earlier build (the
per-device receipt, no longer sent) is turned into a decision when the outbox meets it.
