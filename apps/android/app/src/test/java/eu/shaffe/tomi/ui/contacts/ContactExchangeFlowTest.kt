package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactExchangePrompt
import eu.shaffe.tomi.core.ContactExchangeSession
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.DEFAULT_PROMPT
import eu.shaffe.tomi.core.FakeContactsCore.Companion.PEER_A
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.SafetyCode
import eu.shaffe.tomi.core.SensitiveText
import eu.shaffe.tomi.core.VerificationCode
import eu.shaffe.tomi.core.VerificationLevel
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * The course of "Add a contact" ([ContactExchangeFlow]) against the in-memory core: the order of the steps, what a remote exchange never
 * exposes, the gates (name, live call, full safety code), and what a failure or leaving does to the session.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class ContactExchangeFlowTest {
    private val peerB = "99999999-2222-4333-8444-555555555555"

    /** The flow on the test scope, with the sessions closed the way the view model does it (on a scope that outlives the screen). */
    private fun TestScope.rig(
        core: ContactsCore,
        reverifyPeer: String? = null,
        relay: String? = null,
    ): ContactExchangeFlow {
        val closing = backgroundScope
        val flow = ContactExchangeFlow(
            core = core,
            scope = backgroundScope,
            now = { 1_000L },
            discard = { open -> closing.launch { open.cancel() } },
            relayAuthority = { relay },
            reverifyPeer = reverifyPeer,
        )
        flow.start()
        return flow
    }

    private fun fake(presented: String? = "Moi"): FakeContactsCore = FakeContactsCore().also { it.presented = presented }

    /** Steps 1 to 2: the mode is chosen and the name is known. */
    private fun ContactExchangeFlow.toRole(mode: VerificationLevel) {
        selectMode(mode)
        continueFromMode()
        if (mode == VerificationLevel.Remote) {
            assertTrue(state.value is AddContactState.LiveCall)
            confirmLiveCall()
        }
        assertEquals(AddContactState.ChooseRole(mode), state.value)
    }

    private fun prompt(
        level: VerificationLevel = VerificationLevel.InPerson,
        reverify: Boolean = false,
        fullCodeRequired: Boolean = false,
        peer: String = PEER_A,
        displayName: String = "Léa",
    ) = DEFAULT_PROMPT.copy(level = level, reverify = reverify, fullCodeRequired = fullCodeRequired, peerSpaceId = peer, displayName = displayName)

    // ---- the first steps ------------------------------------------------------------------------------------------------------------

    @Test
    fun startsOnTheChoiceOfTheModeWithInPersonSelected() = runTest(UnconfinedTestDispatcher()) {
        val flow = rig(fake())
        assertEquals(AddContactState.ChooseMode(VerificationLevel.InPerson), flow.state.value)
        assertEquals(1, flow.state.value.step)
        flow.selectMode(VerificationLevel.Remote)
        assertEquals(AddContactState.ChooseMode(VerificationLevel.Remote), flow.state.value)
    }

    @Test
    fun theNameThisPersonPresentsIsAskedBeforeAnythingElse() = runTest(UnconfinedTestDispatcher()) {
        val core = fake(presented = null)
        val flow = rig(core)
        flow.selectMode(VerificationLevel.InPerson)
        flow.continueFromMode()
        assertEquals(AddContactState.PresentedName(VerificationLevel.InPerson), flow.state.value)
        assertTrue("nothing was started without a name", core.exchanges.isEmpty())

        // Nothing usable once trimmed: refused here, the core is not asked.
        flow.savePresentedName("  \n ")
        assertEquals(AddContactState.PresentedName(VerificationLevel.InPerson, invalid = true), flow.state.value)
        assertNull(core.presented)

        flow.savePresentedName("  Moi-même \n")
        assertEquals("Moi-même", core.presented)
        assertEquals(AddContactState.ChooseRole(VerificationLevel.InPerson), flow.state.value)
    }

    @Test
    fun aRemoteExchangeAsksForTheNameThenForTheLiveCall() = runTest(UnconfinedTestDispatcher()) {
        val core = fake(presented = null)
        val flow = rig(core)
        flow.selectMode(VerificationLevel.Remote)
        flow.continueFromMode()
        flow.savePresentedName("Moi")
        assertEquals(AddContactState.LiveCall(VerificationLevel.Remote), flow.state.value)
    }

    @Test
    fun theCoreAskingForTheNameLaterSendsTheFlowBackToTheNameStep() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        core.nextFailure = ContactFailure.PresentedNameRequired
        flow.showMyCode()
        assertEquals(AddContactState.PresentedName(VerificationLevel.InPerson), flow.state.value)
        assertTrue(core.exchanges.isEmpty())
    }

    @Test
    fun aFailureOfTheCoreAtTheStartIsShown() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.nextFailure = ContactFailure.Unavailable
        val flow = rig(core)
        flow.continueFromMode()
        assertEquals(AddContactState.Failed(ContactFailure.Unavailable), flow.state.value)
        flow.retry()
        assertEquals(AddContactState.ChooseMode(VerificationLevel.InPerson), flow.state.value)
    }

    @Test
    fun theNameThisPersonPresentsIsSanitised() {
        assertNull(PresentedNameInput.submitted(" \t\n"))
        assertEquals("Léa", PresentedNameInput.submitted("  Lé\u0000a\n "))
        assertEquals(64, PresentedNameInput.clamp("a".repeat(100)).length)
        // 4-byte characters: 64 of them are 256 bytes, the most the core accepts; a 65th is cut, never half of one.
        val emoji = "😀"
        val cut = PresentedNameInput.clamp(emoji.repeat(70))
        assertEquals(64, cut.codePointCount(0, cut.length))
        assertEquals(256, cut.toByteArray(Charsets.UTF_8).size)
        // 3-byte characters hit the 64-character limit first.
        assertEquals(64, PresentedNameInput.clamp("€".repeat(100)).length)
    }

    // ---- step 2: show a code ---------------------------------------------------------------------------------------------------------

    @Test
    fun inPersonTheCodeComesWithItsQrCode() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.peerGate = CompletableDeferred()
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.showMyCode()

        val shown = flow.state.value as AddContactState.ShowCode
        assertEquals(2, shown.step)
        assertEquals("4821-crayon-renard", shown.code.reveal())
        assertNotNull(shown.qr)
        assertEquals(1_000L + 120_000L, shown.deadlineElapsedMs)
        assertTrue("startInvite:InPerson" in core.calls)
    }

    @Test
    fun aRemoteExchangeShowsNoQrCodeAndNoLinkEvenIfTheSessionHasOne() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.peerGate = CompletableDeferred()
        // A session that, wrongly, hands out a QR code in a remote exchange: it must not reach the screen.
        val leaky = object : ContactsCore by core {
            override suspend fun startInvite(mode: VerificationLevel): ContactExchangeSession {
                val real = core.startInvite(mode)
                return object : ContactExchangeSession by real {
                    override fun qr(): SensitiveText = SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard")
                }
            }
        }
        val flow = rig(leaky)
        flow.toRole(VerificationLevel.Remote)
        flow.showMyCode()

        val shown = flow.state.value as AddContactState.ShowCode
        assertEquals("4821-crayon-renard", shown.code.reveal())
        assertNull("no QR code and no link in a remote exchange", shown.qr)
    }

    @Test
    fun nothingIsShownOrStartedBeforeTheLiveCallIsConfirmed() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = rig(core)
        flow.selectMode(VerificationLevel.Remote)
        flow.continueFromMode()
        assertEquals(AddContactState.LiveCall(VerificationLevel.Remote), flow.state.value)

        // The steps of the roles are not reachable from here.
        flow.showMyCode()
        flow.enterCode()
        assertEquals(AddContactState.LiveCall(VerificationLevel.Remote), flow.state.value)
        assertTrue(core.exchanges.isEmpty())
        assertTrue(core.calls.none { it.startsWith("startInvite") || it.startsWith("join") })
    }

    @Test
    fun theRemoteCodeScreenOffersNoWayToCopyOrShareIt() {
        // The screen and its view model are read as text (like the confinement of the generated bindings): the one place where a code is drawn.
        val root = File("src/main/java/eu/shaffe/tomi/ui/contacts")
        assertTrue("the test must run from the module directory (app/)", root.isDirectory)
        val screen = File(root, "AddContactScreen.kt").readText()
        val flowSource = File(root, "ContactExchangeFlow.kt").readText()
        val model = File(root, "AddContactViewModel.kt").readText()
        val forbidden = listOf(
            "Clipboard", "ClipData", "SelectionContainer", "ShareCompat", "ACTION_SEND", "createChooser", "setPrimaryClip",
            "Intent(", "startActivity", "ContentCopy", "Icons.Outlined.Share", "SavedStateHandle", "println(", "Timber",
        )
        // What a code, a name or a typed field could be kept by: a saved state, or a log line.
        val keeping = Regex("""rememberSaveable\s*[({]|\bLog\.[a-z]\(|\.printStackTrace\(""")
        for ((name, source) in listOf("AddContactScreen" to screen, "ContactExchangeFlow" to flowSource, "AddContactViewModel" to model)) {
            for (word in forbidden) assertFalse("$name mentions $word", source.contains(word))
            assertFalse("$name keeps or logs something", keeping.containsMatchIn(source))
        }
        // The pairing composables the screen draws a code with (the QR code, the digits, the countdown) are clean as well: no way out for a code there.
        val pairing = File("src/main/java/eu/shaffe/tomi/ui/pairing")
        for (file in listOf("QrCode.kt", "PairingScreen.kt", "Countdown.kt")) {
            val source = File(pairing, file).readText()
            for (word in forbidden) assertFalse("$file mentions $word", source.contains(word))
        }
        // A secure window for the whole screen, and the text of a code cannot be selected.
        assertTrue(screen.contains("FlagSecureEffect(enabled = true, hideOverlays = true)"))
        assertTrue(screen.contains("DisableSelection"))
    }

    // ---- step 2: enter a code --------------------------------------------------------------------------------------------------------

    @Test
    fun scanningIsOfferedInPersonOnly() = runTest(UnconfinedTestDispatcher()) {
        val inPerson = rig(fake())
        inPerson.toRole(VerificationLevel.InPerson)
        inPerson.enterCode()
        assertTrue((inPerson.state.value as AddContactState.EnterCode).canScan)

        val remote = rig(fake())
        remote.toRole(VerificationLevel.Remote)
        remote.enterCode()
        assertFalse((remote.state.value as AddContactState.EnterCode).canScan)
    }

    @Test
    fun aScanInARemoteExchangeDoesNothing() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = rig(core)
        flow.toRole(VerificationLevel.Remote)
        flow.enterCode()
        flow.submitScanned(SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard"))
        assertEquals(AddContactState.EnterCode(VerificationLevel.Remote), flow.state.value)
        assertTrue("nothing was joined", core.calls.none { it.startsWith("join") })
        assertTrue(core.exchanges.isEmpty())
    }

    @Test
    fun aScanInPersonJoinsLikeATypedCode() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.enterCode()
        flow.submitScanned(SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard"))
        assertTrue("join:InPerson" in core.calls)
        assertTrue(flow.state.value is AddContactState.Verify)
    }

    @Test
    fun aTypedCodeJoinsInTheDeclaredMode() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = rig(core)
        flow.toRole(VerificationLevel.Remote)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))
        assertTrue("join:Remote" in core.calls)
        assertEquals(3, flow.state.value.step)
    }

    @Test
    fun aBlankCodeIsNotSent() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.enterCode()
        flow.submitCode(SensitiveText("   "))
        assertEquals(AddContactState.EnterCode(VerificationLevel.InPerson, invalid = true), flow.state.value)
        assertTrue(core.calls.none { it.startsWith("join") })
    }

    @Test
    fun aCodeThatCannotBeReadKeepsTheScreenAndConsumesNothing() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.enterCode()
        // A pairing code, a link of another relay, a typo: the core says InvalidCode and no session exists.
        core.nextFailure = ContactFailure.InvalidCode
        flow.submitCode(SensitiveText("7-crayon-renard"))
        assertEquals(AddContactState.EnterCode(VerificationLevel.InPerson, invalid = true), flow.state.value)
        assertTrue(core.exchanges.isEmpty())

        flow.submitCode(SensitiveText("4821-crayon-renard"))
        assertTrue(flow.state.value is AddContactState.Verify)
    }

    // ---- step 3: compare -------------------------------------------------------------------------------------------------------------

    private fun TestScope.toVerify(
        core: FakeContactsCore,
        mode: VerificationLevel = VerificationLevel.InPerson,
        reverifyPeer: String? = null,
        relay: String? = null,
    ): ContactExchangeFlow {
        val flow = rig(core, reverifyPeer, relay)
        flow.toRole(mode)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))
        assertTrue(flow.state.value is AddContactState.Verify)
        return flow
    }

    @Test
    fun theComparisonShowsWhatTheCoreSaidAndTheRelay() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = toVerify(core, relay = "relay.example.org")
        val verify = flow.state.value as AddContactState.Verify
        assertEquals(VerificationLevel.InPerson, verify.level)
        assertEquals("482913", verify.verificationCode.digits)
        assertEquals("Léa", verify.displayName)
        assertEquals("Léa", verify.petname)
        assertFalse(verify.fullCodeRequired)
        assertEquals("relay.example.org", verify.relayAuthority)
    }

    @Test
    fun theNameOfTheContactStartsAsTheSanitisedNameTheyPresent() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.nextPrompt = prompt(displayName = "  Léa\u0007 Roux  ")
        val verify = toVerify(core).state.value as AddContactState.Verify
        assertEquals("Léa Roux", verify.petname)
        assertEquals("  Léa\u0007 Roux  ", verify.displayName)
    }

    @Test
    fun theLinkTakesTheWeakerLevelAndTheScreenSeesIt() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        // This side declared "in person"; the other chose the live call: the link will be "Verified remotely".
        core.nextPrompt = prompt(level = VerificationLevel.Remote)
        val verify = toVerify(core, VerificationLevel.InPerson).state.value as AddContactState.Verify
        assertEquals(VerificationLevel.InPerson, verify.mode)
        assertEquals(VerificationLevel.Remote, verify.level)
    }

    @Test
    fun identicalPassesTheSanitisedNameAndEndsOnTheNewContact() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.nextContact = fakeContact(PEER_A, "Léa")
        val flow = toVerify(core)
        flow.confirm("  Léa\n ", fullCodeCompared = false)

        val done = flow.state.value as AddContactState.Done
        assertEquals(PEER_A, done.contact.peerSpaceId)
        assertFalse(done.reverified)
        assertEquals(listOf<String?>("Léa"), core.exchanges.single().petnames)
        assertEquals(listOf(false), core.exchanges.single().confirmations.map { it.second })
        assertFalse("a finished exchange is not cancelled", core.exchanges.single().cancelled)
    }

    @Test
    fun aBlankNameIsNotConfirmed() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = toVerify(core)
        flow.confirm(" \n", fullCodeCompared = false)
        assertTrue(flow.state.value is AddContactState.Verify)
        assertTrue("confirm" !in core.calls)
    }

    @Test
    fun fullCodeRequiredKeepsIdenticalDisabledUntilTheBoxIsTicked() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.nextPrompt = prompt(level = VerificationLevel.Remote, reverify = true, fullCodeRequired = true)
        val flow = toVerify(core, VerificationLevel.Remote, reverifyPeer = null)
        val verify = flow.state.value as AddContactState.Verify
        assertTrue(verify.fullCodeRequired)
        assertTrue(verify.reverify)
        assertEquals(listOf("9257", "6426", "4818", "1552", "7200"), verify.safetyCode.groups())

        // Not ticked: nothing reaches the core, the comparison stays, with the reason.
        flow.confirm("Léa", fullCodeCompared = false)
        assertEquals(verify.copy(notice = ContactFailure.FullCodeRequired), flow.state.value)
        assertTrue("confirm" !in core.calls)
        assertFalse(core.exchanges.single().cancelled)

        flow.confirm("Léa", fullCodeCompared = true)
        val done = flow.state.value as AddContactState.Done
        assertTrue("a re-verification says so", done.reverified)
        assertEquals(listOf(true), core.exchanges.single().confirmations.map { it.second })
    }

    @Test
    fun theCoreRefusingTheFullCodeKeepsTheSessionAlive() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = toVerify(core)
        val verify = flow.state.value as AddContactState.Verify
        core.nextFailure = ContactFailure.FullCodeRequired
        flow.confirm("Léa", fullCodeCompared = false)
        assertEquals(verify.copy(notice = ContactFailure.FullCodeRequired), flow.state.value)
        assertFalse("the exchange is still open", core.exchanges.single().cancelled)

        flow.confirm("Léa", fullCodeCompared = false)
        assertTrue(flow.state.value is AddContactState.Done)
    }

    @Test
    fun aNetworkFailureAtTheConfirmationIsStillAConfirmation() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val gate = CompletableDeferred<Unit>()
        core.doneGate = gate
        val flow = toVerify(core)
        // The core stored this side's confirmation and sends it later: the person has confirmed, so the screen waits for the link.
        core.nextFailure = ContactFailure.Network
        flow.confirm("Léa", fullCodeCompared = false)
        assertEquals(AddContactState.Confirming(VerificationLevel.InPerson), flow.state.value)
        assertTrue("awaitDone" !in core.calls)
        assertFalse(core.exchanges.single().cancelled)

        gate.complete(Unit)
        assertTrue("awaitDone" in core.calls)
        assertTrue(flow.state.value is AddContactState.Done)
        assertFalse(core.exchanges.single().cancelled)
    }

    @Test
    fun backIsIgnoredWhileTheConfirmationIsOut() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val gate = CompletableDeferred<Unit>()
        core.doneGate = gate
        val flow = toVerify(core)
        flow.confirm("Léa", fullCodeCompared = false)
        assertEquals(AddContactState.Confirming(VerificationLevel.InPerson), flow.state.value)

        assertTrue("handled: the screen does not leave", flow.back())
        assertEquals(AddContactState.Confirming(VerificationLevel.InPerson), flow.state.value)
        assertFalse(core.exchanges.single().cancelled)

        gate.complete(Unit)
        assertTrue(flow.state.value is AddContactState.Done)
    }

    @Test
    fun anyOtherFailureAtTheConfirmationEndsAndClosesTheSession() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = toVerify(core)
        core.nextFailure = ContactFailure.Unexpected
        flow.confirm("Léa", fullCodeCompared = false)
        assertEquals(AddContactState.Failed(ContactFailure.Unexpected), flow.state.value)
        assertTrue("the channel is closed again", core.exchanges.single().cancelled)
    }

    @Test
    fun differentEndsTheExchangeWithTheMismatchMessage() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = toVerify(core)
        flow.different()
        val failed = flow.state.value as AddContactState.Failed
        assertEquals(ContactFailure.WrongCode, failed.reason)
        assertEquals(R.string.contacts_error_wrong_code, AddContactMessages.of(failed))
        assertTrue(core.exchanges.single().cancelled)
        assertTrue("confirm" !in core.calls)
    }

    @Test
    fun aWrongCodeShowsItsMessageAndClosesTheSession() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val gate = CompletableDeferred<Unit>()
        core.peerGate = gate
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.showMyCode()
        assertTrue(flow.state.value is AddContactState.ShowCode)

        // The other person typed a wrong code: the key exchange fails, which reads as a wrong code.
        core.nextFailure = ContactFailure.WrongCode
        gate.complete(Unit)
        val failed = flow.state.value as AddContactState.Failed
        assertEquals(ContactFailure.WrongCode, failed.reason)
        assertEquals(R.string.contacts_error_wrong_code, AddContactMessages.of(failed))
        assertTrue(core.exchanges.single().cancelled)

        flow.retry()
        assertEquals(AddContactState.ChooseMode(VerificationLevel.InPerson), flow.state.value)
    }

    @Test
    fun anExpiredCodeEndsTheAttemptWithItsMessage() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val gate = CompletableDeferred<Unit>()
        core.peerGate = gate
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.showMyCode()
        core.nextFailure = ContactFailure.Expired
        gate.complete(Unit)
        val failed = flow.state.value as AddContactState.Failed
        assertEquals(R.string.contacts_error_expired, AddContactMessages.of(failed))
    }

    // ---- re-verification -------------------------------------------------------------------------------------------------------------

    @Test
    fun aReverificationKnowsTheContactAndKeepsItsName() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.contactsState.value = listOf(fakeContact(PEER_A, "Léa perso"))
        core.nextPrompt = prompt(reverify = true, displayName = "Léa Roux")
        val flow = toVerify(core, reverifyPeer = PEER_A)

        assertEquals("Léa perso", flow.targetName.value)
        val verify = flow.state.value as AddContactState.Verify
        assertEquals("the name of the existing contact, not the one they present", "Léa perso", verify.petname)
        assertEquals("Léa Roux", verify.displayName)
        flow.confirm("Léa perso", fullCodeCompared = false)
        assertEquals(listOf<String?>("Léa perso"), core.exchanges.single().petnames)
        assertTrue((flow.state.value as AddContactState.Done).reverified)
    }

    @Test
    fun anExistingContactKeepsItsNameWhateverTheFlowWasOpenedFor() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.contactsState.value = listOf(fakeContact(PEER_A, "Léa perso"))
        // The core does not flag it as a re-verification (same anchor), and nothing named the contact: the name is still kept.
        core.nextPrompt = prompt(reverify = false, displayName = "Léa Roux")
        val flow = toVerify(core, reverifyPeer = null)
        assertEquals("Léa perso", (flow.state.value as AddContactState.Verify).petname)
        flow.confirm("Léa perso", fullCodeCompared = false)
        assertEquals(listOf<String?>("Léa perso"), core.exchanges.single().petnames)
        assertFalse((flow.state.value as AddContactState.Done).reverified)
    }

    @Test
    fun aFlowOpenedForAContactEndsAsAReverification() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.contactsState.value = listOf(fakeContact(PEER_A, "Léa"))
        core.nextPrompt = prompt(reverify = false)
        val flow = toVerify(core, reverifyPeer = PEER_A)
        flow.confirm("Léa", fullCodeCompared = false)
        assertTrue((flow.state.value as AddContactState.Done).reverified)
    }

    @Test
    fun aCodeOfSomebodyElseIsRefusedWhenAContactIsBeingVerifiedAgain() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.contactsState.value = listOf(fakeContact(PEER_A, "Léa"), fakeContact(peerB, "Marc"))
        core.nextPrompt = prompt(peer = peerB)
        val flow = rig(core, reverifyPeer = PEER_A)
        flow.toRole(VerificationLevel.InPerson)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))

        val failed = flow.state.value as AddContactState.Failed
        assertTrue(failed.otherPerson)
        assertEquals(R.string.contact_add_error_other_person, AddContactMessages.of(failed))
        assertTrue("the exchange with somebody else is closed", core.exchanges.single().cancelled)
        assertTrue("nothing is confirmed", "confirm" !in core.calls)
    }

    @Test
    fun aNewContactAcceptsAnyone() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.nextPrompt = prompt(peer = peerB)
        val flow = toVerify(core, reverifyPeer = null)
        assertTrue(flow.state.value is AddContactState.Verify)
    }

    // ---- leaving ---------------------------------------------------------------------------------------------------------------------

    @Test
    fun leavingClosesTheSessionAndNothingComesBackAfterwards() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val gate = CompletableDeferred<Unit>()
        core.peerGate = gate
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.showMyCode()
        val shown = flow.state.value
        assertFalse(core.exchanges.single().cancelled)

        flow.abort()
        assertTrue(core.exchanges.single().cancelled)
        // The other person arrives late: the screen is gone, nothing is shown.
        gate.complete(Unit)
        assertEquals(shown, flow.state.value)
    }

    @Test
    fun backFromTheCodeClosesTheSessionAndGoesBackToTheRoles() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        core.peerGate = CompletableDeferred()
        val flow = rig(core)
        flow.toRole(VerificationLevel.InPerson)
        flow.showMyCode()
        assertTrue(flow.back())
        assertEquals(AddContactState.ChooseRole(VerificationLevel.InPerson), flow.state.value)
        assertTrue(core.exchanges.single().cancelled)
    }

    @Test
    fun backFromTheComparisonClosesTheSession() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val flow = toVerify(core)
        assertTrue(flow.back())
        assertEquals(AddContactState.ChooseRole(VerificationLevel.InPerson), flow.state.value)
        assertTrue(core.exchanges.single().cancelled)
    }

    @Test
    fun backWalksTheStepsAndLeavesFromTheFirst() = runTest(UnconfinedTestDispatcher()) {
        val flow = rig(fake())
        assertFalse("nowhere to go back to: the screen leaves", flow.back())
        flow.toRole(VerificationLevel.Remote)
        assertTrue(flow.back())
        assertEquals(AddContactState.ChooseMode(VerificationLevel.Remote), flow.state.value)
        flow.continueFromMode()
        flow.confirmLiveCall()
        flow.enterCode()
        assertTrue(flow.back())
        assertEquals(AddContactState.ChooseRole(VerificationLevel.Remote), flow.state.value)
    }

    @Test
    fun aSessionThatComesBackAfterTheScreenWentIsClosedAtOnce() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val gate = CompletableDeferred<Unit>()
        // The core starts the exchange and runs it to its end even if the caller left: the session arrives late.
        val slow = object : ContactsCore by core {
            override suspend fun startInvite(mode: VerificationLevel): ContactExchangeSession {
                gate.await()
                return core.startInvite(mode)
            }
        }
        val flow = rig(slow)
        flow.toRole(VerificationLevel.InPerson)
        flow.showMyCode()
        assertEquals(AddContactState.Starting(VerificationLevel.InPerson), flow.state.value)
        flow.abort()

        gate.complete(Unit)
        assertEquals("the late session is closed, never lost", true, core.exchanges.single().cancelled)
        assertEquals(AddContactState.Starting(VerificationLevel.InPerson), flow.state.value)
    }

    @Test
    fun aSessionThatComesBackAfterGoingBackIsClosedToo() = runTest(UnconfinedTestDispatcher()) {
        val core = fake()
        val gate = CompletableDeferred<Unit>()
        val slow = object : ContactsCore by core {
            override suspend fun join(codeOrLink: SensitiveText, mode: VerificationLevel): ContactExchangeSession {
                gate.await()
                return core.join(codeOrLink, mode)
            }
        }
        val flow = rig(slow)
        flow.toRole(VerificationLevel.InPerson)
        flow.enterCode()
        flow.submitCode(SensitiveText("4821-crayon-renard"))
        assertTrue(flow.back())
        gate.complete(Unit)
        assertTrue(core.exchanges.single().cancelled)
        assertEquals(AddContactState.ChooseRole(VerificationLevel.InPerson), flow.state.value)
    }

    // ---- what the states print -------------------------------------------------------------------------------------------------------

    @Test
    fun noStatePrintsACodeOrAName() = runTest(UnconfinedTestDispatcher()) {
        val core = fake(presented = "PRESENTED")
        core.peerGate = CompletableDeferred()
        core.nextPrompt = ContactExchangePrompt(
            VerificationCode("482913"), SafetyCode("9257 6426 4818 1552 7200"), "Léa-DISPLAY", VerificationLevel.InPerson,
            reverify = false, fullCodeRequired = true, peerSpaceId = PEER_A, peerDeviceCount = 1,
        )
        val flow = rig(core, relay = "relay.example.org")
        val printed = mutableListOf<String>()
        flow.toRole(VerificationLevel.InPerson)
        flow.showMyCode()
        printed += flow.state.value.toString()
        core.peerGate!!.complete(Unit)
        printed += flow.state.value.toString()
        flow.confirm("Léa-PETNAME", fullCodeCompared = true)
        printed += flow.state.value.toString()

        val needles = listOf("482913", "482 913", "9257", "6426", "1552", "7200", "4821", "crayon", "renard", "DISPLAY", "PETNAME", "PRESENTED", "Léa")
        for (text in printed) for (needle in needles) assertFalse("$text leaks $needle", text.contains(needle))
        assertEquals(3, printed.size)
    }
}
