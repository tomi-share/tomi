import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/feed/ProvenanceDisplayTest.kt: an item the person accepted from a contact:
// "From Léa" on its card, the level and the date on its detail screen, found by the name when searching, and an ordinary item otherwise.
// The item is made by the accepting device, so on that device it is "outgoing" for the feed: the source line and the delivery line must
// not say "sent from this phone".
final class CardSourcesTests: XCTestCase {
    private let phone = DeviceRef(id: "me", name: "iPhone de Karel")
    private let laptop = DeviceRef(id: "pc", name: "PC-Bureau")
    private let at = Date(timeIntervalSince1970: 1_764_583_200)
    private let accepted = Provenance(peerSpaceId: "peer-lea", petname: "Léa", level: .remote, acceptedAt: Date(timeIntervalSince1970: 1_764_588_600))

    private func file(source: DeviceRef? = nil, provenance: Provenance?? = nil, name: String = "devis.pdf", deliveries: [DeviceDelivery] = []) -> TomiItem {
        TomiItem.readable(
            id: "i", sourceDevice: source ?? phone, createdAt: at, attachments: [Attachment(name: name, mime: "application/pdf", size: 10)],
            deliveries: deliveries, provenance: provenance ?? accepted
        )
    }

    // MARK: The source line of a card

    func testAnAcceptedItemReadsFromTheContactNotFromThisDevice() {
        // On the accepting device the item is "outgoing" (its source device is this one).
        XCTAssertEqual(CardSources.of(file(source: phone), outgoing: true), .contact(petname: "Léa"))
    }

    func testAnAcceptedItemOnAnotherDeviceOfThePersonReadsFromTheContactToo() {
        XCTAssertEqual(CardSources.of(file(source: laptop), outgoing: false), .contact(petname: "Léa"))
    }

    func testTheNameIsTheOneGivenWhenAccepting() {
        var named = accepted
        named.petname = "Léa (travail)"
        XCTAssertEqual(CardSources.of(file(provenance: .some(named)), outgoing: false), .contact(petname: "Léa (travail)"))
    }

    func testAnItemWithoutProvenanceKeepsItsOwnSourceLine() {
        XCTAssertEqual(CardSources.of(file(provenance: .some(nil)), outgoing: true), .thisDevice)
        XCTAssertEqual(CardSources.of(file(source: laptop, provenance: .some(nil)), outgoing: false), .device(name: "PC-Bureau"))
    }

    func testAHiddenItemSaysWhoSentItToo() {
        let hidden = TomiItem.readable(id: "h", sourceDevice: phone, createdAt: at, text: RichText(plain: "pw"), secret: true, provenance: accepted)
        XCTAssertEqual(CardSources.provenance(hidden), accepted)
        XCTAssertEqual(CardSources.of(hidden, outgoing: true), .contact(petname: accepted.petname))
    }

    func testAnUnreadableItemHasNoProvenanceToShow() {
        let unreadable = TomiItem(id: "u", content: .unreadable(.updateRequired), sourceDevice: laptop, createdAt: at)
        XCTAssertNil(CardSources.provenance(unreadable))
        XCTAssertEqual(CardSources.of(unreadable, outgoing: false), .device(name: "PC-Bureau"))
    }

    func testTheNameOfAContactIsNotPrinted() {
        let source = CardSource.contact(petname: "Léa-PRIVATE")
        var dumped = ""
        dump(source, to: &dumped)
        for printed in [String(describing: source), String(reflecting: source), dumped] {
            XCTAssertFalse(printed.contains("PRIVATE"), printed)
        }
    }

    // MARK: The detail screen

    func testTheDetailShowsTheLevelAndTheDayOfAcceptance() {
        let shown = CardSources.provenance(file())
        XCTAssertEqual(shown, accepted)
        XCTAssertEqual(shown?.level, .remote)
        XCTAssertEqual(shown?.acceptedAt, Date(timeIntervalSince1970: 1_764_588_600))
    }

    func testAnOrdinaryItemHasNothingToShowThere() {
        XCTAssertNil(CardSources.provenance(file(provenance: .some(nil))))
    }

    // MARK: No delivery line

    func testAnAcceptedItemIsReceivedNotSent() {
        // Made by this device, nothing sent from it: a "Sent" line under "From Léa" would be a lie.
        XCTAssertEqual(DeliveryStatus.of(file(source: phone), localDeviceId: "me"), .received)
        XCTAssertEqual(DeliveryStatus.of(file(source: laptop), localDeviceId: "me"), .received)
        XCTAssertFalse(CardFooterLogic.showsDeliveryStatus(DeliveryStatus.of(file(source: phone), localDeviceId: "me"), expanded: true))
    }

    func testAnAcceptedItemWithAFailedOrExpiredDeliveryStillSaysSo() {
        func withDelivery(_ state: DeliveryState) -> TomiItem {
            file(source: phone, deliveries: [DeviceDelivery(deviceId: "pc", deviceName: "PC-Bureau", state: state)])
        }
        XCTAssertEqual(DeliveryStatus.of(withDelivery(.failed), localDeviceId: "me"), .failed)
        if case .expiredBeforeDelivery = DeliveryStatus.of(withDelivery(.expiredBeforeDelivery), localDeviceId: "me") {} else {
            XCTFail("an expired delivery is still told")
        }
        XCTAssertEqual(DeliveryStatus.of(withDelivery(.queued), localDeviceId: "me"), .queued)
        // Every delivery done (or none): received.
        XCTAssertEqual(DeliveryStatus.of(withDelivery(.delivered), localDeviceId: "me"), .received)
    }

    func testAnItemSentFromThisDeviceStillSaysSent() {
        XCTAssertEqual(DeliveryStatus.of(file(source: phone, provenance: .some(nil)), localDeviceId: "me"), .sent)
    }

    // MARK: Search

    func testTheSearchFindsAnAcceptedItemByTheNameOfTheContact() {
        let item = file()
        XCTAssertTrue(FeedFiltering.matchesQuery(item, "léa"))
        XCTAssertTrue(FeedFiltering.matchesQuery(item, "LÉA"))
        XCTAssertFalse(FeedFiltering.matchesQuery(item, "marc"))
        // Still found by its other fields.
        XCTAssertTrue(FeedFiltering.matchesQuery(item, "devis"))
        XCTAssertEqual(FeedFiltering.apply([item, file(provenance: .some(nil), name: "autre.pdf")], .all, "Léa"), [item])
    }

    func testAnItemWithoutProvenanceIsNotFoundByAContactName() {
        XCTAssertFalse(FeedFiltering.matchesQuery(file(provenance: .some(nil)), "Léa"))
    }

    func testAHiddenItemIsStillSearchedByItsSourceDeviceOnly() {
        let hidden = TomiItem.readable(id: "h", sourceDevice: phone, createdAt: at, text: RichText(plain: "pw"), secret: true, provenance: accepted)
        XCTAssertFalse(FeedFiltering.matchesQuery(hidden, "Léa"))
        XCTAssertTrue(FeedFiltering.matchesQuery(hidden, "iPhone"))
    }
}
