//! Runtime of the core (feature `runtime`): everything between the protocol bricks and the
//! apps. Four decoupled layers:
//!
//! | layer | module | depends on |
//! |-------|--------|------------|
//! | local persistence (SQLite) | [`store`] | protocol bricks only |
//! | transport trait (REST + doorbell) | [`transport`], [`http`] (feature `http`) | nothing |
//! | orchestration (session, sync, outbox, history transfer) | [`engine`], [`actions`], [`transfer`] | store + transport trait |
//! | pairing over the relay (founder, inviter, new device, resumption) | [`pairing`] | engine + the pure machines of [`crate::pairing`] |
//! | contacts (exchange, device sets, links, the records of the person's devices) | [`contacts`] | engine + [`crate::contacts`] + [`crate::pairing::contact`] |
//! | real engine + demo entered from it | [`unified`] | engine (+ `demo`) |
//! | bindings (UniFFI, feature `ffi`) | `crate::ffi` | engine |
//!
//! The engine never talks to the network except through [`transport::RelayTransport`], so
//! it is tested against an in-memory double (`mock`) and a temporary SQLite file, without
//! any relay. The same double backs the demo mode of the apps (`demo`, feature `demo`).

pub mod actions;
pub mod backup;
pub mod cleanup;
pub mod contact_transport;
pub mod contacts;
#[cfg(feature = "demo")]
pub mod demo;
#[cfg(feature = "demo")]
mod demo_data;
#[cfg(feature = "demo")]
mod demo_files;
#[cfg(feature = "demo")]
mod demo_history;
pub mod diagnostics;
pub mod disk;
pub mod engine;
#[cfg(feature = "http")]
pub mod http;
pub mod lan_transfer;
mod leave;
mod metered;
#[cfg(any(test, feature = "demo"))]
pub(crate) mod mock;
// The shared state of several `mock` relays: one relay, several spaces (contacts, §4.15).
#[cfg(any(test, feature = "demo"))]
pub(crate) mod mock_contacts;
mod outbox;
mod padding;
pub mod pairing;
mod relay;
mod removal;
pub mod store;
#[cfg(test)]
pub(crate) mod tests;
pub mod transfer;
pub mod transport;
pub mod unified;

pub use actions::{
    AttachmentView, DeliveryState, DeliveryView, DeviceView, DispatchOutcome, DraftAttachment,
    DraftText, ItemContentView, ItemView, OutgoingDraft, SpaceStatus, TOO_LARGE_FOR_RELAY,
};
pub use backup::BackupExportResult;
pub use cleanup::{CleanupPeriod, PendingCleanup, CLEANUP_NOTICE_MS};
pub use contacts::{
    ContactConfirm, ContactDeviceView, ContactExchange, ContactState, ContactView, ExchangePhase,
    InboxReport, OfferDraft, OutgoingOfferView, RequestContact, RequestPreview, RequestStatus,
    RequestView,
};
pub use diagnostics::{
    DiagnosticEvent, DiagnosticReport, DiagnosticSummary, Domain, OutboxCount, TransferSummary,
    EVENT_CAPACITY,
};
pub use disk::{DiskProbe, FixedDisk, RealDisk, DEFAULT_MIN_FREE_DISK_BYTES};
pub use engine::{
    Blocked, Clock, Engine, EngineConfig, Provision, RelayRevocation, SyncReport, SystemClock,
};
pub use lan_transfer::{
    local_lan_candidates, LanBlobClient, LanBlobServer, LanServerHandle, LanSessionKey,
};
pub use leave::{DepartureKind, DepartureOutcome, DepartureView, PendingReason, RefusalReason};
pub use pairing::{
    AwaitedHistory, InviteOutcome, InvitePhase, InviteSession, JoinOutcome, JoinPhase, JoinPrompt,
    JoinSession, PairingPeer, ResumeOutcome, VerifyPrompt,
};
pub use relay::PendingMigration;
pub use removal::AttachmentRemoval;
pub use store::{DeviceState, ItemOrigin, SendStatus, Store};
pub use transfer::TransferView;
pub use transport::{
    ContactFailure, RelayError, RelayTransport, Wake, WakeClosed, WakeEvent, WakeSource,
};
pub use unified::UnifiedCore;
