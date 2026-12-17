import Foundation
import TomiKit
import TomiRuntime
import XCTest
@testable import Tomi

/// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/send/SendViewModelRecipientTest.kt: the recipient of the send screen: the person's
/// own devices until they choose a contact, never restored; hidden content goes to a contact only once confirmed; a send to a contact goes
/// through the offer coordinator, a send to the devices is exactly what it was.
@MainActor
final class SendRecipientTests: XCTestCase {
    private let peerA = FakeContactsCore.peerA
    private var lea: Recipient { .contact(peer: peerA, petname: "Léa") }

    private final class RecordingSendScheduler: SendScheduling {
        var scheduled: [String] = []
        func schedule(itemId: String, deadline: UndoDeadline) { scheduled.append(itemId) }
        func ensureScheduled(itemId: String, createdAt: Date) {}
        func cancel(itemId: String) {}
    }

    private struct NoFiles: AttachmentStaging {
        func stage(draftId: String, files: [SharedFile]) async -> StagedAttachments { StagedAttachments(attachments: [], skipped: 0) }
        func cleanup(draftId: String) {}
    }

    private struct Harness {
        let model: SendViewModel
        let contacts: FakeContactsCore
        let core: PreviewCore
        let sendScheduler: RecordingSendScheduler
        let offerScheduler: RecordingOfferScheduler
        let offerStaging: MemoryOfferStaging
        let picked: PickedFiles
    }

    private var root: URL!

    private func harness(_ list: [Contact], available: Bool = true) -> Harness {
        let fake = FakeContactsCore(available: available)
        fake.state.contacts = list
        let core = PreviewCore(items: [], localDevice: PreviewFixtures.phone)
        core.isDemo = false
        core.contactsCore = fake
        let sendScheduler = RecordingSendScheduler()
        let sendCoordinator = SendCoordinator(core: core, scheduler: sendScheduler, staging: NoFiles(), newId: { "item-1" })
        let offerScheduler = RecordingOfferScheduler()
        let offerStaging = MemoryOfferStaging()
        let offers = ContactOfferCoordinator(
            contacts: fake, scheduler: offerScheduler, staging: offerStaging, outcomes: ContactSendOutcomes(), newId: { "draft-1" }
        )
        root = FileManager.default.temporaryDirectory.appendingPathComponent("send-recipient-\(UUID().uuidString)", isDirectory: true)
        let picked = PickedFiles(root: root.appendingPathComponent("picked"))
        addTeardownBlock { [root] in try? FileManager.default.removeItem(at: root!) }
        let model = SendViewModel(core: core, coordinator: sendCoordinator, contactOffers: offers, picked: picked)
        return Harness(
            model: model, contacts: fake, core: core, sendScheduler: sendScheduler, offerScheduler: offerScheduler,
            offerStaging: offerStaging, picked: picked
        )
    }

    private func contact(_ name: String = "Léa", state: ContactLinkState = .active) -> Contact {
        FakeContactsCore.fakeContact(peer: peerA, petname: name, state: state)
    }

    /// A file of the draft, as the screen has it: a copy inside the app.
    private func file(_ h: Harness, _ name: String = "devis.pdf", size: Int64? = nil) async throws -> SharedFile {
        let made = await h.picked.importData(Data("bytes".utf8), name: name)
        var shared = try XCTUnwrap(made)
        if let size { shared.size = size }
        return shared
    }

    // MARK: The default

    func testADraftStartsOnMyDevicesAndTheSectionListsTheContacts() {
        let h = harness([contact()])
        XCTAssertEqual(h.model.recipient, .myDevices)
        XCTAssertEqual(h.model.contactChoices.map(\.petname), ["Léa"])
    }

    func testANewViewModelStartsOnMyDevicesAgainWhateverTheLastOneChose() {
        let first = harness([contact()])
        first.model.onRecipientChange(lea)
        XCTAssertEqual(first.model.recipient, lea)
        // Nothing carries the choice over: not a preference, not the contact's "recent".
        var used = contact()
        used.lastUsed = Date()
        let second = harness([used])
        XCTAssertEqual(second.model.recipient, .myDevices)
    }

    func testALinkThatFillsADraftStartsItOnMyDevices() {
        let h = harness([contact()])
        h.model.onRecipientChange(lea)
        h.model.prefill(title: nil, url: "https://a.example", text: nil, droppedParameters: false)
        XCTAssertEqual(h.model.recipient, .myDevices, "a link never fills text under a contact")
        XCTAssertEqual(h.model.text, "https://a.example")
    }

    func testTheSectionIsHiddenInTheDemoAndWithoutContacts() {
        let demo = harness([contact()])
        demo.core.isDemo = true
        XCTAssertTrue(demo.model.contactChoices.isEmpty)
        XCTAssertTrue(harness([contact()], available: false).model.contactChoices.isEmpty)
        XCTAssertFalse(RecipientLogic.showsSection(harness([]).model.contactChoices))
    }

    // MARK: What a contact allows

    func testHiddenContentGoesToAContactOnlyOnceItWasConfirmedForThatContact() async throws {
        let h = harness([contact()])
        h.model.onTextChange("mot de passe")
        h.model.onAttach([try await file(h, "cni.pdf")])
        h.model.onSecretChange(true)
        h.model.onRecipientChange(lea)
        XCTAssertEqual(h.model.contactToConfirm, lea)
        XCTAssertTrue(h.model.canSend)

        await h.model.send()
        await h.model.send(confirmedPeer: "another")
        XCTAssertTrue(h.offerStaging.dirs.isEmpty, "not confirmed, or for another contact: nothing")
        XCTAssertFalse(h.model.leaveAfterSend)

        await h.model.send(confirmedPeer: peerA)
        let manifest = try XCTUnwrap(h.offerStaging.read(draftId: "draft-1"))
        XCTAssertTrue(manifest.secret, "told to the core as hidden")
        XCTAssertEqual(manifest.message.text, "mot de passe")
        XCTAssertEqual(manifest.files.map(\.name), ["cni.pdf"])
        XCTAssertTrue(h.sendScheduler.scheduled.isEmpty)
        // Undo gives the hidden draft back as it was, the next send asks again.
        await h.model.undo()
        XCTAssertTrue(h.model.secret)
        XCTAssertEqual(h.model.contactToConfirm, lea)
    }

    func testNothingIsAskedForContentThatIsNotHiddenNorForMyDevices() {
        let h = harness([contact()])
        h.model.onTextChange("bonjour")
        h.model.onRecipientChange(lea)
        XCTAssertNil(h.model.contactToConfirm)
        h.model.onRecipientChange(.myDevices)
        h.model.onSecretChange(true)
        XCTAssertNil(h.model.contactToConfirm)
    }

    func testAConcealedPasteUnderAContactHidesTheContentAndKeepsTheContactWhoHasToBeConfirmed() async {
        let h = harness([contact()])
        h.model.onRecipientChange(lea)
        h.model.onPasted(plain: "hunter2", html: nil, concealed: true)
        XCTAssertTrue(h.model.secret && h.model.secretLocked)
        XCTAssertEqual(h.model.recipient, lea)
        XCTAssertNil(h.model.notice)
        await h.model.send()
        XCTAssertTrue(h.offerStaging.dirs.isEmpty)
    }

    func testHiddenContentForAContactWhoseTomiCannotReadItIsNotSentHiddenOrNot() async {
        var older = contact()
        older.canSendHidden = false
        let h = harness([older])
        h.model.onTextChange("mot de passe")
        h.model.onSecretChange(true)
        h.model.onRecipientChange(lea)
        XCTAssertEqual(h.model.recipientRules.hint, .hiddenNotSupported)
        XCTAssertFalse(h.model.canSend)

        await h.model.send(confirmedPeer: peerA)

        XCTAssertTrue(h.offerStaging.dirs.isEmpty)
        XCTAssertTrue(h.sendScheduler.scheduled.isEmpty)
        XCTAssertEqual(h.model.text, "mot de passe", "the draft stays as it is")
        XCTAssertEqual(h.model.recipient, lea)
    }

    // MARK: "Send" on a contact's page

    func testSendOnAContactsPageChoosesTheContactAndKeepsTheDraftInProgress() async throws {
        let h = harness([contact()])
        h.model.onTitleChange("Devis")
        h.model.onTextChange("Voici le devis.")
        h.model.onAttach([try await file(h)])
        h.model.onExpiryChange(.day7)

        h.model.chooseContact(lea)

        XCTAssertEqual(h.model.recipient, lea)
        XCTAssertEqual(h.model.title, "Devis")
        XCTAssertEqual(h.model.text, "Voici le devis.")
        XCTAssertEqual(h.model.attachments.count, 1)
        XCTAssertEqual(h.model.expiry, .day7, "a choice a contact can have is kept")
        XCTAssertEqual(h.model.recipientRules.hint, .approval)
        XCTAssertTrue(h.model.canSend)
        XCTAssertNil(h.model.notice, "nothing to tell")
    }

    func testSendOnAContactsPageWithAnEmptyDraftOpensItForThatContactWithNothingToSendYet() {
        let h = harness([contact()])
        h.model.chooseContact(lea)
        XCTAssertEqual(h.model.recipient, lea)
        XCTAssertFalse(h.model.canSend)
    }

    func testSendOnAContactsPageKeepsAHiddenDraftHidden() {
        let h = harness([contact()])
        h.model.onTextChange("mot de passe")
        h.model.onSecretChange(true)

        h.model.chooseContact(lea)

        XCTAssertEqual(h.model.recipient, lea)
        XCTAssertTrue(h.model.secret)
        XCTAssertEqual(h.model.text, "mot de passe")
        XCTAssertEqual(h.model.contactToConfirm, lea)
    }

    func testATitleATextAndALinkGoToAContactWithTheFiles() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h)])
        h.model.onRecipientChange(lea)
        h.model.onTitleChange("Devis")
        h.model.onTextChange("Voici le devis.\nÀ signer.")
        XCTAssertTrue(h.model.canSend)
        XCTAssertEqual(h.model.recipientRules.hint, .approval)

        await h.model.send()

        let manifest = try XCTUnwrap(h.offerStaging.read(draftId: "draft-1"))
        XCTAssertEqual(manifest.message.title, "Devis")
        XCTAssertEqual(manifest.message.text, "Voici le devis.\nÀ signer.")
        XCTAssertFalse(manifest.message.markdown)
        XCTAssertEqual(manifest.files.map(\.name), ["devis.pdf"])
    }

    func testAMessageWithNoFileGoesToAContactALinkAsALinkAndMarkdownAsMarkdown() async throws {
        let h = harness([contact()])
        h.model.onRecipientChange(lea)
        XCTAssertFalse(h.model.canSend, "nothing to send yet")
        h.model.onTextChange("https://a.example/devis")
        XCTAssertTrue(h.model.canSend)

        await h.model.send()

        let link = try XCTUnwrap(h.offerStaging.read(draftId: "draft-1"))
        XCTAssertEqual(link.message.url, "https://a.example/devis")
        XCTAssertTrue(link.files.isEmpty)

        let md = harness([contact()])
        md.model.onRecipientChange(lea)
        md.model.onTextChange("# Courses\n- pain\n- lait")
        await md.model.send()
        let manifest = try XCTUnwrap(md.offerStaging.read(draftId: "draft-1"))
        XCTAssertEqual(manifest.message.text, "# Courses\n- pain\n- lait")
        XCTAssertTrue(manifest.message.markdown)
    }

    func testALongTextGoesToAContactAsItGoesToMyDevices() async throws {
        let h = harness([contact()])
        h.model.onRecipientChange(lea)
        // Over the old 10 240 bytes of a contact: only the 1 MiB of an item counts, and the core checks it.
        h.model.onTextChange(String(repeating: "é", count: 5_121))
        XCTAssertTrue(h.model.canSend)
        XCTAssertEqual(h.model.recipientRules.hint, .approval)
        await h.model.send()
        let manifest = try XCTUnwrap(h.offerStaging.read(draftId: "draft-1"))
        XCTAssertEqual(manifest.message.text, String(repeating: "é", count: 5_121))
    }

    func testTheExpiryOfAContactNeverIsAfterReading() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h)])
        h.model.onRecipientChange(lea)
        h.model.onExpiryChange(.afterFirstRead)
        XCTAssertEqual(h.model.expiry, .never)
        h.model.onExpiryChange(.day7)
        XCTAssertEqual(h.model.expiry, .day7)
        XCTAssertEqual(h.model.expiryOptions, [.never, .hour1, .day1, .day7, .day30])
    }

    // MARK: Sending

    func testASendToAContactGoesThroughTheOfferCoordinatorAndNotTheOutboxOfTheDevices() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h, "devis.pdf"), try await file(h, "plan.png")])
        h.model.onRecipientChange(lea)
        h.model.onExpiryChange(.day7)

        await h.model.send()

        XCTAssertEqual(h.offerScheduler.scheduled.first?.0, "draft-1")
        let manifest = try XCTUnwrap(h.offerStaging.read(draftId: "draft-1"))
        XCTAssertEqual(manifest.peer, peerA)
        XCTAssertEqual(manifest.keepSecs, 7 * 86_400)
        XCTAssertEqual(manifest.files.map(\.name), ["devis.pdf", "plan.png"])
        XCTAssertTrue(h.sendScheduler.scheduled.isEmpty, "the items of the devices are untouched")
        let stored = try await h.core.getItem(id: "item-1")
        XCTAssertNil(stored)
        // The screen hands over to the feed with the banner, and the draft is a new one on my devices.
        XCTAssertTrue(h.model.leaveAfterSend)
        XCTAssertNotNil(h.model.submission)
        // The same 3 s window as a send to the devices: the banner and the job share one deadline.
        XCTAssertEqual(h.model.submission?.deadline.windowMs, SendCoordinator.undoWindowMs)
        XCTAssertTrue(h.model.attachments.isEmpty)
        XCTAssertEqual(h.model.recipient, .myDevices)
        XCTAssertEqual(h.model.expiry, .never)
        // The core was not called yet: the undo window is not over.
        XCTAssertTrue(h.contacts.calls.allSatisfy { !$0.hasPrefix("sendOffer") })
    }

    func testASendToMyDevicesIsWhatItAlwaysWas() async {
        let h = harness([contact()])
        h.model.onTextChange("bonjour")

        await h.model.send()

        XCTAssertEqual(h.sendScheduler.scheduled, ["item-1"])
        XCTAssertTrue(h.core.calls.contains("enqueue:item-1"))
        XCTAssertTrue(h.offerScheduler.scheduled.isEmpty)
        XCTAssertTrue(h.offerStaging.dirs.isEmpty)
        XCTAssertTrue(h.contacts.calls.isEmpty)
        XCTAssertTrue(h.model.leaveAfterSend)
    }

    func testUndoOfASendToAContactStopsTheJobWipesTheStagingAndGivesTheDraftBackWithItsRecipient() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h, "devis.pdf")])
        h.model.onRecipientChange(lea)
        await h.model.send()

        await h.model.undo()

        XCTAssertEqual(h.offerScheduler.cancelled, ["draft-1"])
        XCTAssertTrue(h.offerStaging.dirs.isEmpty)
        XCTAssertEqual(h.model.attachments.map(\.file.name), ["devis.pdf"])
        XCTAssertEqual(h.model.recipient, lea)
        XCTAssertNil(h.model.submission)
    }

    func testUndoAfterASendToMyDevicesThatFollowsASendToAContactIsAboutThatItemAndLeavesTheOfferAlone() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h, "devis.pdf")])
        h.model.onRecipientChange(lea)
        await h.model.send()
        // Within the window of the offer, another draft goes to the person's own devices: the banner is that item's now.
        h.model.onTextChange("bonjour")
        await h.model.send()

        await h.model.undo()

        XCTAssertTrue(h.offerScheduler.cancelled.isEmpty, "the undo of another send does not cancel the offer")
        XCTAssertNotNil(h.offerStaging.read(draftId: "draft-1"), "the offer still waits for its job")
        XCTAssertTrue(h.core.calls.contains("cancelIfQueued:item-1"), "it is the item that is undone")
        XCTAssertNil(h.model.submission)
    }

    func testAContactRemovedOrSuspendedMeanwhileIsNeverSentToAndNothingGoesToMyDevicesInstead() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h)])
        h.model.onRecipientChange(lea)
        h.contacts.state.contacts = [contact(state: .suspended)]

        await h.model.send()

        XCTAssertEqual(h.model.notice, "notice_recipient_gone")
        XCTAssertEqual(h.model.recipient, .myDevices)
        XCTAssertTrue(h.offerStaging.dirs.isEmpty)
        XCTAssertTrue(h.sendScheduler.scheduled.isEmpty)
        XCTAssertEqual(h.model.attachments.count, 1, "the draft stays as it is")
        XCTAssertFalse(h.model.leaveAfterSend)
    }

    func testContactsThatAreNotOfferedAnyMoreLeaveNothingToSendTo() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h)])
        h.model.onRecipientChange(lea)
        h.contacts.setAvailable(false)

        await h.model.send()

        XCTAssertEqual(h.model.notice, "notice_recipient_gone")
        XCTAssertTrue(h.offerStaging.dirs.isEmpty)
    }

    func testALimitExceededIsAMessageAndTheDraftIsKept() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h, "big.iso", size: 26 * 1024 * 1024)])
        h.model.onRecipientChange(lea)

        await h.model.send()

        XCTAssertEqual(h.model.notice, ContactMessages.key(of: ContactFailure.tooLarge))
        XCTAssertEqual(h.model.attachments.count, 1)
        XCTAssertTrue(h.offerStaging.dirs.isEmpty)
        XCTAssertFalse(h.model.leaveAfterSend)
        // Sending again is possible: the flag of a send in progress was released.
        h.model.onRemoveAttachment(try XCTUnwrap(h.model.attachments.first).id)
        h.model.onAttach([try await file(h, "small.pdf")])
        await h.model.send()
        XCTAssertTrue(h.model.leaveAfterSend)
    }

    func testAFileThatCannotBeStagedStopsTheWholeOfferAndLeavesNothing() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h, "a.pdf"), try await file(h, "b.pdf")])
        h.model.onRecipientChange(lea)
        h.offerStaging.skip = 1
        h.offerStaging.unreadable = 1

        await h.model.send()

        XCTAssertEqual(h.model.notice, ContactMessages.key(of: ContactFailure.fileInvalid))
        XCTAssertTrue(h.offerStaging.dirs.isEmpty, "not even the other file")
        XCTAssertEqual(h.model.attachments.count, 2)
        XCTAssertTrue(h.offerScheduler.scheduled.isEmpty)
    }

    func testASecondTapOnSendWhileTheFirstIsStagingSendsOnce() async throws {
        let h = harness([contact()])
        h.model.onAttach([try await file(h)])
        h.model.onRecipientChange(lea)

        async let first: Void = h.model.send()
        async let second: Void = h.model.send()
        _ = await (first, second)

        XCTAssertEqual(h.offerStaging.stageCalls, 1, "a double tap stages one offer")
        XCTAssertEqual(h.offerScheduler.scheduled.count, 1)
    }
}
