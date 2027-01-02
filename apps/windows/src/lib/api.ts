// Typed wrappers over the Tauri commands (src-tauri/src/commands.rs) and events.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type ContentKind = "link" | "text" | "richText" | "image" | "file" | "files";
/** "Aperçu" (styled) or "Markdown" (the source). HTML is never shown as source. */
export type RenderMode = "preview" | "source";
export type SourceFormat = "plain" | "markdown" | "html";
export type ExpiryChoice = "never" | "afterFirstRead" | "hour1" | "day1" | "day7" | "day30";
/** "archives" is the only filter that shows archived items; every other one leaves them out. */
export type ItemFilter = "all" | "links" | "text" | "files" | "secrets" | "archives";
export type DeliveryState = "queued" | "sent" | "delivered" | "read" | "expired" | "failed";
export type DeviceState = "verified" | "unverified" | "revoked";
/** `notFound`: the relay no longer finds the space or this PC (never a proof of anything). */
export type SpaceState = "active" | "revoked" | "updateRequired" | "notFound" | "blocked";
export type TransferPhase = "offered" | "running" | "done" | "failed" | "cancelled" | "declined";

export interface DeviceRef {
  id: string;
  name: string;
}
export interface Device {
  id: string;
  name: string;
  platform: string;
  lastSeen: number | null;
  thisDevice: boolean;
  state: DeviceState;
  /** Whole days since another device last showed up, once past the relay's threshold; else null. */
  inactiveDays: number | null;
}
export interface Attachment {
  name: string;
  mime: string;
  size: number;
  path?: string;
  thumbnail?: string;
}
export interface AttachmentView {
  name: string;
  mime: string;
  size: number;
  thumbnail: string | null;
  /** false when the file cannot be fetched any more. */
  available: boolean;
  /**
   * Position of the file in the payload of its item, stable for its life: what the core is
   * asked for (read, open, remove). NOT its position in the list, which changes once a file is
   * removed (here or on another device).
   */
  slot: number;
}
/** What `deleteAttachment` did. */
export type AttachmentRemoval = "attachmentRemoved" | "itemDeleted";
export interface ItemView {
  id: string;
  kind: ContentKind;
  title: string | null;
  preview: string | null;
  url: string | null;
  rich: boolean;
  /** Has a Markdown representation: only then is the "Markdown" mode offered. */
  hasMarkdown: boolean;
  /** The text is longer than `preview`. */
  previewTruncated: boolean;
  sourceFormat: SourceFormat | null;
  /** Empty for a hidden item: only `attachmentCount` is known until it is revealed. */
  attachments: AttachmentView[];
  attachmentCount: number;
  /** Hidden item ("masqué"): no title, preview, link or file name until revealed. */
  secret: boolean;
  sourceDevice: DeviceRef;
  createdAt: number;
  expiresAt: number | null;
  readPolicy: "normal" | "afterFirstRead";
  read: boolean;
  outgoing: boolean;
  delivery: { device: DeviceRef; state: DeliveryState }[];
  unreadable: boolean;
  /** Why an unreadable item is: `updateRequired` (unknown format) or `other`; `null` when readable. */
  unreadableReason: "updateRequired" | "other" | null;
  /** Pinned on all devices (spec/pin-contract.md). */
  pinned: boolean;
  /** Time of the decision to pin (ms), to sort the "Épinglés" section; null if not pinned. */
  pinnedAt: number | null;
  /**
   * Archived on all devices and not pinned (the pin wins), spec/archive-contract.md. Only shown
   * under the "Archives" filter, or in a search under "Tous".
   */
  archived: boolean;
  /** Time of the decision to archive (ms); null if not archived. */
  archivedAt: number | null;
  /** The contact this item came from (an accepted offer), hidden or not; null for any other item. */
  provenance: Provenance | null;
  /**
   * "Send to a contact" can be offered: readable, not "After reading", something to send (`view.rs`). The menu
   * also needs the relay to offer contacts. A hidden item is confirmed first.
   */
  canSendToContact: boolean;
}
/** What an explicit "Afficher" shows of a hidden item. */
export interface RevealedSecret {
  title: string | null;
  text: string | null;
  url: string | null;
  attachments: { name: string; size: number; slot: number }[];
  /** Read once and not consumed yet: call `consumeRevealed` once the value is really on screen. */
  consumeAfterShow: boolean;
}
export type Rendered = { kind: "plain"; text: string } | { kind: "document"; srcdoc: string };
export interface RenderedItem {
  /** The mode shown: the one asked for if the item supports it, else "preview". */
  mode: RenderMode;
  /** The modes the item offers. */
  modes: RenderMode[];
  rendered: Rendered;
}

export type JobState =
  | { state: "pending"; sendAt: number }
  | { state: "sending"; sentBytes: number; totalBytes: number }
  | { state: "done"; itemId: string }
  /** Kept by the core, not accepted by the relay yet (offline): goes out by itself. */
  | { state: "queued"; itemId: string }
  | { state: "failed"; error: string }
  /** An offer to a contact was handed to the core: it waits for their answer. */
  | { state: "offered"; offerId: string }
  | { state: "cancelled" };
export type JobView = {
  id: string;
  secret: boolean;
  hasText: boolean;
  hasUrl: boolean;
  fileCount: number;
  /** An item for the person's own devices, or files offered to a contact (never retried). */
  kind: "item" | "offer" | "forward";
} & JobState;

export interface Rejection {
  name: string;
  size: number;
  reason: "tooLarge" | "itemTotalExceeded" | "notAFile" | "tooMany";
}
export interface FilesResult {
  accepted: Attachment[];
  rejected: Rejection[];
}
export interface PrefillPayload {
  url: string | null;
  title: string | null;
  text: string | null;
  files: Attachment[];
  rejected: Rejection[];
  truncated: boolean;
  error: string | null;
}
export interface Detected {
  kind: ContentKind;
  sourceFormat: SourceFormat | null;
  url: string | null;
  title: string | null;
  looksLikeSecret: boolean;
}
export interface Settings {
  shortcut: string;
  renderMode: RenderMode | null;
  autostart: boolean;
  notifications: boolean;
  onboardingDone: boolean;
  downloadDir: string | null;
  /** Look for a new version by itself (about once a day). A version is never installed without a click. */
  updateCheck: boolean;
  /** The one-time suggestion to turn it on was answered. */
  updatePromptAnswered: boolean;
  /** The `tomi` command-line tool may send items to the space (off by default; it can only send, never read). */
  cliEnabled: boolean;
}
/** The self-update (`updater.rs`). `version` and `percent` only exist in the phases that have them. */
export type UpdateView = {
  /** This build can update (it has an update key); a fork or a development build cannot. */
  configured: boolean;
  /** "Rechercher automatiquement": the setting. */
  enabled: boolean;
  lastCheck: "never" | "upToDate" | "failed";
  /** A ready version the person has not put off: show the banner. */
  banner: boolean;
  /** Show the one-time suggestion "Garder Tomi à jour ?" (Rust decides, see `should_prompt`). */
  prompt: boolean;
} & (
  | { phase: "idle" | "checking" }
  | { phase: "available" | "ready" | "installing"; version: string }
  | { phase: "downloading"; version: string; percent: number | null }
);
export interface CoreStatus {
  paired: boolean;
  space: SpaceState;
  /** Machine code of why the local store cannot be used, when it cannot. */
  unavailable: string | null;
}
export interface AppInfo {
  version: string;
  /** The demo core is in use: only a debug build sends it (the field does not exist in a release). */
  demo?: boolean;
  status: CoreStatus;
  thisDevice: Device;
  settings: Settings;
  shortcutRegistered: boolean;
  unread: number;
  downloadDir: string | null;
  /** The demo space of the real core is the active space: fictitious data, nothing is sent. */
  demoEntered: boolean;
  /** The pairing screen may offer to enter the demo space. */
  canEnterDemo: boolean;
  /** The key rotation after a revocation keeps failing and is retried every hour. */
  rotationStalled: boolean;
  /** The pipe of the `tomi` command-line tool is open now (false while the setting is off, or if it could not be opened). */
  cliListening: boolean;
  /** A new terminal finds the `tomi` command (false while the setting is off, or if the PATH could not be changed). */
  cliOnPath: boolean;
}
/** A device the relay removed on its own authority (an administrator, or its own departure). */
export interface RelayRevocation {
  deviceId: string;
  name: string;
  via: "admin" | "self" | "other";
}
export interface ExpiryRules {
  options: ExpiryChoice[];
  default: ExpiryChoice;
}
export interface AllExpiryRules {
  normal: ExpiryRules;
  secret: ExpiryRules;
  /** A hidden item with at least one file: no "Après lecture" (it would be erased before the files can be opened). */
  secretWithFiles: ExpiryRules;
}
/** A history transfer, either way: the whole history, no choice per type. */
export interface Transfer {
  id: string;
  direction: "send" | "receive";
  peer: DeviceRef;
  phase: TransferPhase;
  itemsTotal: number;
  itemsDone: number;
  filesTotal: number;
  filesDone: number;
  error: string | null;
  /** Running, but waiting for a connection that is not metered: offer "Continue on this connection". */
  pausedMetered: boolean;
}

// ---- pairing (spec/pairing-v1.md) ----

/** What this PC can do about pairing right now (§10.1). */
export interface PairingOptions {
  /** Member of a space: it can invite a device, not create or join one. */
  paired: boolean;
  /** The name this PC will have in the space (the computer name). */
  deviceName: string;
  /**
   * Not paired only. Whether the relay holds a space at all, which says nothing about the space
   * of the person installing this PC (a relay can hold one space per person): "Créer" and
   * "Rejoindre" are always offered. Only `null` is used: the relay does not answer.
   */
  spaceInitialized: boolean | null;
  /** An interrupted pairing left something sealed on this PC and is being settled. */
  pending: boolean;
  /** Not paired only. The relay this PC would use (`host[:port]`); `null` when it has none. */
  relayAuthority: string | null;
  /** What the automatic resumption of an interrupted pairing concluded. */
  resumed: "provisioned" | "discarded" | null;
}
export type PairingStage =
  | "waiting"
  | "verify"
  | "provisioning"
  | "done"
  | "cancelled"
  | "failed";
/** The other device, as it announced itself on the authenticated channel. */
export interface PairingPeer {
  name: string;
  platform: string;
}
/** A history, in items and bytes: an estimate, to display. */
export interface HistorySize {
  items: number;
  bytes: number;
}
/** The QR code of the pairing link, as one SVG path in module units. */
export interface Qr {
  size: number;
  quiet: number;
  path: string;
}
export interface PairingSession {
  stage: PairingStage;
  /** Invite, while waiting: `4821-crayon-renard`. Secret. */
  code: string | null;
  qr: Qr | null;
  /** Invite, while waiting: when the code stops being valid (ms, clock of this PC). */
  expiresAt: number | null;
  /** A previous code led nowhere and this one replaces it. */
  renewed: boolean;
  /** The verification code in groups of three digits, `482 913`. Secret. Never typed. */
  sas: string | null;
  /** Join, verifying: the relay this PC joins through, to show IN FULL next to the code. */
  relayAuthority: string | null;
  peer: PairingPeer | null;
  /** Join: devices in the space, the inviter included. */
  memberCount: number | null;
  /** Join, while verifying: what the inviter offers (the yes / no question). Invite, done: the history in preparation. */
  history: HistorySize | null;
  /** The relay cannot be reached right now; the pairing goes on when it can. */
  offline: boolean;
  error: AppError | null;
}
/** What the core says about a pairing code being typed (`pairingCheckCode`). */
export type CodeCheck =
  | "valid"
  | "empty"
  | "incomplete"
  | "invalidChannel"
  | "unknownFirstWord"
  | "unknownSecondWord"
  | "invalidFormat";

/** What a pasted or typed text is (`pairingReadInput`). */
export interface InputRead {
  kind: "pairLink" | "setupLink" | "code" | "token" | "unknown";
  /** `https://host[:port]`, read from a link. Not trusted: shown in full, confirmed by the user. */
  relayUrl: string | null;
  relayAuthority: string | null;
}
/** A pairing link that opened the app. The relay is not trusted. */
export interface PairLinkIn {
  code: string;
  relayUrl: string | null;
}
/** A creation link that opened the app. The relay is not trusted. */
export interface SetupLinkIn {
  token: string;
  relayUrl: string;
}
export type PairingView =
  | { role: "none" }
  | ({ role: "invite" | "join" } & PairingSession);

// ---- contacts (spec/contacts-v1.md) ----
// A contact is ANOTHER person's space: what is sent to one is a file offer the recipient accepts or
// not. Every name here (a contact's, a file's) is content; the codes of an exchange are secrets
// shown on this window only, never copied, logged or sent anywhere. The rules live in Rust.

/** How a link was verified: face to face, or by a live call. */
export type VerificationLevel = "inPerson" | "remote";
export interface ContactDevice {
  /** The short name of the device, four groups of four hexadecimal digits. No key crosses to the page. */
  fingerprint: string;
  capable: boolean;
  confirmed: boolean;
}
export interface Contact {
  /** What every call about a contact names it by. */
  peerSpaceId: string;
  /** What this person calls the contact. */
  petname: string;
  /** What the contact presented itself as: not verified by anything. */
  presentedName: string;
  /** A suspended link sends and accepts nothing until a new exchange cures it. */
  state: "active" | "suspended";
  level: VerificationLevel | null;
  favourite: boolean;
  /** Local only: a new exchange with this contact is refused. */
  blocked: boolean;
  /** When this PC last sent to the contact (ms); null if never. */
  lastUsed: number | null;
  /** Always empty here: the code is read on its own with `contactsSafetyCode` (big window only). */
  safetyCode: string[];
  devices: ContactDevice[];
  /** The link shows "needs verification": offer a new exchange. */
  needsVerification: boolean;
  /** Files can be sent right now: active, with a device that can receive them. */
  canSend: boolean;
}
export type ExchangePhase =
  | "awaitPeer"
  | "verify"
  | "awaitConfirmation"
  | "completing"
  | "done"
  | "cancelled"
  | "failed";
/** What the person who started an exchange sees. `id` names the session in every call that follows. */
export interface ExchangeView {
  id: string;
  mode: VerificationLevel;
  phase: ExchangePhase;
  /** The code to show (`4821-crayon-renard`): the inviter only. Read aloud in a remote exchange. */
  code: string | null;
  /** In person only, never in a remote exchange. */
  qr: Qr | null;
  /** When the code stops being valid (ms, the clock of this PC). */
  expiresAt: number | null;
}
/** What the user compares and decides on, once the other person said hello. */
export interface ExchangePrompt {
  /** The 6 digits of this session, `482 913`. */
  verificationCode: string;
  safetyCode: string[];
  /** What they CLAIM to be called: checked with the person, not verified by anything. */
  displayName: string;
  /** The level the link will have if confirmed: the weaker of the two declared modes. */
  level: VerificationLevel;
  /** One side re-verifies an existing link. */
  reverify: boolean;
  /** All 20 digits of `safetyCode` must be compared, and `fullCodeCompared` sent. */
  fullCodeRequired: boolean;
  peerSpaceId: string;
  peerDeviceCount: number;
}
// ---- the requests (spec/contacts-v1.md §7) ----
// What contacts offered to send: nothing of it is downloaded before the person agrees, so there is the sender,
// the names and sizes of the files and nothing else (no preview, no thumbnail). The rules (what is open, what
// is expanded, the warnings, what can be pressed) are in Rust (`request_view.rs`, with the cases of the Android
// ones); what a request holds is content: these calls are for this window only.
export type RequestWarning = "unknownSender" | "executable";
export type AnsweredLine = "accepted" | "refused" | "expired" | "rejectedUnverified";
export interface RequestSender {
  /** What this person calls the contact, now. */
  petname: string;
  initial: string;
  level: VerificationLevel | null;
}
export interface RequestFileView {
  name: string;
  size: number;
  /** The name is a program or a script: marked. */
  program: boolean;
}
/**
 * The message sent with an offer, or alone (spec/contacts-v1.md §6.6): a title, a text (Markdown when
 * `markdown`, else plain text; never HTML) and a link. Content: shown, never logged.
 */
export interface OfferMessage {
  title: string | null;
  text: string | null;
  markdown: boolean;
  url: string | null;
}
export interface RequestCard {
  offerId: string;
  /** `null`: it could not be attributed, shown as an unknown sender. */
  sender: RequestSender | null;
  /** This PC is importing the files. */
  accepting: boolean;
  /** Empty (all `null`) for a request of files only. */
  message: OfferMessage;
  /** Empty for a message alone, and for hidden content. */
  files: RequestFileView[];
  fileCount: number;
  totalBytes: number;
  /** Hidden content: nothing of it is known here but `fileCount` and `totalBytes`. */
  hidden: boolean;
  receivedAt: number;
  expiresAt: number;
  /** The sender's suggestion to keep the files, in seconds: the box "Keep them for ... only" is only there when it is. */
  keepSuggestionSecs: number | null;
  /** Another device of the person is accepting it. */
  handledElsewhere: boolean;
  /** On the card with the buttons, never dismissed. */
  warnings: RequestWarning[];
  /** The link with the sender is suspended: nothing is accepted from them. */
  suspended: boolean;
  expanded: boolean;
  canAccept: boolean;
  canRefuse: boolean;
  canBlock: boolean;
}
export interface AnsweredCard {
  offerId: string;
  sender: RequestSender | null;
  line: AnsweredLine;
  receivedAt: number;
}
export interface RequestsView {
  available: boolean;
  /** The requests waiting for an answer. */
  pendingCount: number;
  /** Waiting for an answer or being accepted, newest first. */
  open: RequestCard[];
  answered: AnsweredCard[];
  maxPendingPerContact: number;
  offerLifetimeDays: number;
}
/** `notAccepted` is one answer for a refusal and for an offer that ended: the sender never learns which. */
export type OfferState = "uploading" | "pending" | "accepted" | "notAccepted" | "withdrawn" | "failed";
export interface OutgoingOffer {
  offerId: string;
  peerSpaceId: string;
  state: OfferState;
  createdAt: number;
  /** Time of the last change of state. */
  changedAt: number;
  expiresAt: number;
  fileCount: number;
  totalBytes: number;
  /** For an offer another device made, only the first name is known (the others are empty). */
  names: string[];
  withdrawable: boolean;
  /** `dismissOffer` clears it now. */
  dismissable: boolean;
}
export interface InboxReport {
  newRequests: number;
  rejected: number;
  replayed: number;
  closed: number;
  /** The relay could not be reached: nothing changed. */
  offline: boolean;
  failed: number;
}
// What the window draws of the contacts: the rules (search, filters, letters, recents, the status
// line, what a sent offer offers) are in Rust (`contact_view.rs`), with their tests. Neither the list
// nor the page carries a code or a key: the safety code is read on its own, by this window only.
export type ContactFilter = "all" | "favourites" | "toVerify";
export type ContactStatus = "suspended" | "needsVerification" | "inPerson" | "remote" | "none";
/** A line of the list. */
export interface ContactRow {
  peerSpaceId: string;
  petname: string;
  /** What the round avatar shows. */
  initial: string;
  status: ContactStatus;
  favourite: boolean;
  level: VerificationLevel | null;
}
export interface ContactSection {
  /** A letter without its accent, or `#` for a name that starts with no letter (always last). */
  letter: string;
  contacts: ContactRow[];
}
export interface ContactListView {
  /** The relay offers contacts and this PC can use them; when false everything else is empty. */
  available: boolean;
  /** Always over every contact, whatever the search says. */
  counts: { all: number; favourites: number; toVerify: number };
  /** The three contacts last sent to: only on the full list of a long address book, with no search. */
  recents: ContactRow[];
  sections: ContactSection[];
  /** How many contacts match (the recents are not counted twice). */
  matching: number;
  /** The letters rail is only worth its width on a long list. */
  showsIndex: boolean;
  /** Requests that wait for an answer: a count, until the requests screen exists. */
  pendingRequests: number;
}
export interface SheetContact {
  peerSpaceId: string;
  petname: string;
  initial: string;
  /** What the contact says they are called, only when it adds something: nothing verifies it. */
  presentsAs: string | null;
  level: VerificationLevel | null;
  favourite: boolean;
  /** Set on this device, the link may not be closed at the relay yet: blocking again is the retry. */
  blocked: boolean;
  suspended: boolean;
  attention: "none" | "suspended" | "needsVerification";
  /** The "Send" button is shown: the composer's picker would let this contact be chosen right now (`recipient::can_choose`). */
  canSend: boolean;
}
export type OfferLabel = "uploading" | "pending" | "accepted" | "notAccepted" | "withdrawn" | "withdrawing" | "failed";
/** A file of a sent offer: `size` is `null` when this device does not know it (another device sent it). */
export interface SentFile {
  name: string;
  size: number | null;
}
export interface OfferCard {
  offerId: string;
  /** `null` for an offer another device made. */
  firstName: string | null;
  /** The title sent with it, else (no file named) its link or the first line of its text: shown before a file name. */
  heading: string | null;
  fileCount: number;
  totalBytes: number;
  label: OfferLabel;
  /** What the card offers: take the offer back, delete it from this device, or nothing. */
  action: "withdraw" | "dismiss" | "none";
  /** What follows the state: how long the offer waits, when it ended, or nothing. */
  detail: "expiresIn" | "changedAt" | "none";
  createdAt: number;
  expiresAt: number;
  changedAt: number;
  /** For the detail: all of it on the device that sent it, the title only otherwise. */
  message: OfferMessage;
  /** It carried a title, a text or a link. */
  hasMessage: boolean;
  /** The files this device knows the names of. */
  files: SentFile[];
  /** Hidden content, sent from this device: no title and no name of a file here. */
  hidden: boolean;
}
export interface ContactSheet {
  contact: SheetContact;
  offers: OfferCard[];
}

// ---- sending to a contact (spec/contacts-v1.md §6) ----
// The rules (who can be chosen, what a contact gets, the expiry as a suggestion, the picker, the cards of
// "Sent to contacts") are in Rust (`recipient.rs`, `sent_offers.rs`), with the cases of the Android tests.
// The popover may read these: names and nothing else, no code, no device, no key.
/** One card of "Sent to contacts": the offer, and what this person calls the recipient now. */
export interface SentOfferRow {
  card: OfferCard;
  /** `null` when that contact is not known any more. */
  recipientName: string | null;
}
export interface SentOffersView {
  rows: SentOfferRow[];
}
export type ContactAvailability = "ready" | "blocked" | "suspended" | "notReady" | "noHidden";
export type RecipientHint = "none" | "approval" | "hiddenNotSupported";
/** What the form holds, as far as the recipient cares. */
export interface FormShape {
  /** A title, a text or a link. */
  hasText: boolean;
  hasFiles: boolean;
  secret: boolean;
}
export interface RecipientRules {
  /** The draft can be sent as it is to this recipient. */
  canSend: boolean;
  hint: RecipientHint;
  expiryOptions: ExpiryChoice[];
  /** The expiry is a suggestion the contact decides on. */
  expiryIsSuggestion: boolean;
}
export interface ChosenContact {
  peerSpaceId: string;
  petname: string;
}
export interface RecipientState {
  /** The control is only there when there is somebody to choose. */
  showSection: boolean;
  /** The contact chosen, still able to receive; `null` is the person's own devices. */
  chosen: ChosenContact | null;
  /** The contact the person had chosen cannot receive any more: back to "My devices". */
  gone: boolean;
  rules: RecipientRules;
}
export interface PickerContact {
  peerSpaceId: string;
  petname: string;
  initial: string;
  favourite: boolean;
  availability: ContactAvailability;
}
export type PickerEntry = { key: string } & (
  | { kind: "myDevices" }
  | { kind: "recentHeader" }
  | { kind: "favouritesHeader" }
  | { kind: "allHeader"; count: number }
  | { kind: "letter"; letter: string }
  | { kind: "row"; part: "recent" | "favourite" | "contact"; contact: PickerContact }
);
export interface PickerModel {
  entries: PickerEntry[];
  letters: string[];
  /** The index rail is only worth its width on a long list. */
  showsIndex: boolean;
  /** How many contacts answer the search. */
  matching: number;
  /** How many contacts there are. */
  total: number;
}

// ---- adding a contact (spec/contacts-v1.md §4.6) ----
// The course of "Add a contact" and "Verify again" lives in Rust (`add_contact.rs`, with the cases of
// the Android flow); the window sends its clicks and reads this view, and is told (`contactsAddChanged`,
// no payload) when it moved. Every command is for this window only: the view holds the codes (the code
// to show and its QR code, the 6 digits, the 20 digits), which are shown, never copied or logged.
export type AddState =
  | { step: "chooseMode"; selected: VerificationLevel; checking: boolean }
  | { step: "presentedName"; mode: VerificationLevel; invalid: boolean; saving: boolean; failure: string | null }
  | { step: "liveCall"; mode: VerificationLevel }
  | { step: "chooseRole"; mode: VerificationLevel }
  | { step: "enterCode"; mode: VerificationLevel; invalid: boolean; joining: boolean }
  | { step: "starting"; mode: VerificationLevel }
  /** `qr` is null in a remote exchange, always. `expiresAt`: ms, the clock of this PC. */
  | { step: "showCode"; mode: VerificationLevel; code: string; qr: Qr | null; expiresAt: number | null }
  | { step: "connecting"; mode: VerificationLevel }
  | {
      step: "verify";
      mode: VerificationLevel;
      /** The weaker of the two declared modes. */
      level: VerificationLevel;
      /** The 6 digits, `482 913`. */
      verificationCode: string;
      /** The 20 digits in five groups: compared in full when `fullCodeRequired`. */
      safetyCode: string[];
      /** What they CLAIM to be called. */
      displayName: string;
      /** What the name of the contact starts as (an existing contact keeps its name). */
      petname: string;
      reverify: boolean;
      fullCodeRequired: boolean;
      /** The key of a refusal the exchange survived (`error.contact_*`). */
      notice: string | null;
    }
  | { step: "confirming"; mode: VerificationLevel }
  | { step: "done"; peerSpaceId: string; petname: string; level: VerificationLevel | null; reverified: boolean }
  /** `reason`: the key of its sentence (`error.contact_*`); `otherPerson`: the code was somebody else's. */
  | { step: "failed"; reason: string; otherPerson: boolean };
export interface AddContactView {
  state: AddState;
  /** The number of the step among `totalSteps`, null for the screens that are not one of them. */
  step: number | null;
  totalSteps: number;
  /** Opened to verify a contact again. */
  reverify: boolean;
  /** What this person calls the contact being verified again. */
  targetName: string | null;
}

/** Where an accepted item came from; the name is the one given WHEN it was accepted. Never on a hidden item. */
export interface Provenance {
  peerSpaceId: string;
  petname: string;
  level: VerificationLevel;
  acceptedAt: number;
}

// ---- departure (spec/api-v1.md 7.9) ----
// The rules (Windows Hello, the 2 s anti-tap, the back-off) live in Rust; the window only draws
// this snapshot and sends the clicks.

export type DepartureKind = "leave" | "deleteSpace";
/** Why a departure still waits. In every case nothing was erased. */
export type PendingReason = "network" | "server" | "notFound" | "notSent";
/** Why the departure was refused for good. */
export type RefusalReason = "lastDevice" | "updateRequired" | "relayTooOld" | "unexpected";
export type LeaveScreen = "hidden" | "confirmLeave" | "confirmDelete" | "eraseWithoutProof";
/** The departure pending on this PC (the banner). */
export interface DepartureView {
  kind: DepartureKind;
  /** A proof was received and the erasure is under way: no button. */
  wiping: boolean;
  sinceMs: number | null;
  /** Reason of the last attempt, `null` before the first one. */
  last: PendingReason | null;
}
/** The dialog on screen. */
export interface LeaveUi {
  screen: LeaveScreen;
  busy: boolean;
  error: RefusalReason | null;
  failed: boolean;
  checked: boolean;
  notAllowed: boolean;
  checking: boolean;
  /** The confirm button is enabled from this instant (ms, clock of this PC). */
  armedAtMs: number | null;
  /**
   * The window of the gesture that opened the dialog (`popover` or `history`): only that window
   * draws it. Set by Rust; null while no dialog is up.
   */
  window: string | null;
}
export interface DepartureSnapshot {
  /** The core can do a departure at all. */
  available: boolean;
  departure: DepartureView | null;
  canEraseWithoutProof: boolean;
  ui: LeaveUi;
  /** An attempt (dialog, "Réessayer", automatic) is running: "Réessayer" is off, "Annuler" is not. */
  working: boolean;
  /** Windows Hello is on screen (nothing was sent yet). */
  authenticating: boolean;
  /** "Annuler" was pressed while an attempt was running: it goes on to its end and erases nothing. */
  cancelling: boolean;
}
export interface Cancelled {
  cancelled: boolean;
  kind: DepartureKind | null;
}

export interface DraftInput {
  title?: string | null;
  url?: string | null;
  text?: { plain: string; html?: string | null; markdown?: string | null } | null;
  attachments: Attachment[];
  /** Hidden item: its title, text, link and file names are part of the secret. */
  secret: boolean;
  expiry: ExpiryChoice;
  sourceFormat?: SourceFormat | null;
}

/** Error as serialised by the Rust side (`AppError`). */
export interface AppError {
  code: string;
  params: Record<string, unknown>;
}

export function asAppError(e: unknown): AppError {
  if (e && typeof e === "object" && "code" in e && typeof (e as AppError).code === "string") {
    const { code, params } = e as AppError;
    return { code, params: params ?? {} };
  }
  return { code: "error.internal", params: {} };
}

export const api = {
  listItems: (filter?: ItemFilter, query?: string) =>
    invoke<ItemView[]>("list_items", { filter, query }),
  itemView: (id: string) => invoke<ItemView>("item_view", { id }),
  /** A Markdown text that is not an item (a request, a sent offer), as the sanitised document of the frame. */
  renderMarkdown: (markdown: string, dark?: boolean) => invoke<string>("render_markdown", { markdown, dark }),
  renderItem: (id: string, mode?: RenderMode, dark?: boolean) =>
    invoke<RenderedItem>("render_item", { id, mode, dark }),
  /** The text of a code file (2 Mo at most). Never for a hidden item. */
  readCodeFile: (id: string, slot: number) =>
    invoke<{ name: string; text: string }>("read_code_file", { id, slot }),
  /** One image as a data: URL (16 Mo at most). Never for a hidden item. */
  readImage: (id: string, slot: number) =>
    invoke<{ name: string; dataUrl: string }>("read_image", { id, slot }),
  copyItem: (id: string, mode?: RenderMode) => invoke<void>("copy_item", { id, mode }),
  copySecret: (id: string) => invoke<void>("copy_secret", { id }),
  copyHiddenSelection: (id: string, text: string) => invoke<void>("copy_hidden_selection", { id, text }),
  revealSecret: (id: string) => invoke<RevealedSecret>("reveal_secret", { id }),
  pinItem: (id: string) => invoke<void>("pin_item", { id }),
  unpinItem: (id: string) => invoke<void>("unpin_item", { id }),
  archiveItem: (id: string) => invoke<void>("archive_item", { id }),
  unarchiveItem: (id: string) => invoke<void>("unarchive_item", { id }),
  openItem: (id: string) => invoke<void>("open_item", { id }),
  /** A link written in a plain text: http(s) only, opened in the browser of the PC. */
  openLink: (url: string) => invoke<void>("open_link", { url }),
  saveItem: (id: string) => invoke<{ dir: string; paths: string[] }>("save_item", { id }),
  deleteItem: (id: string, scope: "local" | "everywhere") =>
    invoke<void>("delete_item", { id, scope }),
  /**
   * Removes ONE file of an item (by slot), from this PC or everywhere. `itemDeleted`: it was the
   * last thing in the item, which the core deleted instead (same scope).
   */
  deleteAttachment: (id: string, slot: number, everywhere: boolean) =>
    invoke<AttachmentRemoval>("delete_attachment", { id, slot, everywhere }),
  /** The relay takes "remove this file everywhere"; otherwise only "from this PC" is offered. */
  attachmentRemovalEverywhere: () => invoke<boolean>("attachment_removal_everywhere"),
  /** A deliberate act (a tap on the card, "Mark as read"): read on every device. */
  markRead: (id: string) => invoke<void>("mark_read", { id }),
  /** Cards that merely stayed on screen: read, except one the user marked unread. */
  markSeen: (ids: string[]) => invoke<void>("mark_seen", { ids }),
  /** "Mark as unread", on every device. */
  markUnread: (id: string) => invoke<void>("mark_unread", { id }),
  /** Consumes a read-once hidden item after its value was displayed (Windows Hello window open). */
  consumeRevealed: (id: string) => invoke<void>("consume_revealed", { id }),
  startDrag: (id: string) => invoke<void>("start_drag", { id }),

  detectContent: (plain: string, html?: string | null, fileMimes?: string[]) =>
    invoke<Detected>("detect_content", { plain, html, fileMimes }),
  /** On a paste only: the copying program marked the clipboard as not to be kept (password managers). Content never read. */
  clipboardSensitive: () => invoke<boolean>("clipboard_sensitive"),
  expiryRules: () => invoke<AllExpiryRules>("expiry_rules"),
  describeFiles: (paths: string[], existingBytes: number, existingCount: number) =>
    invoke<FilesResult>("describe_files", { paths, existingBytes, existingCount }),
  pickFiles: (existingBytes: number, existingCount: number) =>
    invoke<FilesResult>("pick_files", { existingBytes, existingCount }),
  /** The largest file of this space, in bytes (the relay may set it per space). */
  maxFileBytes: () => invoke<number>("max_file_bytes"),
  stageBlob: (name: string, bytes: Uint8Array) =>
    invoke<Attachment>("stage_blob", bytes, { headers: { "x-name": encodeURIComponent(name) } }),
  discardStaged: (path: string) => invoke<void>("discard_staged", { path }),
  sendDraft: (input: DraftInput) => invoke<JobView>("send_draft", { input }),
  /** What the "Recipient" control of the composer shows for the chosen contact (`null`: My devices) and the form. */
  recipientState: (peer: string | null, form: FormShape) =>
    invoke<RecipientState>("recipient_state", { peer, form }),
  /**
   * The picker of a recipient for a search. `myDevices`: the composer's picker has the "My devices" row. `hidden`: what is
   * sent is hidden, a contact who cannot read it is disabled.
   */
  recipientPicker: (query: string, myDevices: boolean, hidden: boolean) =>
    invoke<PickerModel>("recipient_picker", { query, myDevices, hidden }),
  /**
   * Offers the draft of the composer to a contact (title, text, link, files), who has to accept: queued like an
   * item (the same undo window). Never HTML, within the size limit of an item: Rust applies the rules again. The expiry is
   * a suggested keep time. Hidden: confirm first with the name of the contact; Rust then asks Windows Hello.
   */
  sendToContact: (peer: string, input: DraftInput) => invoke<JobView>("send_to_contact", { peer, input }),
  cancelJob: (id: string) => invoke<boolean>("cancel_job", { id }),
  retryJob: (id: string) => invoke<boolean>("retry_job", { id }),
  dismissJob: (id: string) => invoke<void>("dismiss_job", { id }),
  activeJobs: () => invoke<JobView[]>("active_jobs"),
  takePrefill: () => invoke<PrefillPayload | null>("take_prefill"),

  appInfo: () => invoke<AppInfo>("app_info"),
  /** The devices the relay removed alone and the user was not told about: each comes back ONCE. */
  takeRelayNotices: () => invoke<RelayRevocation[]>("take_relay_notices"),
  /** Enters the demo space of the core (a few seconds), then shows its feed. */
  enterDemo: () => invoke<void>("enter_demo"),
  /** Leaves the demo space (its files are erased): back to the welcome screen. */
  leaveDemo: () => invoke<void>("leave_demo"),
  devices: () => invoke<Device[]>("devices"),
  /** Renames a device of the space, this PC included. The core checks the name (`error.device_name_invalid`). */
  renameDevice: (id: string, name: string) => invoke<void>("rename_device", { id, name }),
  /** Removes a device and renews the space key. Never this PC (`error.revoke_self`). */
  revokeDevice: (id: string) => invoke<void>("revoke_device", { id }),
  syncNow: () => invoke<void>("sync_now"),
  transfers: () => invoke<Transfer[]>("transfers"),
  sendHistory: (deviceId: string) => invoke<void>("send_history", { deviceId }),
  answerHistory: (transferId: string, accept: boolean) =>
    invoke<void>("answer_history", { transferId, accept }),
  cancelTransfer: (transferId: string) => invoke<void>("cancel_transfer", { transferId }),
  /** The setting of this PC: history transfers wait while the connection is metered (off by default). */
  deferTransfersOnMetered: () => invoke<boolean>("defer_transfers_on_metered"),
  setDeferTransfersOnMetered: (defer: boolean) =>
    invoke<void>("set_defer_transfers_on_metered", { defer }),
  /** "Continue on this connection": the transfer runs on the metered connection until it ends. */
  allowTransferOnMetered: (transferId: string) =>
    invoke<void>("allow_transfer_on_metered", { transferId }),
  /** The diagnostic report: versions, counts and fixed codes, no content and no name. */
  diagnosticReport: () => invoke<string>("diagnostic_report"),
  /** "Save as…": false when the dialog was closed without a file. */
  saveDiagnosticReport: () => invoke<boolean>("save_diagnostic_report"),

  departureState: () => invoke<DepartureSnapshot>("departure_state"),
  /** Menu entry "Se déconnecter": opens its confirmation. */
  departureOpenLeave: () => invoke<DepartureSnapshot>("departure_open_leave"),
  departureConfirmLeave: () => invoke<DepartureSnapshot>("departure_confirm_leave"),
  /** Armed after 2 s, then Windows Hello, or the account password when Hello is unavailable (`error.strong_auth_*` otherwise). */
  departureConfirmDelete: () => invoke<DepartureSnapshot>("departure_confirm_delete"),
  /** "Effacer quand même": the core is asked whether it allows it. */
  departureOpenErase: () => invoke<DepartureSnapshot>("departure_open_erase"),
  departureSetEraseChecked: (checked: boolean) =>
    invoke<DepartureSnapshot>("departure_set_erase_checked", { checked }),
  /** Checkbox, 2 s, allowed by the core, then Windows Hello. */
  departureConfirmErase: () => invoke<DepartureSnapshot>("departure_confirm_erase"),
  departureDismiss: () => invoke<DepartureSnapshot>("departure_dismiss"),
  departureRetry: () => invoke<DepartureSnapshot>("departure_retry"),
  departureCancel: () => invoke<Cancelled>("departure_cancel"),
  /** "Annuler" in a dialog whose attempt runs: the dialog closes, the core does not wait. */
  departureCancelRunning: () => invoke<Cancelled>("departure_cancel_running"),
  /** The window came back: a pending departure is looked at again (at most once a minute). */
  departurePoke: () => invoke<void>("departure_poke"),

  pairingOptions: () => invoke<PairingOptions>("pairing_options"),
  pairingState: () => invoke<PairingView>("pairing_state"),
  /** First device. The install token is used for this call only. */
  pairingCreateSpace: (
    installTokenOrLink: string,
    deviceName?: string | null,
    relayUrl?: string | null,
  ) => invoke<void>("pairing_create_space", { installToken: installTokenOrLink, deviceName, relayUrl }),
  pairingInvite: () => invoke<PairingView>("pairing_invite"),
  /** `relayUrl`: the "Relais" field (`https://host`), absent when the PC has its relay or the link names one. */
  pairingJoin: (codeOrLink: string, deviceName?: string | null, relayUrl?: string | null) =>
    invoke<PairingView>("pairing_join", { codeOrLink, deviceName, relayUrl }),
  /** What a pasted text is and the relay it names. Local: nothing is sent, no secret comes back. */
  pairingReadInput: (text: string) => invoke<InputRead>("pairing_read_input", { text }),
  /** The codes are the same. `importHistory` answers the history question (join only). */
  pairingConfirm: (importHistory: boolean) => invoke<void>("pairing_confirm", { importHistory }),
  /** The user refuses or cancels, at any stage. */
  pairingCancel: () => invoke<void>("pairing_cancel"),
  /** The screen was left: abandons a code on show or codes being compared, not a confirmed pairing. */
  pairingLeave: () => invoke<void>("pairing_leave"),
  pairingDismiss: () => invoke<void>("pairing_dismiss"),
  /** The word of the code list that the first letters typed so far name (four are enough). */
  pairingCompleteWord: (prefix: string) =>
    invoke<string | null>("pairing_complete_word", { prefix }),
  /** What the core says about a code being typed (never blocks anything). */
  pairingCheckCode: (text: string) => invoke<CodeCheck>("pairing_check_code", { text }),
  /** The words of the list that start with the letters typed (at least two). */
  pairingSuggestWords: (prefix: string) => invoke<string[]>("pairing_suggest_words", { prefix }),
  /** The code (and relay) of a pairing link that opened the app, once. */
  takePairLink: () => invoke<PairLinkIn | null>("take_pair_link"),
  /** The token and relay of a creation link that opened the app, once. */
  takeSetupLink: () => invoke<SetupLinkIn | null>("take_setup_link"),

  setShortcut: (spec: string) => invoke<string>("set_shortcut", { spec }),
  setNotifications: (enabled: boolean) => invoke<Settings>("set_notifications", { enabled }),
  setAutostart: (enabled: boolean) => invoke<Settings>("set_autostart", { enabled }),
  setRenderMode: (mode: RenderMode | null) => invoke<Settings>("set_render_mode", { mode }),
  chooseDownloadDir: (reset = false) => invoke<Settings>("choose_download_dir", { reset }),
  completeOnboarding: () => invoke<Settings>("complete_onboarding"),

  setPinned: (pinned: boolean) => invoke<void>("set_pinned", { pinned }),
  hidePopover: () => invoke<void>("hide_popover"),
  openWindow: (tab?: string) => invoke<void>("open_window", { tab }),
  quitApp: () => invoke<void>("quit_app"),

  updateState: () => invoke<UpdateView>("update_state"),
  /** Looks now and downloads what it finds; answers when that is over. */
  updateCheckNow: () => invoke<UpdateView>("update_check_now"),
  /** The only way an update is installed. The app exits on success. */
  updateInstall: () => invoke<void>("update_install"),
  updateDismiss: () => invoke<void>("update_dismiss"),
  setUpdateCheck: (enabled: boolean) => invoke<Settings>("set_update_check", { enabled }),
  /** Answers the one-time suggestion: `true` turns the automatic check on, `false` leaves it off. */
  updatePromptAnswer: (enable: boolean) => invoke<Settings>("update_prompt_answer", { enable }),

  /** Opens or closes the pipe of the `tomi` command-line tool (Settings > Command line). */
  setCliEnabled: (enabled: boolean) => invoke<Settings>("set_cli_enabled", { enabled }),

  // ---- contacts ----
  /** The relay offers contacts and this PC can use them. No network. Hide the contacts when false. */
  contactsAvailable: () => invoke<boolean>("contacts_available"),
  /** The list of the window for a filter and a search. No code, no key. */
  contactsListView: (filter: ContactFilter, query: string) =>
    invoke<ContactListView>("contacts_list_view", { filter, query }),
  /** The page of one contact. Rejects with `error.contact_not_found` once the contact is gone. */
  contactsSheet: (peer: string) => invoke<ContactSheet>("contacts_sheet", { peer }),
  /** The 20 digits in five groups, for "Show". Big window only; hold them only while they are shown. */
  contactsSafetyCode: (peer: string) => invoke<string[]>("contacts_safety_code", { peer }),
  // ---- adding a contact (this window only) ----
  /** A fresh flow from the first step (ending any that was going); `reverifyPeer`: the contact to verify again. */
  contactsAddOpen: (reverifyPeer: string | null = null) => invoke<void>("contacts_add_open", { reverifyPeer }),
  contactsAddState: () => invoke<AddContactView>("contacts_add_state"),
  contactsAddSelectMode: (mode: VerificationLevel) => invoke<void>("contacts_add_select_mode", { mode }),
  contactsAddContinue: () => invoke<void>("contacts_add_continue"),
  contactsAddSaveName: (name: string) => invoke<void>("contacts_add_save_name", { name }),
  contactsAddLiveCall: () => invoke<void>("contacts_add_live_call"),
  contactsAddShowCode: () => invoke<void>("contacts_add_show_code"),
  contactsAddEnterCode: () => invoke<void>("contacts_add_enter_code"),
  /** The code typed or pasted, once the person pressed "Connect". There is no scan on this PC. */
  contactsAddSubmitCode: (code: string) => invoke<void>("contacts_add_submit_code", { code }),
  contactsAddConfirm: (petname: string, fullCodeCompared: boolean) =>
    invoke<void>("contacts_add_confirm", { petname, fullCodeCompared }),
  contactsAddDifferent: () => invoke<void>("contacts_add_different"),
  /** One step back, closing an open exchange; false: nowhere to go back to, leave. */
  contactsAddBack: () => invoke<boolean>("contacts_add_back"),
  contactsAddRetry: () => invoke<void>("contacts_add_retry"),
  /** The screen is left: the exchange is closed at the relay and the codes are dropped. Safe at any time. */
  contactsAddClose: () => invoke<void>("contacts_add_close"),
  contactsList: () => invoke<Contact[]>("contacts_list"),
  contactsRecent: (limit: number) => invoke<Contact[]>("contacts_recent", { limit }),
  contactsGet: (peer: string) => invoke<Contact>("contacts_get", { peer }),
  contactsOutgoingOffers: () => invoke<OutgoingOffer[]>("contacts_outgoing_offers"),
  /** `null` until one is set: an exchange does not start without it. */
  contactsPresentedName: () => invoke<string | null>("contacts_presented_name"),
  contactsSetPresentedName: (name: string) => invoke<void>("contacts_set_presented_name", { name }),
  /** Starts an exchange as the inviter. Ends the one that was still open. */
  contactsStartInvite: (mode: VerificationLevel) => invoke<ExchangeView>("contacts_start_invite", { mode }),
  /** A typed code or a pasted link, once the user pressed "Ajouter" (a link never starts anything by itself). */
  contactsJoin: (codeOrLink: string, mode: VerificationLevel) =>
    invoke<ExchangeView>("contacts_join", { codeOrLink, mode }),
  contactsExchangeView: (id: string) => invoke<ExchangeView>("contacts_exchange_view", { id }),
  /** Waits (minutes at most) until the codes can be compared. */
  contactsExchangeAwaitPeer: (id: string) => invoke<ExchangePrompt>("contacts_exchange_await_peer", { id }),
  /** The codes are the same. `fullCodeCompared`: all 20 digits were compared (required when `fullCodeRequired`). */
  contactsExchangeConfirm: (id: string, petname: string | null, fullCodeCompared = false) =>
    invoke<void>("contacts_exchange_confirm", { id, petname, fullCodeCompared }),
  /** Waits until the link is stored. */
  contactsExchangeAwaitDone: (id: string) => invoke<Contact>("contacts_exchange_await_done", { id }),
  /** The user refuses or leaves the screen. Safe at any time. */
  contactsExchangeCancel: (id: string) => invoke<void>("contacts_exchange_cancel", { id }),
  contactsRename: (peer: string, petname: string) => invoke<Contact>("contacts_rename", { peer, petname }),
  contactsSetFavourite: (peer: string, favourite: boolean) =>
    invoke<Contact>("contacts_set_favourite", { peer, favourite }),
  contactsRefreshAll: () => invoke<void>("contacts_refresh_all"),
  contactsRefreshDevices: (peer: string) => invoke<Contact>("contacts_refresh_devices", { peer }),
  contactsRemove: (peer: string) => invoke<void>("contacts_remove", { peer }),
  /** Removes the contact AND refuses every new exchange with it; blocking again retries the removal. */
  contactsBlock: (peer: string) => invoke<void>("contacts_block", { peer }),
  contactsUnblock: (peer: string) => invoke<void>("contacts_unblock", { peer }),
  /**
   * Queues an item of the feed (its title, text, link and files) for a contact, who has to accept: the same 3 s undo window as every
   * send (the job bar offers "Annuler"). A hidden item: confirm first, Rust then asks Windows Hello. The same item to the same
   * contact, already waiting, comes back as the job that is there (a double click).
   */
  contactsSendItem: (peer: string, itemId: string) =>
    invoke<JobView>("contacts_send_item", { peer, itemId }),
  /**
   * The "Sent to contacts" section of the feed: the offers sent, newest first, with the name this person
   * gives each recipient now. Empty while the contacts are not available and while the feed is filtered or
   * searched.
   */
  contactsSentView: (filter: ItemFilter, query: string) =>
    invoke<SentOffersView>("contacts_sent_view", { filter, query }),
  contactsWithdrawOffer: (offerId: string) => invoke<void>("contacts_withdraw_offer", { offerId }),
  /** Clears a finished sent offer from the list (local only). */
  contactsDismissOffer: (offerId: string) => invoke<void>("contacts_dismiss_offer", { offerId }),
  /** Reads the inbox (a "refresh" gesture). No file is downloaded. */
  contactsSyncInbox: () => invoke<InboxReport>("contacts_sync_inbox"),
  /** Imports the files of a request as an item of this space; returns the id of the item. */
  /** How many requests wait for an answer: a count and nothing else (the popover may show it). */
  contactsPendingCount: () => invoke<number>("contacts_pending_count"),
  /** The Requests screen. `chosen`: the card the person opened (the first pending one is expanded otherwise). */
  contactsRequestsView: (chosen: string | null = null) => invoke<RequestsView>("contacts_requests_view", { chosen }),
  /** The Requests screen is on: the toast that announced a request goes. */
  contactsRequestsSeen: () => invoke<void>("contacts_requests_seen"),
  /** Accepts: the files become an item (its id comes back). `keep` counts only if the sender suggested a keep time. */
  contactsRequestAccept: (offerId: string, keep: boolean) => invoke<string>("contacts_request_accept", { offerId, keep }),
  contactsRequestRefuse: (offerId: string) => invoke<void>("contacts_request_refuse", { offerId }),
  /** Refuses the request, then blocks its sender: ask first. */
  contactsRequestBlock: (offerId: string) => invoke<void>("contacts_request_block", { offerId }),
  contactsRequestDismiss: (offerId: string) => invoke<void>("contacts_request_dismiss", { offerId }),
  contactsItemProvenance: (itemId: string) => invoke<Provenance | null>("contacts_item_provenance", { itemId }),
};

/** Events emitted by the Rust side. */
export const events = {
  itemsChanged: (cb: (unread: number) => void): Promise<UnlistenFn> =>
    listen<number>("items-changed", (e) => cb(e.payload)),
  /** The devices, a history transfer or the state of the space changed. */
  spaceChanged: (cb: () => void): Promise<UnlistenFn> => listen("space-changed", () => cb()),
  /** The contacts, the requests received or the offers sent changed: read them again. Only sent when the relay offers contacts. */
  contactsChanged: (cb: () => void): Promise<UnlistenFn> => listen("contacts-changed", () => cb()),
  /** The course of "Add a contact" moved: read `contactsAddState` again (no payload: it holds codes). Big window only. */
  contactsAddChanged: (cb: () => void): Promise<UnlistenFn> => listen("contacts-add-changed", () => cb()),
  /** A relay removal is waiting: read it with `takeRelayNotices` (only a visible window does). */
  relayRevocations: (cb: () => void): Promise<UnlistenFn> => listen("relay-revocations", () => cb()),
  /** The session was locked, disconnected or put to sleep: mask every revealed or typed secret. */
  sessionLocked: (cb: () => void): Promise<UnlistenFn> => listen("session-locked", () => cb()),
  jobChanged: (cb: (job: JobView) => void): Promise<UnlistenFn> =>
    listen<JobView>("job-changed", (e) => cb(e.payload)),
  popoverShown: (cb: () => void): Promise<UnlistenFn> => listen("popover-shown", () => cb()),
  focusItem: (cb: (id: string) => void): Promise<UnlistenFn> =>
    listen<string>("focus-item", (e) => cb(e.payload)),
  prefillAvailable: (cb: () => void): Promise<UnlistenFn> =>
    listen("prefill-available", () => cb()),
  navigate: (cb: (tab: string) => void): Promise<UnlistenFn> =>
    listen<string>("navigate", (e) => cb(e.payload)),
  /** The self-update moved on (checking, downloading, ready...): the new state comes with it. */
  updateChanged: (cb: (view: UpdateView) => void): Promise<UnlistenFn> =>
    listen<UpdateView>("update-changed", (e) => cb(e.payload)),
  /** The departure (banner or dialog) changed: read `departureState` again. */
  departureChanged: (cb: () => void): Promise<UnlistenFn> =>
    listen("departure-changed", () => cb()),
  /** The pairing screen has something new: read `pairingState` again. */
  pairingChanged: (cb: () => void): Promise<UnlistenFn> => listen("pairing-changed", () => cb()),
  /** A `tomi-share://pair#` link arrived: `takePairLink` has its code. */
  pairLinkAvailable: (cb: () => void): Promise<UnlistenFn> =>
    listen("pair-link-available", () => cb()),
  /** A creation link arrived: `takeSetupLink` has its token. */
  setupLinkAvailable: (cb: () => void): Promise<UnlistenFn> =>
    listen("setup-link-available", () => cb()),
  notice: (cb: (err: AppError) => void): Promise<UnlistenFn> =>
    listen<AppError>("notice", (e) => cb(asAppError(e.payload))),
};

/**
 * Registers one or more async teardown-returning setups (`events.*`, `store.start()`, ...) and
 * returns a synchronous cleanup function safe to return from `onMount`. If the component unmounts
 * before a setup resolves, its cleanup runs as soon as it settles.
 */
export function listenAll(promises: Iterable<Promise<() => void>>): () => void {
  let gone = false;
  const stops: Array<() => void> = [];
  for (const p of promises) {
    void p.then(
      (stop) => {
        if (gone) stop();
        else stops.push(stop);
      },
      () => {},
    );
  }
  return () => {
    if (gone) return;
    gone = true;
    for (const stop of stops) stop();
    stops.length = 0;
  };
}
