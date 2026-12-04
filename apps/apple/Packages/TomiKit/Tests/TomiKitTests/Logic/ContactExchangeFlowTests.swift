import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/ContactExchangeFlowTest.kt: the course of "Add a contact"
// (`ContactExchangeFlow`) against the in-memory core: the order of the steps, what a remote exchange never exposes, the gates (name,
// live call, full safety code), and what a failure or leaving does to the session. The Kotlin tests run on a dispatcher that does
// everything at once; here the flow's work is `Task`s on the main actor, so a test waits for what it expects (`eventually`).
@MainActor
final class ContactExchangeFlowTests: XCTestCase {
    private let peerA = FakeContactsCore.peerA
    private let peerB = "99999999-2222-4333-8444-555555555555"
    private let fixedNow = ContinuousClock.now

    private func rig(_ core: any ContactsCore, reverifyPeer: String? = nil, relay: String? = nil) -> ContactExchangeFlow {
        let fixed = fixedNow
        let flow = ContactExchangeFlow(core: core, now: { fixed }, relayAuthority: { relay }, reverifyPeer: reverifyPeer)
        flow.start()
        return flow
    }

    private func fake(presented: String? = "Moi") -> FakeContactsCore {
        let core = FakeContactsCore()
        core.presented = presented
        return core
    }

    private func prompt(
        level: VerificationLevel = .inPerson, reverify: Bool = false, fullCodeRequired: Bool = false, peer: String? = nil,
        displayName: String = "Léa"
    ) -> ContactExchangePrompt {
        var prompt = FakeContactsCore.defaultPrompt
        prompt.level = level
        prompt.reverify = reverify
        prompt.fullCodeRequired = fullCodeRequired
        prompt.peerSpaceId = peer ?? peerA
        prompt.displayName = displayName
        return prompt
    }

    /// Steps 1 to 2: the mode is chosen and the name is known.
    private func toRole(_ flow: ContactExchangeFlow, _ mode: VerificationLevel, file: StaticString = #filePath, line: UInt = #line) async {
        flow.selectMode(mode)
        flow.continueFromMode()
        if mode == .remote {
            let live = await eventually(flow.state == .liveCall(mode: .remote))
            XCTAssertTrue(live, file: file, line: line)
            flow.confirmLiveCall()
        } else {
            _ = await eventually(flow.state == .chooseRole(mode: mode))
        }
        XCTAssertEqual(flow.state, .chooseRole(mode: mode), file: file, line: line)
    }

    private func toVerify(
        _ core: FakeContactsCore, mode: VerificationLevel = .inPerson, reverifyPeer: String? = nil, relay: String? = nil,
        file: StaticString = #filePath, line: UInt = #line
    ) async -> ContactExchangeFlow {
        let flow = rig(core, reverifyPeer: reverifyPeer, relay: relay)
        await toRole(flow, mode, file: file, line: line)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))
        let reached = await eventually(flow.verify != nil)
        XCTAssertTrue(reached, file: file, line: line)
        return flow
    }

    /// Lets what is already running run (for the things that must NOT happen).
    private func settle() async {
        for _ in 0 ..< 30 { await Task.yield() }
        try? await Task.sleep(for: .milliseconds(20))
    }

    private func cancelledEventually(_ core: FakeContactsCore, file: StaticString = #filePath, line: UInt = #line) async {
        let done = await eventually(core.exchanges.first?.cancelled == true)
        XCTAssertTrue(done, "the session is closed", file: file, line: line)
    }

    // MARK: The first steps

    func testStartsOnTheChoiceOfTheModeWithInPersonSelected() {
        let flow = rig(fake())
        XCTAssertEqual(flow.state, .chooseMode(selected: .inPerson, checking: false))
        XCTAssertEqual(flow.state.step, 1)
        flow.selectMode(.remote)
        XCTAssertEqual(flow.state, .chooseMode(selected: .remote, checking: false))
    }

    func testTheNameThisPersonPresentsIsAskedBeforeAnythingElse() async {
        let core = fake(presented: nil)
        let flow = rig(core)
        flow.selectMode(.inPerson)
        flow.continueFromMode()
        let asked = await eventually(flow.state == .presentedName(mode: .inPerson, invalid: false, saving: false, failure: nil))
        XCTAssertTrue(asked)
        XCTAssertTrue(core.exchanges.isEmpty, "nothing was started without a name")

        // Nothing usable once trimmed: refused here, the core is not asked.
        flow.savePresentedName("  \n ")
        XCTAssertEqual(flow.state, .presentedName(mode: .inPerson, invalid: true, saving: false, failure: nil))
        XCTAssertNil(core.presented)

        flow.savePresentedName("  Moi-même \n")
        let next = await eventually(flow.state == .chooseRole(mode: .inPerson))
        XCTAssertTrue(next)
        XCTAssertEqual(core.presented, "Moi-même")
    }

    func testARemoteExchangeAsksForTheNameThenForTheLiveCall() async {
        let flow = rig(fake(presented: nil))
        flow.selectMode(.remote)
        flow.continueFromMode()
        _ = await eventually(flow.state == .presentedName(mode: .remote, invalid: false, saving: false, failure: nil))
        flow.savePresentedName("Moi")
        let live = await eventually(flow.state == .liveCall(mode: .remote))
        XCTAssertTrue(live)
    }

    func testTheCoreAskingForTheNameLaterSendsTheFlowBackToTheNameStep() async {
        let core = fake()
        let flow = rig(core)
        await toRole(flow, .inPerson)
        core.nextFailure = .presentedNameRequired
        flow.showMyCode()
        let asked = await eventually(flow.state == .presentedName(mode: .inPerson, invalid: false, saving: false, failure: nil))
        XCTAssertTrue(asked)
        XCTAssertTrue(core.exchanges.isEmpty)
    }

    func testAFailureOfTheCoreAtTheStartIsShown() async {
        let core = fake()
        core.nextFailure = .unavailable
        let flow = rig(core)
        flow.continueFromMode()
        let failed = await eventually(flow.state == .failed(reason: .unavailable, otherPerson: false))
        XCTAssertTrue(failed)
        flow.retry()
        XCTAssertEqual(flow.state, .chooseMode(selected: .inPerson, checking: false))
    }

    func testTheNameThisPersonPresentsIsSanitised() {
        XCTAssertNil(PresentedNameInput.submitted(" \t\n"))
        XCTAssertEqual(PresentedNameInput.submitted("  Lé\u{0000}a\n "), "Léa")
        XCTAssertEqual(PresentedNameInput.clamp(String(repeating: "a", count: 100)).unicodeScalars.count, 64)
        // 4-byte characters: 64 of them are 256 bytes, the most the core accepts; a 65th is cut, never half of one.
        let cut = PresentedNameInput.clamp(String(repeating: "😀", count: 70))
        XCTAssertEqual(cut.unicodeScalars.count, 64)
        XCTAssertEqual(cut.utf8.count, 256)
        // 3-byte characters hit the 64-character limit first.
        XCTAssertEqual(PresentedNameInput.clamp(String(repeating: "€", count: 100)).unicodeScalars.count, 64)
    }

    // MARK: Step 2: show a code

    func testInPersonTheCodeComesWithItsQrCode() async {
        let core = fake()
        core.peerGate = FakeGate()
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.showMyCode()
        _ = await eventually(flow.shown != nil)

        let shown = flow.shown
        XCTAssertEqual(flow.state.step, 2)
        XCTAssertEqual(shown?.code.reveal(), "4821-crayon-renard")
        XCTAssertNotNil(shown?.qr)
        XCTAssertEqual(shown?.deadline, fixedNow.advanced(by: .milliseconds(120_000)))
        XCTAssertTrue(core.calls.contains("startInvite:inPerson"))
    }

    func testARemoteExchangeShowsNoQrCodeAndNoLinkEvenIfTheSessionHasOne() async {
        let core = fake()
        core.peerGate = FakeGate()
        // A session that, wrongly, hands out a QR code in a remote exchange: it must not reach the screen.
        let leaky = WrappedContacts(core)
        leaky.onStartInvite = { mode in
            let real = try await core.startInvite(mode: mode)
            return LeakyQRSession(real, link: SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard"))
        }
        let flow = rig(leaky)
        await toRole(flow, .remote)
        flow.showMyCode()
        _ = await eventually(flow.shown != nil)

        XCTAssertEqual(flow.shown?.code.reveal(), "4821-crayon-renard")
        XCTAssertNil(flow.shown?.qr, "no QR code and no link in a remote exchange")
    }

    func testNothingIsShownOrStartedBeforeTheLiveCallIsConfirmed() async {
        let core = fake()
        let flow = rig(core)
        flow.selectMode(.remote)
        flow.continueFromMode()
        _ = await eventually(flow.state == .liveCall(mode: .remote))

        // The steps of the roles are not reachable from here.
        flow.showMyCode()
        flow.enterCode()
        await settle()
        XCTAssertEqual(flow.state, .liveCall(mode: .remote))
        XCTAssertTrue(core.exchanges.isEmpty)
        XCTAssertTrue(core.calls.allSatisfy { !$0.hasPrefix("startInvite") && !$0.hasPrefix("join") })
    }

    // MARK: Step 2: enter a code

    func testScanningIsOfferedInPersonOnly() async {
        let inPerson = rig(fake())
        await toRole(inPerson, .inPerson)
        inPerson.enterCode()
        XCTAssertTrue(inPerson.state.canScan)

        let remote = rig(fake())
        await toRole(remote, .remote)
        remote.enterCode()
        XCTAssertFalse(remote.state.canScan)
    }

    func testAScanInARemoteExchangeDoesNothing() async {
        let core = fake()
        let flow = rig(core)
        await toRole(flow, .remote)
        flow.enterCode()
        flow.submitScanned(SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard"))
        await settle()
        XCTAssertEqual(flow.state, .enterCode(mode: .remote, invalid: false, joining: false))
        XCTAssertTrue(core.calls.allSatisfy { !$0.hasPrefix("join") }, "nothing was joined")
        XCTAssertTrue(core.exchanges.isEmpty)
    }

    func testAScanInPersonJoinsLikeATypedCode() async {
        let core = fake()
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.enterCode()
        flow.submitScanned(SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard"))
        let reached = await eventually(flow.verify != nil)
        XCTAssertTrue(reached)
        XCTAssertTrue(core.calls.contains("join:inPerson"))
    }

    func testATypedCodeJoinsInTheDeclaredMode() async {
        let core = fake()
        let flow = rig(core)
        await toRole(flow, .remote)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))
        _ = await eventually(flow.state.step == 3)
        XCTAssertTrue(core.calls.contains("join:remote"))
        XCTAssertEqual(flow.state.step, 3)
    }

    func testABlankCodeIsNotSent() async {
        let core = fake()
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.enterCode()
        flow.submitCode(SensitiveText("   "))
        XCTAssertEqual(flow.state, .enterCode(mode: .inPerson, invalid: true, joining: false))
        XCTAssertTrue(core.calls.allSatisfy { !$0.hasPrefix("join") })
    }

    func testACodeThatCannotBeReadKeepsTheScreenAndConsumesNothing() async {
        let core = fake()
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.enterCode()
        // A pairing code, a link of another relay, a typo: the core says invalidCode and no session exists.
        core.nextFailure = .invalidCode
        flow.submitCode(SensitiveText("7-crayon-renard"))
        let invalid = await eventually(flow.state == .enterCode(mode: .inPerson, invalid: true, joining: false))
        XCTAssertTrue(invalid)
        XCTAssertTrue(core.exchanges.isEmpty)

        flow.submitCode(SensitiveText("4821-crayon-renard"))
        let reached = await eventually(flow.verify != nil)
        XCTAssertTrue(reached)
    }

    // MARK: Step 3: compare

    func testTheComparisonShowsWhatTheCoreSaidAndTheRelay() async {
        let flow = await toVerify(fake(), relay: "relay.example.org")
        let verify = try? XCTUnwrap(flow.verify)
        XCTAssertEqual(verify?.level, .inPerson)
        XCTAssertEqual(verify?.verificationCode.digits, "482913")
        XCTAssertEqual(verify?.displayName, "Léa")
        XCTAssertEqual(verify?.petname, "Léa")
        XCTAssertEqual(verify?.fullCodeRequired, false)
        XCTAssertEqual(verify?.relayAuthority, "relay.example.org")
    }

    func testTheNameOfTheContactStartsAsTheSanitisedNameTheyPresent() async {
        let core = fake()
        core.nextPrompt = prompt(displayName: "  Léa\u{0007} Roux  ")
        let verify = await toVerify(core).verify
        XCTAssertEqual(verify?.petname, "Léa Roux")
        XCTAssertEqual(verify?.displayName, "  Léa\u{0007} Roux  ")
    }

    func testTheLinkTakesTheWeakerLevelAndTheScreenSeesIt() async {
        let core = fake()
        // This side declared "in person"; the other chose the live call: the link will be "Verified remotely".
        core.nextPrompt = prompt(level: .remote)
        let verify = await toVerify(core, mode: .inPerson).verify
        XCTAssertEqual(verify?.mode, .inPerson)
        XCTAssertEqual(verify?.level, .remote)
    }

    func testIdenticalPassesTheSanitisedNameAndEndsOnTheNewContact() async {
        let core = fake()
        core.nextContact = FakeContactsCore.fakeContact(peer: peerA, petname: "Léa")
        let flow = await toVerify(core)
        flow.confirm(petname: "  Léa\n ", fullCodeCompared: false)

        let done = await eventually(flow.finished != nil)
        XCTAssertTrue(done)
        XCTAssertEqual(flow.finished?.contact.peerSpaceId, peerA)
        XCTAssertEqual(flow.finished?.reverified, false)
        XCTAssertEqual(core.exchanges[0].petnames, ["Léa"] as [String?])
        XCTAssertEqual(core.exchanges[0].confirmations.map { $0.fullCodeCompared }, [false])
        await flow.closed()
        XCTAssertFalse(core.exchanges[0].cancelled, "a finished exchange is not cancelled")
    }

    func testABlankNameIsNotConfirmed() async {
        let core = fake()
        let flow = await toVerify(core)
        flow.confirm(petname: " \n", fullCodeCompared: false)
        await settle()
        XCTAssertNotNil(flow.verify)
        XCTAssertFalse(core.calls.contains("confirm"))
    }

    func testFullCodeRequiredKeepsIdenticalDisabledUntilTheBoxIsTicked() async {
        let core = fake()
        core.nextPrompt = prompt(level: .remote, reverify: true, fullCodeRequired: true)
        let flow = await toVerify(core, mode: .remote)
        let verify = try? XCTUnwrap(flow.verify)
        XCTAssertEqual(verify?.fullCodeRequired, true)
        XCTAssertEqual(verify?.reverify, true)
        XCTAssertEqual(verify?.safetyCode.groups(), ["9257", "6426", "4818", "1552", "7200"])

        // Not ticked: nothing reaches the core, the comparison stays, with the reason.
        flow.confirm(petname: "Léa", fullCodeCompared: false)
        var noted = verify
        noted?.notice = .fullCodeRequired
        XCTAssertEqual(flow.verify, noted)
        XCTAssertFalse(core.calls.contains("confirm"))
        XCTAssertFalse(core.exchanges[0].cancelled)

        flow.confirm(petname: "Léa", fullCodeCompared: true)
        let done = await eventually(flow.finished != nil)
        XCTAssertTrue(done)
        XCTAssertEqual(flow.finished?.reverified, true, "a re-verification says so")
        XCTAssertEqual(core.exchanges[0].confirmations.map { $0.fullCodeCompared }, [true])
    }

    func testTheCoreRefusingTheFullCodeKeepsTheSessionAlive() async {
        let core = fake()
        let flow = await toVerify(core)
        let verify = try? XCTUnwrap(flow.verify)
        core.nextFailure = .fullCodeRequired
        flow.confirm(petname: "Léa", fullCodeCompared: false)
        var noted = verify
        noted?.notice = .fullCodeRequired
        let kept = await eventually(flow.verify == noted)
        XCTAssertTrue(kept)
        await flow.closed()
        XCTAssertFalse(core.exchanges[0].cancelled, "the exchange is still open")

        flow.confirm(petname: "Léa", fullCodeCompared: false)
        let done = await eventually(flow.finished != nil)
        XCTAssertTrue(done)
    }

    func testANetworkFailureAtTheConfirmationIsStillAConfirmation() async {
        let core = fake()
        let gate = FakeGate()
        core.doneGate = gate
        let flow = await toVerify(core)
        // The core stored this side's confirmation and sends it later: the person has confirmed, so the screen waits for the link.
        core.nextFailure = .network
        flow.confirm(petname: "Léa", fullCodeCompared: false)
        _ = await eventually(core.calls.contains("confirm"))
        await settle()
        XCTAssertEqual(flow.state, .confirming(mode: .inPerson))
        XCTAssertFalse(core.calls.contains("awaitDone"))
        XCTAssertFalse(core.exchanges[0].cancelled)

        gate.open()
        let done = await eventually(flow.finished != nil)
        XCTAssertTrue(done)
        XCTAssertTrue(core.calls.contains("awaitDone"))
        await flow.closed()
        XCTAssertFalse(core.exchanges[0].cancelled)
    }

    func testBackIsIgnoredWhileTheConfirmationIsOut() async {
        let core = fake()
        let gate = FakeGate()
        core.doneGate = gate
        let flow = await toVerify(core)
        flow.confirm(petname: "Léa", fullCodeCompared: false)
        XCTAssertEqual(flow.state, .confirming(mode: .inPerson))

        XCTAssertTrue(flow.back(), "handled: the screen does not leave")
        XCTAssertEqual(flow.state, .confirming(mode: .inPerson))
        XCTAssertFalse(core.exchanges[0].cancelled)

        gate.open()
        let done = await eventually(flow.finished != nil)
        XCTAssertTrue(done)
    }

    func testAnyOtherFailureAtTheConfirmationEndsAndClosesTheSession() async {
        let core = fake()
        let flow = await toVerify(core)
        core.nextFailure = .unexpected
        flow.confirm(petname: "Léa", fullCodeCompared: false)
        let failed = await eventually(flow.state == .failed(reason: .unexpected, otherPerson: false))
        XCTAssertTrue(failed)
        await cancelledEventually(core)
    }

    func testDifferentEndsTheExchangeWithTheMismatchMessage() async {
        let core = fake()
        let flow = await toVerify(core)
        flow.different()
        XCTAssertEqual(flow.state, .failed(reason: .wrongCode, otherPerson: false))
        XCTAssertEqual(AddContactMessages.key(reason: .wrongCode, otherPerson: false), "contacts_error_wrong_code")
        await cancelledEventually(core)
        XCTAssertFalse(core.calls.contains("confirm"))
    }

    func testAWrongCodeShowsItsMessageAndClosesTheSession() async {
        let core = fake()
        let gate = FakeGate()
        core.peerGate = gate
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.showMyCode()
        _ = await eventually(flow.shown != nil)
        XCTAssertNotNil(flow.shown)

        // The other person typed a wrong code: the key exchange fails, which reads as a wrong code.
        core.nextFailure = .wrongCode
        gate.open()
        let failed = await eventually(flow.state == .failed(reason: .wrongCode, otherPerson: false))
        XCTAssertTrue(failed)
        XCTAssertEqual(AddContactMessages.key(reason: .wrongCode, otherPerson: false), "contacts_error_wrong_code")
        await cancelledEventually(core)

        flow.retry()
        XCTAssertEqual(flow.state, .chooseMode(selected: .inPerson, checking: false))
    }

    func testAnExpiredCodeEndsTheAttemptWithItsMessage() async {
        let core = fake()
        let gate = FakeGate()
        core.peerGate = gate
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.showMyCode()
        _ = await eventually(flow.shown != nil)
        core.nextFailure = .expired
        gate.open()
        let failed = await eventually(flow.state == .failed(reason: .expired, otherPerson: false))
        XCTAssertTrue(failed)
        XCTAssertEqual(AddContactMessages.key(reason: .expired, otherPerson: false), "contacts_error_expired")
    }

    // MARK: Re-verification

    func testAReverificationKnowsTheContactAndKeepsItsName() async {
        let core = fake()
        core.state.contacts = [FakeContactsCore.fakeContact(peer: peerA, petname: "Léa perso")]
        core.nextPrompt = prompt(reverify: true, displayName: "Léa Roux")
        let flow = await toVerify(core, reverifyPeer: peerA)

        _ = await eventually(flow.targetName != nil)
        XCTAssertEqual(flow.targetName, "Léa perso")
        let verify = flow.verify
        XCTAssertEqual(verify?.petname, "Léa perso", "the name of the existing contact, not the one they present")
        XCTAssertEqual(verify?.displayName, "Léa Roux")
        flow.confirm(petname: "Léa perso", fullCodeCompared: false)
        _ = await eventually(flow.finished != nil)
        XCTAssertEqual(core.exchanges[0].petnames, ["Léa perso"] as [String?])
        XCTAssertEqual(flow.finished?.reverified, true)
    }

    func testAnExistingContactKeepsItsNameWhateverTheFlowWasOpenedFor() async {
        let core = fake()
        core.state.contacts = [FakeContactsCore.fakeContact(peer: peerA, petname: "Léa perso")]
        // The core does not flag it as a re-verification (same anchor), and nothing named the contact: the name is still kept.
        core.nextPrompt = prompt(reverify: false, displayName: "Léa Roux")
        let flow = await toVerify(core, reverifyPeer: nil)
        XCTAssertEqual(flow.verify?.petname, "Léa perso")
        flow.confirm(petname: "Léa perso", fullCodeCompared: false)
        _ = await eventually(flow.finished != nil)
        XCTAssertEqual(core.exchanges[0].petnames, ["Léa perso"] as [String?])
        XCTAssertEqual(flow.finished?.reverified, false)
    }

    func testAFlowOpenedForAContactEndsAsAReverification() async {
        let core = fake()
        core.state.contacts = [FakeContactsCore.fakeContact(peer: peerA, petname: "Léa")]
        core.nextPrompt = prompt(reverify: false)
        let flow = await toVerify(core, reverifyPeer: peerA)
        flow.confirm(petname: "Léa", fullCodeCompared: false)
        _ = await eventually(flow.finished != nil)
        XCTAssertEqual(flow.finished?.reverified, true)
    }

    func testACodeOfSomebodyElseIsRefusedWhenAContactIsBeingVerifiedAgain() async {
        let core = fake()
        core.state.contacts = [
            FakeContactsCore.fakeContact(peer: peerA, petname: "Léa"), FakeContactsCore.fakeContact(peer: peerB, petname: "Marc"),
        ]
        core.nextPrompt = prompt(peer: peerB)
        let flow = rig(core, reverifyPeer: peerA)
        await toRole(flow, .inPerson)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))

        let failed = await eventually(flow.state == .failed(reason: .wrongCode, otherPerson: true))
        XCTAssertTrue(failed)
        XCTAssertEqual(AddContactMessages.key(reason: .wrongCode, otherPerson: true), "contact_add_error_other_person")
        await cancelledEventually(core)
        XCTAssertFalse(core.calls.contains("confirm"), "nothing is confirmed")
    }

    func testANewContactAcceptsAnyone() async {
        let core = fake()
        core.nextPrompt = prompt(peer: peerB)
        let flow = await toVerify(core, reverifyPeer: nil)
        XCTAssertNotNil(flow.verify)
    }

    // MARK: Leaving

    func testLeavingClosesTheSessionAndNothingComesBackAfterwards() async {
        let core = fake()
        let gate = FakeGate()
        core.peerGate = gate
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.showMyCode()
        _ = await eventually(flow.shown != nil)
        let shown = flow.state
        XCTAssertFalse(core.exchanges[0].cancelled)

        flow.abort()
        await cancelledEventually(core)
        // The other person arrives late: the screen is gone, nothing is shown.
        gate.open()
        await settle()
        XCTAssertEqual(flow.state, shown)
    }

    func testAScreenThatCameBackAfterLeavingStartsOverAndWorks() async {
        let core = fake()
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.abort()
        await cancelledEventually(core)

        // The same screen appears again: it is on the first step and answers.
        flow.start()
        XCTAssertEqual(flow.state, .chooseMode(selected: .inPerson, checking: false))
        flow.selectMode(.remote)
        XCTAssertEqual(flow.state, .chooseMode(selected: .remote, checking: false))
        flow.continueFromMode()
        let live = await eventually(flow.state == .liveCall(mode: .remote))
        XCTAssertTrue(live)
    }

    func testBackFromTheCodeClosesTheSessionAndGoesBackToTheRoles() async {
        let core = fake()
        core.peerGate = FakeGate()
        let flow = rig(core)
        await toRole(flow, .inPerson)
        flow.showMyCode()
        _ = await eventually(flow.shown != nil)
        XCTAssertTrue(flow.back())
        XCTAssertEqual(flow.state, .chooseRole(mode: .inPerson))
        await cancelledEventually(core)
    }

    func testBackFromTheComparisonClosesTheSession() async {
        let core = fake()
        let flow = await toVerify(core)
        XCTAssertTrue(flow.back())
        XCTAssertEqual(flow.state, .chooseRole(mode: .inPerson))
        await cancelledEventually(core)
    }

    func testBackWalksTheStepsAndLeavesFromTheFirst() async {
        let flow = rig(fake())
        XCTAssertFalse(flow.back(), "nowhere to go back to: the screen leaves")
        await toRole(flow, .remote)
        XCTAssertTrue(flow.back())
        XCTAssertEqual(flow.state, .chooseMode(selected: .remote, checking: false))
        flow.continueFromMode()
        _ = await eventually(flow.state == .liveCall(mode: .remote))
        flow.confirmLiveCall()
        flow.enterCode()
        XCTAssertTrue(flow.back())
        XCTAssertEqual(flow.state, .chooseRole(mode: .remote))
    }

    func testASessionThatComesBackAfterTheScreenWentIsClosedAtOnce() async {
        let core = fake()
        let gate = FakeGate()
        // The core starts the exchange and runs it to its end even if the caller left: the session arrives late.
        let slow = WrappedContacts(core)
        slow.onStartInvite = { mode in
            await gate.wait()
            return try await core.startInvite(mode: mode)
        }
        let flow = rig(slow)
        await toRole(flow, .inPerson)
        flow.showMyCode()
        XCTAssertEqual(flow.state, .starting(mode: .inPerson))
        flow.abort()

        gate.open()
        await cancelledEventually(core)
        XCTAssertEqual(flow.state, .starting(mode: .inPerson))
    }

    func testASessionThatComesBackAfterGoingBackIsClosedToo() async {
        let core = fake()
        let gate = FakeGate()
        let slow = WrappedContacts(core)
        slow.onJoin = { code, mode in
            await gate.wait()
            return try await core.join(codeOrLink: code, mode: mode)
        }
        let flow = rig(slow)
        await toRole(flow, .inPerson)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))
        XCTAssertTrue(flow.back())
        gate.open()
        await cancelledEventually(core)
        XCTAssertEqual(flow.state, .chooseRole(mode: .inPerson))
    }

    // MARK: What the states print

    func testNoStatePrintsACodeOrAName() async {
        let core = fake(presented: "PRESENTED")
        let gate = FakeGate()
        core.peerGate = gate
        core.nextPrompt = ContactExchangePrompt(
            verificationCode: VerificationCode("482913"), safetyCode: SafetyCode("9257 6426 4818 1552 7200"), displayName: "Léa-DISPLAY",
            level: .inPerson, reverify: false, fullCodeRequired: true, peerSpaceId: peerA, peerDeviceCount: 1
        )
        let flow = rig(core, relay: "relay.example.org")
        var values: [Any] = []
        await toRole(flow, .inPerson)
        flow.showMyCode()
        _ = await eventually(flow.shown != nil)
        values.append(flow.state)
        gate.open()
        _ = await eventually(flow.verify != nil)
        values.append(flow.state)
        flow.confirm(petname: "Léa-PETNAME", fullCodeCompared: true)
        values.append(flow.state)
        values.append(flow)
        _ = await eventually(flow.finished != nil)

        let needles = ["482913", "482 913", "9257", "6426", "1552", "7200", "4821", "crayon", "renard", "DISPLAY", "PETNAME", "PRESENTED", "Léa"]
        for value in values {
            var dumped = ""
            dump(value, to: &dumped)
            for printed in [String(describing: value), String(reflecting: value), dumped] {
                for needle in needles { XCTAssertFalse(printed.contains(needle), "\(printed) leaks \(needle)") }
            }
        }
    }
}

// What a test reads of the state of a flow.
extension ContactExchangeFlow {
    /// The comparison, when it is on screen.
    var verify: AddContactVerify? {
        if case let .verify(verify) = state { return verify }
        return nil
    }

    /// The code, when it is on screen.
    var shown: (code: SensitiveText, qr: SensitiveText?, deadline: ContinuousClock.Instant)? {
        if case let .showCode(_, code, qr, deadline) = state { return (code, qr, deadline) }
        return nil
    }

    /// The link, once it is stored.
    var finished: (contact: Contact, reverified: Bool)? {
        if case let .done(contact, reverified) = state { return (contact, reverified) }
        return nil
    }
}
