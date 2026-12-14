import XCTest
@testable import TomiKit

// Port of the notification cases of apps/android/.../ui/ItemLogicTest.kt (tap action per kind, batching within 10 s).
final class NotificationLogicTests: XCTestCase {
    private let source = DeviceRef(id: "pc", name: "PC-Bureau")
    private let now = Date(timeIntervalSince1970: 1_793_872_800)

    private func item(text: RichText? = nil, url: String? = nil, attachments: [Attachment] = [], secret: Bool = false) -> TomiItem {
        .readable(id: "1", sourceDevice: source, createdAt: now, text: text, url: url, attachments: attachments, secret: secret)
    }

    func testNotificationTapDoesTheObviousAction() {
        XCTAssertEqual(NotificationTapAction.forItem(item(url: "https://a.example")), .openLink)
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: "court"))), .copyText)
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: String(repeating: "x", count: 200)))), .openCard)
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: "deux\nlignes"))), .openCard)
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: "a", html: "<b>a</b>"))), .openCard)
        XCTAssertEqual(NotificationTapAction.forItem(item(attachments: [Attachment(name: "a.jpg", mime: "image/jpeg", size: 1)])), .previewImage)
        XCTAssertEqual(NotificationTapAction.forItem(item(attachments: [Attachment(name: "a.pdf", mime: "application/pdf", size: 1)])), .openFile)
        // A code file is read in Tomi's own code screen: the notification opens the card instead of another app.
        XCTAssertEqual(NotificationTapAction.forItem(item(attachments: [Attachment(name: "main.rs", mime: "text/x-rust", size: 1)])), .openCard)
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: "pw"), secret: true)), .authenticateAndCopy)
    }

    private func device(_ id: String, mine: Bool = false) -> Device {
        Device(id: id, name: "Appareil \(id)", platform: .ios, lastActivity: nil, isThisDevice: mine)
    }

    func testAnotherDeviceJoiningIsAnnouncedOnlyWhenTheAppIsNotOnScreen() {
        var state = NewDeviceNotifierState()
        let first = [device("me", mine: true), device("pc")]
        XCTAssertTrue(state.update(devices: first, appVisible: false).isEmpty, "the first reading is the reference")
        XCTAssertTrue(state.update(devices: first, appVisible: false).isEmpty)
        let second = first + [device("tablet")]
        XCTAssertEqual(state.update(devices: second, appVisible: false).map(\.id), ["tablet"])
        XCTAssertTrue(state.update(devices: second, appVisible: false).isEmpty, "once")
        let third = second + [device("phone")]
        XCTAssertTrue(state.update(devices: third, appVisible: true).isEmpty, "the screen shows it")
        XCTAssertTrue(state.update(devices: third, appVisible: false).isEmpty, "and it is not announced afterwards")
    }

    func testADeviceTheSpaceDidNotVerifyIsNotAnnouncedUntilItIs() {
        var state = NewDeviceNotifierState()
        let me = device("me", mine: true)
        XCTAssertTrue(state.update(devices: [me], appVisible: false).isEmpty)
        var forged = device("ghost")
        forged.isVerified = false
        XCTAssertTrue(state.update(devices: [me, forged], appVisible: false).isEmpty)
        XCTAssertTrue(state.update(devices: [me, forged], appVisible: false).isEmpty)
        XCTAssertEqual(state.update(devices: [me, device("ghost")], appVisible: false).map(\.id), ["ghost"])
    }

    func testAKnownDeviceTheRelayMakesLookUnverifiedForAMomentIsNotAnnouncedWhenVerifiedAgain() {
        var state = NewDeviceNotifierState()
        let me = device("me", mine: true)
        let pc = device("pc")
        XCTAssertTrue(state.update(devices: [me, pc], appVisible: false).isEmpty)
        var shaky = pc
        shaky.isVerified = false
        XCTAssertTrue(state.update(devices: [me, shaky], appVisible: false).isEmpty)
        XCTAssertTrue(state.update(devices: [me, pc], appVisible: false).isEmpty)
    }

    func testTheDevicesOfAJoinOrAnUnreadListAreNotNews() {
        var state = NewDeviceNotifierState()
        XCTAssertTrue(state.update(devices: [], appVisible: false).isEmpty)
        XCTAssertTrue(state.update(devices: [device("pc")], appVisible: false).isEmpty, "this device is not in the list yet")
        XCTAssertTrue(state.update(devices: [device("me", mine: true), device("pc")], appVisible: false).isEmpty, "reference")
        var joined = NewDeviceNotifierState()
        XCTAssertTrue(joined.update(devices: [device("me", mine: true)], appVisible: false).isEmpty)
        XCTAssertTrue(joined.update(devices: [device("me", mine: true), device("pc")], appVisible: false, importing: true).isEmpty)
        joined.reset()
        XCTAssertTrue(joined.update(devices: [device("me", mine: true), device("pc"), device("tablet")], appVisible: false).isEmpty)
    }

    /// A link item whose URL is not http(s) (a paired device can send anything) opens the card, never another app.
    func testNotificationTapOnALinkOpensOnlyHttpUrls() {
        for url in ["http://a.example/x", "HTTPS://a.example"] {
            XCTAssertEqual(NotificationTapAction.forItem(item(url: url)), .openLink, url)
        }
        for url in ["shortcuts://run-shortcut?name=x", "facetime://+33123456789", "javascript:alert(1)", "tomi-share://open", "https://", "not a url"] {
            XCTAssertEqual(NotificationTapAction.forItem(item(url: url)), .openCard, url)
        }
    }

    /// Added for Swift: "\r\n" is one Character that is not "\n"; it still counts as a line break.
    func testShortTextLimitsAndCrLfLineBreak() {
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: String(repeating: "x", count: 140)))), .copyText)
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: String(repeating: "x", count: 141)))), .openCard)
        XCTAssertEqual(NotificationTapAction.forItem(item(text: RichText(plain: "a\r\nb"))), .openCard)
    }

    func testArrivalsLessThanTenSecondsApartAreGrouped() {
        let batcher = NotificationBatcher()
        XCTAssertEqual(batcher.onArrival(itemId: "a", nowMs: 0), .single)
        XCTAssertEqual(batcher.onArrival(itemId: "b", nowMs: 9_000), .summary(itemIds: ["a", "b"]))
        XCTAssertEqual(batcher.onArrival(itemId: "c", nowMs: 18_000), .summary(itemIds: ["a", "b", "c"]))
        // A quiet period of 10 s or more starts a new batch.
        XCTAssertEqual(batcher.onArrival(itemId: "d", nowMs: 28_000), .single)
    }
}

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/notify/IncomingNotificationsSummaryTest.kt and the content rules of
// IncomingNotifications.kt.
final class IncomingNotifierTests: XCTestCase {
    private let office = DeviceRef(id: "pc", name: "PC-Bureau")
    private let phone = DeviceRef(id: "phone", name: "iPhone")

    private func item(_ id: String, from: DeviceRef? = nil, read: Bool = false, secret: Bool = false) -> TomiItem {
        TomiItem.readable(id: id, sourceDevice: from ?? office, createdAt: Date(), text: RichText(plain: "texte \(id)"),
                          secret: secret, read: read)
    }

    func testTheExistingHistoryNotifiesNothing() {
        var state = IncomingNotifierState()
        XCTAssertEqual(state.update(items: [item("a"), item("b")], localDeviceId: "phone", appVisible: false).show, [])
    }

    func testANewUnreadItemFromAnotherDeviceIsShownOldestFirst() {
        var state = IncomingNotifierState()
        _ = state.update(items: [item("a")], localDeviceId: "phone", appVisible: false)
        let update = state.update(
            items: [item("c"), item("b"), item("mine", from: phone), item("seen", read: true), item("a")],
            localDeviceId: "phone", appVisible: false
        )
        XCTAssertEqual(update.show.map(\.id), ["b", "c"])
    }

    func testNothingIsShownWhileTheAppIsOnScreen() {
        var state = IncomingNotifierState()
        _ = state.update(items: [], localDeviceId: "phone", appVisible: true)
        XCTAssertEqual(state.update(items: [item("a")], localDeviceId: "phone", appVisible: true).show, [])
    }

    func testTheHistoryImportedAfterThePairingIsNotNotifiedButIsKnownAfterwards() {
        var state = IncomingNotifierState()
        _ = state.update(items: [], localDeviceId: "phone", appVisible: false)
        let imported = state.update(items: [item("old1"), item("old2")], localDeviceId: "phone", appVisible: false, importing: true)
        XCTAssertEqual(imported.show, [])
        // Once the grace is over, only what is new since then is shown.
        let later = state.update(items: [item("new"), item("old1"), item("old2")], localDeviceId: "phone", appVisible: false)
        XCTAssertEqual(later.show.map(\.id), ["new"])
    }

    func testANotificationIsTakenDownOnceReadElsewhereOrGone() {
        var state = IncomingNotifierState()
        _ = state.update(items: [], localDeviceId: "phone", appVisible: false)
        _ = state.update(items: [item("a"), item("b")], localDeviceId: "phone", appVisible: false)
        let update = state.update(items: [item("a", read: true)], localDeviceId: "phone", appVisible: false)
        XCTAssertEqual(update.cancel, ["a", "b"])
        XCTAssertEqual(state.update(items: [], localDeviceId: "phone", appVisible: false).cancel, [])
    }

    func testANotificationIsTakenDownOnceItsItemIsArchived() {
        var state = IncomingNotifierState()
        _ = state.update(items: [], localDeviceId: "phone", appVisible: false)
        XCTAssertEqual(state.update(items: [item("a"), item("b")], localDeviceId: "phone", appVisible: false).show.count, 2)
        // "a" is put away without being read (here, or on another device): nothing to announce any more.
        var archived = item("a")
        archived.archived = true
        let update = state.update(items: [archived, item("b")], localDeviceId: "phone", appVisible: false)
        XCTAssertEqual(update.cancel, ["a"])
        XCTAssertEqual(update.show, [])
        // Taken down once, and not shown again when it comes back out of the archives.
        XCTAssertEqual(state.update(items: [item("a"), item("b")], localDeviceId: "phone", appVisible: false), .init())
    }

    func testAnItemThatExpiredLeavesTheListAndItsNotificationGoes() {
        var state = IncomingNotifierState()
        _ = state.update(items: [], localDeviceId: "phone", appVisible: false)
        _ = state.update(items: [item("a")], localDeviceId: "phone", appVisible: false)
        // The core drops an expired item from the list: the same path as a deletion.
        XCTAssertEqual(state.update(items: [], localDeviceId: "phone", appVisible: true).cancel, ["a"], "even with the app on screen")
    }

    func testAnItemThatArrivesAlreadyArchivedIsNotAnnounced() {
        var state = IncomingNotifierState()
        _ = state.update(items: [], localDeviceId: "phone", appVisible: false)
        var archived = item("a")
        archived.archived = true
        XCTAssertEqual(state.update(items: [archived], localDeviceId: "phone", appVisible: false).show, [])
    }

    func testAnUnreadableItemIsAnnouncedLikeAHiddenOne() {
        // It may well be a hidden one: no device name, no content, no button.
        let unreadable = TomiItem(id: "u", content: .unreadable(.updateRequired), sourceDevice: office, createdAt: Date())
        let content = IncomingNotificationContent.forItem(unreadable)
        XCTAssertEqual(content.titleKey, "notif_public_title")
        XCTAssertNil(content.titleArgument)
        XCTAssertEqual(content.body, .key("notif_body_unreadable"))
        XCTAssertNil(content.secondary)
        XCTAssertEqual(content.group, .secrets)
    }

    func testAHiddenItemSaysNothingNotEvenTheDeviceName() {
        let content = IncomingNotificationContent.forItem(item("s", secret: true))
        XCTAssertEqual(content.group, .secrets)
        XCTAssertEqual(content.titleKey, "notif_public_title")
        XCTAssertNil(content.titleArgument)
        XCTAssertEqual(content.body, .key("notif_body_secret"))
        XCTAssertNil(content.secondary, "copying a secret needs the app (biometrics)")
    }

    // Port of the concealed cases of apps/android/app/src/test/java/eu/shaffe/tomi/notify/NotificationContentTest.kt.
    func testAnAfterFirstReadItemThatIsNotHiddenIsAnnouncedLikeAHiddenOne() {
        // Another client may send one: its first copy, open or share deletes it everywhere.
        let texts = TomiItem.readable(id: "r", sourceDevice: office, createdAt: Date(), text: RichText(plain: "une fois"),
                                      readPolicy: .afterFirstRead)
        let link = TomiItem.readable(id: "l", sourceDevice: office, createdAt: Date(), url: "https://example.org/a",
                                     readPolicy: .afterFirstRead)
        let file = TomiItem.readable(id: "f", sourceDevice: office, createdAt: Date(),
                                     attachments: [Attachment(name: "a.pdf", mime: "application/pdf", size: 1)],
                                     readPolicy: .afterFirstRead)
        for item in [texts, link, file] {
            XCTAssertTrue(IncomingNotificationContent.isConcealed(item), item.id)
            let content = IncomingNotificationContent.forItem(item)
            XCTAssertEqual(content.group, .secrets, item.id)
            XCTAssertEqual(content.titleKey, "notif_public_title", item.id)
            XCTAssertNil(content.titleArgument, item.id)
            XCTAssertEqual(content.body, .key("notif_body_generic"), item.id)
            XCTAssertNil(content.secondary, item.id)
            XCTAssertEqual(NotificationTapAction.forItem(item), .openCard, "a tap must not consume \(item.id)")
        }
    }

    func testOnlyHiddenUnreadableAndAfterFirstReadItemsAreConcealed() {
        XCTAssertTrue(IncomingNotificationContent.isConcealed(item("s", secret: true)))
        XCTAssertTrue(IncomingNotificationContent.isConcealed(
            TomiItem(id: "u", content: .unreadable(.updateRequired), sourceDevice: office, createdAt: Date())
        ))
        XCTAssertFalse(IncomingNotificationContent.isConcealed(item("t")))
    }

    func testAHiddenItemWithOnlyFilesOpensItsCardAndDoesNotSayTapToCopy() {
        let files = TomiItem.readable(id: "h", sourceDevice: office, createdAt: Date(),
                                      attachments: [Attachment(name: "a.pdf", mime: "application/pdf", size: 1)], secret: true)
        XCTAssertEqual(NotificationTapAction.forItem(files), .openCard)
        let content = IncomingNotificationContent.forItem(files)
        XCTAssertEqual(content.titleKey, "notif_public_title")
        XCTAssertEqual(content.body, .key("notif_body_generic"))
        XCTAssertNil(content.secondary)
        // A hidden link has something to copy.
        let link = TomiItem.readable(id: "k", sourceDevice: office, createdAt: Date(), url: "https://example.org/a", secret: true)
        XCTAssertEqual(NotificationTapAction.forItem(link), .authenticateAndCopy)
        XCTAssertEqual(IncomingNotificationContent.forItem(link).body, .key("notif_body_secret"))
    }

    func testTheOtherKindsSayWhatTheyAreAndWhereFrom() {
        let link = IncomingNotificationContent.forItem(
            TomiItem.readable(id: "l", sourceDevice: office, createdAt: Date(), url: "https://example.org/a")
        )
        XCTAssertEqual(link.titleKey, "notif_title_link")
        XCTAssertEqual(link.titleArgument, "PC-Bureau")
        XCTAssertEqual(link.body, .text("example.org"))
        XCTAssertEqual(link.secondary, .copy)
        let text = IncomingNotificationContent.forItem(item("t"))
        XCTAssertEqual(text.group, .text)
        XCTAssertEqual(text.body, .text("texte t"))
        XCTAssertEqual(text.secondary, .view, "a short text is copied by a tap; the button opens it")
        let long = IncomingNotificationContent.forItem(
            TomiItem.readable(id: "x", sourceDevice: office, createdAt: Date(), text: RichText(plain: String(repeating: "a", count: 300)))
        )
        XCTAssertEqual(long.body, .text(String(repeating: "a", count: 120)))
    }
}

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/notify/PairingGraceTest.kt: the history imported right after
// the pairing is not announced as a burst of notifications.
final class PairingGraceTests: XCTestCase {
    private var now = Date(timeIntervalSince1970: 1)
    private var grace = PairingGrace(grace: 60)

    private func importing(_ paired: Bool) -> Bool { grace.isImporting(paired: paired, now: now) }

    func testADeviceAlreadyPairedAtStartNeverHasAGracePeriod() {
        XCTAssertFalse(importing(true))
        now += 0.001
        XCTAssertFalse(importing(true))
    }

    func testADeviceThatJoinsWhileRunningIsImportingDuringTheGraceThenNot() {
        XCTAssertFalse(importing(false))
        XCTAssertTrue(importing(true))
        now += 59
        XCTAssertTrue(importing(true))
        now += 2
        XCTAssertFalse(importing(true), "a real item that arrives later notifies again")
        now += 0.01
        XCTAssertFalse(importing(true))
    }

    func testLeavingTheSpaceEndsTheGrace() {
        _ = importing(false)
        XCTAssertTrue(importing(true))
        XCTAssertFalse(importing(false))
        XCTAssertFalse(importing(false))
    }
}
