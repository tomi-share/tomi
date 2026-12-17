import Foundation
import TomiCore
import TomiKit
import XCTest
@testable import TomiRuntime

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/core/ContactsMappingTest.kt (and of SyncReportTest.kt for the record): the
// records of the contacts of the core, as the app's model (ContactsMapping.swift, CoreMapping.swift).
final class ContactsMappingTests: XCTestCase {
    private let peer = "11111111-2222-4333-8444-555555555555"
    private let ms: Int64 = 1_793_836_800_000

    private func ffiDevice(
        key: UInt8 = 7, fingerprint: String = "AAAA BBBB CCCC DDDD", capable: Bool = true, confirmed: Bool = true
    ) -> FfiContactDevice {
        FfiContactDevice(ed25519: Data(repeating: key, count: 32), fingerprint: fingerprint, contactCapable: capable, confirmed: confirmed)
    }

    private func ffiContact(
        state: ContactStateKind = .active, level: VerificationLevelKind? = .inPerson, lastUsedMs: Int64? = 1_793_836_800_000,
        devices: [FfiContactDevice]? = nil
    ) -> FfiContact {
        FfiContact(
            peerSpaceId: peer, petname: "Léa-PETNAME", presentedName: "Léa-PRESENTED", state: state, level: level, favourite: true,
            blocked: false, generation: 3, lastUsedMs: lastUsedMs, safetyCode: "9257 6426 4818 1552 7200",
            devices: devices ?? [ffiDevice()], needsVerification: false, canSend: state == .active
        )
    }

    private func ffiRequest(withContact: Bool = true, status: RequestStatusKind = .pending) -> FfiRequest {
        FfiRequest(
            offerId: "offer-1",
            contact: withContact ? FfiRequestContact(peerSpaceId: peer, petname: "Léa-PETNAME", level: .remote, fromNewDevice: true) : nil,
            status: status, receivedAtMs: 10, expiresAtMs: 20, handledElsewhere: false, reason: nil, itemId: nil,
            preview: FfiRequestPreview(names: ["a-SECRET.pdf", "b-SECRET.png"], sizes: [5, 6], count: 2, totalBytes: 11, keepSecs: 3600)
        )
    }

    private func ffiOffer(state: OfferStateKind = .notAccepted, dismissable: Bool = true) -> FfiOutgoingOffer {
        FfiOutgoingOffer(
            offerId: "offer-2", peerSpaceId: peer, state: state, createdAtMs: 1, atMs: 2, expiresAtMs: 3, nFiles: 2, totalBytes: 99,
            names: ["x-SECRET.txt", ""], withdrawable: false, dismissable: dismissable
        )
    }

    private func ffiItem(provenance: FfiProvenance?) -> FfiItem {
        FfiItem(
            id: "item-1",
            content: .readable(title: "t", text: TextContent(plain: "plain", html: nil, markdown: nil, sourceFormat: .plain), url: nil, attachments: [], secret: false),
            sourceDeviceId: "dev-pc", sourceDeviceName: "PC-Bureau", createdAtMs: 1_800_000_000_000, expiresAtMs: nil,
            readPolicy: .normal, read: false, outgoing: false, deliveries: [], pinned: false, pinnedAtMs: nil, archived: false,
            archivedAtMs: nil, provenance: provenance
        )
    }

    // MARK: Provenance

    func testTheProvenanceOfAnItemIsMapped() {
        let item = CoreMapping.item(ffiItem(provenance: FfiProvenance(peerSpaceId: peer, petname: "Léa", level: .inPerson, atMs: ms)))
        XCTAssertEqual(item.provenance, Provenance(peerSpaceId: peer, petname: "Léa", level: .inPerson, acceptedAt: Date(timeIntervalSince1970: 1_793_836_800)))
    }

    func testAnItemWithoutProvenanceStaysWithout() {
        XCTAssertNil(CoreMapping.item(ffiItem(provenance: nil)).provenance)
    }

    func testTheProvenanceDefaultsToNoneInTheBindings() {
        // The generated record has a default for the field (an older caller still compiles).
        let bare = FfiItem(
            id: "i", content: .readable(title: nil, text: nil, url: nil, attachments: [], secret: false), sourceDeviceId: "d",
            sourceDeviceName: "n", createdAtMs: 0, expiresAtMs: nil, readPolicy: .normal, read: false, outgoing: false, deliveries: [],
            pinned: false, pinnedAtMs: nil, archived: false, archivedAtMs: nil
        )
        XCTAssertNil(bare.provenance)
    }

    func testTheProvenanceNameIsTheOneOfAcceptanceAndTheLevelFollowsTheCore() {
        let remote = FfiProvenance(peerSpaceId: peer, petname: "Alex", level: .remote, atMs: 5)
        let p = CoreMapping.item(ffiItem(provenance: remote)).provenance
        XCTAssertEqual(p?.petname, "Alex")
        XCTAssertEqual(p?.level, .remote)
        XCTAssertEqual(p?.acceptedAt, Date(timeIntervalSince1970: 0.005))
    }

    // MARK: Contacts

    func testAContactIsMappedFieldForField() {
        let c = CoreMapping.contact(ffiContact(devices: [ffiDevice(key: 7), ffiDevice(key: 8, fingerprint: "1111 2222 3333 4444", capable: false, confirmed: false)]))
        XCTAssertEqual(c.peerSpaceId, peer)
        XCTAssertEqual(c.petname, "Léa-PETNAME")
        XCTAssertEqual(c.presentedName, "Léa-PRESENTED")
        XCTAssertEqual(c.state, .active)
        XCTAssertEqual(c.level, .inPerson)
        XCTAssertTrue(c.favourite)
        XCTAssertFalse(c.blocked)
        XCTAssertEqual(c.lastUsed, Date(timeIntervalSince1970: 1_793_836_800))
        XCTAssertEqual(c.safetyCode.groups(), ["9257", "6426", "4818", "1552", "7200"])
        XCTAssertEqual(c.devices.count, 2)
        XCTAssertEqual(c.devices[0].key, Data(repeating: 7, count: 32))
        XCTAssertEqual(c.devices[0].fingerprint, "AAAA BBBB CCCC DDDD")
        XCTAssertTrue(c.devices[0].capable && c.devices[0].confirmed)
        XCTAssertFalse(c.devices[1].capable || c.devices[1].confirmed)
        XCTAssertTrue(c.canSend)
        XCTAssertFalse(c.canSendHidden, "the core did not say so")
        XCTAssertFalse(c.needsVerification)
        var hidden = ffiContact()
        hidden.canSendHidden = true
        XCTAssertTrue(CoreMapping.contact(hidden).canSendHidden)
    }

    func testAContactWithoutLevelOrLastUseKeepsThemNil() {
        let c = CoreMapping.contact(ffiContact(level: nil, lastUsedMs: nil))
        XCTAssertNil(c.level)
        XCTAssertNil(c.lastUsed)
    }

    func testASuspendedLinkIsSuspendedAndCannotSend() {
        let c = CoreMapping.contact(ffiContact(state: .suspended, devices: []))
        XCTAssertEqual(c.state, .suspended)
        XCTAssertFalse(c.canSend)
    }

    func testARemovedLinkReadsAsSuspendedBecauseNothingCanBeSentToIt() {
        XCTAssertEqual(CoreMapping.contact(ffiContact(state: .removed)).state, .suspended)
    }

    func testEveryLevelPhaseStatusAndOfferStateIsMapped() {
        XCTAssertEqual(CoreMapping.verificationLevel(.inPerson), .inPerson)
        XCTAssertEqual(CoreMapping.verificationLevel(.remote), .remote)
        XCTAssertEqual(CoreMapping.verificationLevelKind(.inPerson), .inPerson)
        XCTAssertEqual(CoreMapping.verificationLevelKind(.remote), .remote)
        XCTAssertEqual(
            [ExchangePhaseKind.awaitPeer, .verify, .awaitConfirmation, .completing, .done, .cancelled, .failed].map(CoreMapping.exchangePhase),
            [ExchangePhase.awaitPeer, .verify, .awaitConfirmation, .completing, .done, .cancelled, .failed]
        )
        XCTAssertEqual(
            [RequestStatusKind.pending, .accepting, .accepted, .refused, .rejected, .expired].map { CoreMapping.request(ffiRequest(status: $0)).status },
            [RequestStatus.pending, .accepting, .accepted, .refused, .rejected, .expired]
        )
        XCTAssertEqual(
            [OfferStateKind.uploading, .pending, .accepted, .notAccepted, .withdrawn, .failed].map { CoreMapping.outgoingOffer(ffiOffer(state: $0)).state },
            [OfferState.uploading, .pending, .accepted, .notAccepted, .withdrawn, .failed]
        )
    }

    // MARK: Requests, offers, reports

    func testARequestIsMapped() throws {
        let r = CoreMapping.request(ffiRequest())
        XCTAssertEqual(r.offerId, "offer-1")
        XCTAssertEqual(r.from, RequestSender(peerSpaceId: peer, petname: "Léa-PETNAME", level: .remote))
        XCTAssertEqual(r.status, .pending)
        XCTAssertEqual(r.receivedAt, Date(timeIntervalSince1970: 0.010))
        XCTAssertEqual(r.expiresAt, Date(timeIntervalSince1970: 0.020))
        XCTAssertFalse(r.handledElsewhere)
        XCTAssertNil(r.reason)
        XCTAssertNil(r.itemId)
        let preview = try XCTUnwrap(r.preview)
        XCTAssertEqual(preview.files, [RequestFile(name: "a-SECRET.pdf", size: 5), RequestFile(name: "b-SECRET.png", size: 6)])
        XCTAssertEqual(preview.totalBytes, 11)
        XCTAssertEqual(preview.keepSuggestion, .seconds(3600))
        XCTAssertEqual(preview.message, .empty, "files alone carry no message")
        XCTAssertFalse(preview.hidden || preview.hasExecutable)
        XCTAssertEqual(preview.fileCount, 2)
    }

    func testAHiddenRequestHasACountAndASizeAndNothingElse() throws {
        var raw = ffiRequest()
        raw.preview?.names = []
        raw.preview?.sizes = []
        raw.preview?.count = 3
        raw.preview?.totalBytes = 42
        raw.preview?.hidden = true
        raw.preview?.hasExecutable = true
        let preview = try XCTUnwrap(CoreMapping.request(raw).preview)
        XCTAssertTrue(preview.hidden && preview.hasExecutable)
        XCTAssertEqual(preview.fileCount, 3)
        XCTAssertEqual(preview.totalBytes, 42)
        XCTAssertTrue(preview.files.isEmpty)
        XCTAssertEqual(preview.message, .empty)
    }

    func testTheMessageOfARequestIsMappedAndAnEmptyFieldIsNone() throws {
        var request = ffiRequest()
        var withMessage = try XCTUnwrap(request.preview)
        withMessage.title = "Courses"
        withMessage.text = "- pain"
        withMessage.markdown = true
        withMessage.url = ""
        withMessage.names = []
        withMessage.sizes = []
        withMessage.count = 0
        request.preview = withMessage
        let preview = try XCTUnwrap(CoreMapping.request(request).preview)
        XCTAssertEqual(preview.message, OfferMessage(title: "Courses", text: "- pain", markdown: true, url: nil))
        XCTAssertTrue(preview.files.isEmpty)
    }

    func testAnUnattributedRequestHasNoSenderAndAnAnsweredOneNoPreview() {
        var raw = ffiRequest(withContact: false)
        raw.preview = nil
        raw.itemId = "item"
        raw.reason = "offer_stale"
        let r = CoreMapping.request(raw)
        XCTAssertNil(r.from)
        XCTAssertNil(r.preview)
        XCTAssertEqual(r.itemId, "item")
        XCTAssertEqual(r.reason, "offer_stale")
    }

    func testAPreviewWithoutKeepSuggestionHasNone() {
        var raw = ffiRequest()
        raw.preview?.keepSecs = nil
        XCTAssertNil(CoreMapping.request(raw).preview?.keepSuggestion)
    }

    func testASizeThatIsMissingReadsAsZeroInsteadOfDroppingTheFile() {
        var raw = ffiRequest()
        raw.preview?.sizes = [5]
        XCTAssertEqual(
            CoreMapping.request(raw).preview?.files,
            [RequestFile(name: "a-SECRET.pdf", size: 5), RequestFile(name: "b-SECRET.png", size: 0)]
        )
    }

    func testASizeAboveInt64IsClamped() {
        var raw = ffiRequest()
        raw.preview?.sizes = [UInt64.max, 7]
        raw.preview?.totalBytes = UInt64.max
        let preview = CoreMapping.request(raw).preview
        XCTAssertEqual(preview?.files.map(\.size), [Int64.max, 7])
        XCTAssertEqual(preview?.totalBytes, Int64.max)
    }

    func testAnOutgoingOfferIsMapped() {
        let o = CoreMapping.outgoingOffer(ffiOffer())
        XCTAssertEqual(o.offerId, "offer-2")
        XCTAssertEqual(o.peerSpaceId, peer)
        XCTAssertEqual(o.state, .notAccepted)
        XCTAssertEqual(o.createdAt, Date(timeIntervalSince1970: 0.001))
        XCTAssertEqual(o.changedAt, Date(timeIntervalSince1970: 0.002))
        XCTAssertEqual(o.expiresAt, Date(timeIntervalSince1970: 0.003))
        XCTAssertEqual(o.fileCount, 2)
        XCTAssertEqual(o.totalBytes, 99)
        XCTAssertEqual(o.names, ["x-SECRET.txt", ""])
        XCTAssertFalse(o.withdrawable)
        XCTAssertTrue(o.dismissable)
        XCTAssertFalse(CoreMapping.outgoingOffer(ffiOffer(dismissable: false)).dismissable)
        XCTAssertFalse(o.hasMessage)
        XCTAssertEqual(o.message, .empty)
        XCTAssertTrue(o.sizes.isEmpty)
        XCTAssertFalse(o.hidden)
        var hidden = ffiOffer()
        hidden.hidden = true
        XCTAssertTrue(CoreMapping.outgoingOffer(hidden).hidden)
    }

    func testTheMessageAndSizesOfAnOutgoingOfferAreMapped() {
        var ffi = ffiOffer()
        ffi.title = "Devis"
        ffi.hasMessage = true
        ffi.text = ""
        ffi.url = "https://a.example"
        ffi.sizes = [5, UInt64.max]
        let o = CoreMapping.outgoingOffer(ffi)
        XCTAssertTrue(o.hasMessage)
        XCTAssertEqual(o.message, OfferMessage(title: "Devis", url: "https://a.example"))
        XCTAssertEqual(o.sizes, [5, Int64.max])
        var elsewhere = ffiOffer()
        elsewhere.hasMessage = true
        let mapped = CoreMapping.outgoingOffer(elsewhere)
        XCTAssertTrue(mapped.hasMessage && mapped.message.isEmpty, "sent from another device: a message exists but is not known here")
    }

    func testAnInboxReportIsMapped() {
        let report = CoreMapping.inboxReport(FfiInboxReport(newRequests: 1, rejected: 2, replayed: 3, closed: 4, offline: true, failed: 5))
        XCTAssertEqual(report, InboxReport(newRequests: 1, rejected: 2, replayed: 3, closed: 4, offline: true, failed: 5))
    }

    func testASyncReportKeepsTheCountOfNewRequestsAndNothingElse() {
        func record(_ newRequests: UInt32) -> FfiSyncReport {
            FfiSyncReport(
                alreadyRunning: false, eventsApplied: 9, newItems: 8, cursor: 7, fullResync: false, outboxPending: 6, offline: false,
                rotationRequired: false, newRequests: newRequests
            )
        }
        XCTAssertEqual(CoreMapping.syncReport(record(3)), SyncReport(newRequests: 3))
        XCTAssertEqual(CoreMapping.syncReport(record(0)), .none)
        XCTAssertEqual(CoreMapping.syncReport(record(UInt32.max)).newRequests, Int(UInt32.max))
    }

    func testTheReadOfTheCoreWithoutContactsLeavesNothingToShow() {
        let empty = ContactsSnapshot.empty
        XCTAssertFalse(empty.available)
        XCTAssertEqual(empty.contacts, [])
        XCTAssertEqual(empty.requests, [])
        XCTAssertEqual(empty.outgoingOffers, [])
    }
}
