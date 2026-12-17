import Foundation
import TomiCore
import TomiKit

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/core/ContactsMapping.kt.
//
// The UniFFI records of the contacts of the Rust core, as the app's own model. Like CoreMapping.swift, these conversions are the only
// place where the generated records are read, and each one is dropped as soon as it is converted: the description of a generated
// struct prints every field, the names of the contacts and of the files included. Nothing here logs, formats or keeps a record. The
// prompt of an exchange (the verification code, the safety code) is converted in RustContactExchange.swift only.

extension CoreMapping {
    static func verificationLevel(_ k: VerificationLevelKind) -> VerificationLevel {
        switch k {
        case .inPerson: .inPerson
        case .remote: .remote
        }
    }

    static func verificationLevelKind(_ l: VerificationLevel) -> VerificationLevelKind {
        switch l {
        case .inPerson: .inPerson
        case .remote: .remote
        }
    }

    static func exchangePhase(_ k: ExchangePhaseKind) -> ExchangePhase {
        switch k {
        case .awaitPeer: .awaitPeer
        case .verify: .verify
        case .awaitConfirmation: .awaitConfirmation
        case .completing: .completing
        case .done: .done
        case .cancelled: .cancelled
        case .failed: .failed
        }
    }

    /// A removed link is never listed; if the core ever handed one over, nothing could be sent to it: it reads as suspended.
    static func linkState(_ k: ContactStateKind) -> ContactLinkState {
        switch k {
        case .active: .active
        case .suspended, .removed: .suspended
        }
    }

    static func requestStatus(_ k: RequestStatusKind) -> RequestStatus {
        switch k {
        case .pending: .pending
        case .accepting: .accepting
        case .accepted: .accepted
        case .refused: .refused
        case .rejected: .rejected
        case .expired: .expired
        }
    }

    static func offerState(_ k: OfferStateKind) -> OfferState {
        switch k {
        case .uploading: .uploading
        case .pending: .pending
        case .accepted: .accepted
        case .notAccepted: .notAccepted
        case .withdrawn: .withdrawn
        case .failed: .failed
        }
    }

    static func contactDevice(_ d: FfiContactDevice) -> ContactDevice {
        ContactDevice(key: d.ed25519, fingerprint: d.fingerprint, capable: d.contactCapable, confirmed: d.confirmed)
    }

    static func contact(_ c: FfiContact) -> Contact {
        Contact(
            peerSpaceId: c.peerSpaceId,
            petname: c.petname,
            presentedName: c.presentedName,
            state: linkState(c.state),
            level: c.level.map(verificationLevel),
            favourite: c.favourite,
            blocked: c.blocked,
            lastUsed: c.lastUsedMs.map(date),
            safetyCode: SafetyCode(c.safetyCode),
            devices: c.devices.map(contactDevice),
            needsVerification: c.needsVerification,
            canSend: c.canSend,
            canSendHidden: c.canSendHidden
        )
    }

    static func requestSender(_ c: FfiRequestContact) -> RequestSender {
        RequestSender(peerSpaceId: c.peerSpaceId, petname: c.petname, level: c.level.map(verificationLevel))
    }

    static func requestPreview(_ p: FfiRequestPreview) -> RequestPreview {
        RequestPreview(
            // `names` and `sizes` are parallel lists; a size the core did not give reads as 0.
            files: p.hidden ? [] : p.names.enumerated().map { index, name in
                RequestFile(name: name, size: index < p.sizes.count ? Int64(clamping: p.sizes[index]) : 0)
            },
            totalBytes: Int64(clamping: p.totalBytes),
            keepSuggestion: p.keepSecs.map { Duration.seconds(Int64(clamping: $0)) },
            message: offerMessage(title: p.title, text: p.text, markdown: p.markdown, url: p.url),
            hidden: p.hidden,
            fileCount: Int(clamping: p.count),
            hasExecutable: p.hasExecutable
        )
    }

    /// The message of an offer; an empty field is none.
    static func offerMessage(title: String?, text: String?, markdown: Bool, url: String?) -> OfferMessage {
        OfferMessage(title: nonEmpty(title), text: nonEmpty(text), markdown: markdown, url: nonEmpty(url))
    }

    private static func nonEmpty(_ value: String?) -> String? {
        guard let value, !value.isEmpty else { return nil }
        return value
    }

    static func request(_ r: FfiRequest) -> ContactRequest {
        ContactRequest(
            offerId: r.offerId,
            from: r.contact.map(requestSender),
            status: requestStatus(r.status),
            receivedAt: date(r.receivedAtMs),
            expiresAt: date(r.expiresAtMs),
            handledElsewhere: r.handledElsewhere,
            reason: r.reason,
            itemId: r.itemId,
            preview: r.preview.map(requestPreview)
        )
    }

    static func outgoingOffer(_ o: FfiOutgoingOffer) -> OutgoingOffer {
        OutgoingOffer(
            offerId: o.offerId,
            peerSpaceId: o.peerSpaceId,
            state: offerState(o.state),
            createdAt: date(o.createdAtMs),
            changedAt: date(o.atMs),
            expiresAt: date(o.expiresAtMs),
            fileCount: Int(clamping: o.nFiles),
            totalBytes: Int64(clamping: o.totalBytes),
            names: o.names,
            withdrawable: o.withdrawable,
            dismissable: o.dismissable,
            message: offerMessage(title: o.title, text: o.text, markdown: o.markdown, url: o.url),
            hasMessage: o.hasMessage,
            sizes: o.sizes.map { Int64(clamping: $0) },
            hidden: o.hidden
        )
    }

    static func inboxReport(_ r: FfiInboxReport) -> InboxReport {
        InboxReport(
            newRequests: Int(clamping: r.newRequests), rejected: Int(clamping: r.rejected), replayed: Int(clamping: r.replayed),
            closed: Int(clamping: r.closed), offline: r.offline, failed: Int(clamping: r.failed)
        )
    }

    static func provenance(_ p: FfiProvenance) -> Provenance {
        Provenance(peerSpaceId: p.peerSpaceId, petname: p.petname, level: verificationLevel(p.level), acceptedAt: date(p.atMs))
    }

    static func syncReport(_ r: FfiSyncReport) -> SyncReport {
        SyncReport(newRequests: Int(clamping: r.newRequests))
    }
}
