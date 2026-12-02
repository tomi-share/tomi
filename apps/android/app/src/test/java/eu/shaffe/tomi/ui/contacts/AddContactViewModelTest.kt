package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactExchangePrompt
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.PEER_A
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.SafetyCode
import eu.shaffe.tomi.core.SensitiveText
import eu.shaffe.tomi.core.VerificationCode
import eu.shaffe.tomi.core.VerificationLevel
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** "Add a contact" on its view model: it ends with the screen, maps what the core says, and never prints a code. */
@OptIn(ExperimentalCoroutinesApi::class)
class AddContactViewModelTest {
    private val dispatcher = UnconfinedTestDispatcher()
    private val appScope = CoroutineScope(SupervisorJob() + dispatcher)

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun core(): FakeContactsCore = FakeContactsCore().also { it.presented = "Moi" }

    private fun viewModel(core: FakeContactsCore, reverifyPeer: String? = null, relay: String? = "relay.example.org") =
        AddContactViewModel(core, relay = { relay }, appScope = appScope, reverifyPeer = reverifyPeer, now = { 0L })

    /** What the framework does when the screen's entry leaves the back stack. */
    private fun AddContactViewModel.clear() {
        val onCleared = AddContactViewModel::class.java.getDeclaredMethod("onCleared")
        onCleared.isAccessible = true
        onCleared.invoke(this)
    }

    private fun AddContactViewModel.toCode(mode: VerificationLevel = VerificationLevel.InPerson) {
        selectMode(mode)
        continueFromMode()
        if (mode == VerificationLevel.Remote) confirmLiveCall()
        showMyCode()
    }

    private fun AddContactViewModel.toVerify() {
        selectMode(VerificationLevel.InPerson)
        continueFromMode()
        enterCode()
        submitCode(SensitiveText("4821-crayon-renard"))
        assertTrue(state.value is AddContactState.Verify)
    }

    @Test
    fun clearingTheViewModelCancelsTheOpenSession() {
        val core = core()
        core.peerGate = CompletableDeferred()
        val vm = viewModel(core)
        vm.toCode()
        assertTrue(vm.state.value is AddContactState.ShowCode)
        assertFalse(core.exchanges.single().cancelled)

        vm.clear()
        assertTrue("the channel is closed at the relay", core.exchanges.single().cancelled)
        assertTrue("cancel" in core.calls)
    }

    @Test
    fun clearingBeforeAnyExchangeDoesNothing() {
        val core = core()
        val vm = viewModel(core)
        vm.clear()
        assertTrue(core.exchanges.isEmpty())
        assertTrue("cancel" !in core.calls)
    }

    @Test
    fun clearingAFinishedExchangeClosesNothingMore() {
        val core = core()
        val vm = viewModel(core)
        vm.toVerify()
        vm.confirm("Léa", fullCodeCompared = false)
        assertTrue(vm.state.value is AddContactState.Done)
        vm.clear()
        assertFalse("a finished exchange is not cancelled", core.exchanges.single().cancelled)
    }

    @Test
    fun theUserLeavingClosesTheSessionToo() {
        val core = core()
        core.peerGate = CompletableDeferred()
        val vm = viewModel(core)
        vm.toCode(VerificationLevel.Remote)
        vm.abort()
        assertTrue(core.exchanges.single().cancelled)
    }

    @Test
    fun everyFailureOfTheWaitHasItsOwnMessage() {
        val expected = mapOf(
            ContactFailure.Expired to R.string.contacts_error_expired,
            ContactFailure.Taken to R.string.contacts_error_taken,
            ContactFailure.Cancelled to R.string.contacts_error_cancelled,
            ContactFailure.WrongCode to R.string.contacts_error_wrong_code,
            ContactFailure.UpdateRequired to R.string.contacts_error_update_required,
            ContactFailure.SelfLink to R.string.contacts_error_self_link,
            ContactFailure.TooManyDevices to R.string.contacts_error_too_many_devices,
            ContactFailure.ContactBlocked to R.string.contacts_error_blocked,
            ContactFailure.Network to R.string.snackbar_action_failed,
            ContactFailure.Unexpected to R.string.contacts_error_unexpected,
        )
        for ((failure, message) in expected) {
            val core = core()
            val gate = CompletableDeferred<Unit>()
            core.peerGate = gate
            val vm = viewModel(core)
            vm.toCode()
            core.nextFailure = failure
            gate.complete(Unit)
            val state = vm.state.value
            assertEquals(AddContactState.Failed(failure), state)
            assertEquals(message, AddContactMessages.of(state as AddContactState.Failed))
            assertTrue("$failure closes the session", core.exchanges.single().cancelled)
        }
    }

    @Test
    fun theFailuresOfTheStartAreShownAsMessages() {
        val expected = mapOf(
            ContactFailure.ExchangeBusy to R.string.contacts_error_exchange_busy,
            ContactFailure.ChannelLimit to R.string.contacts_error_exchange_busy,
            ContactFailure.Unavailable to R.string.contacts_error_unavailable,
            ContactFailure.DeviceBlocked to R.string.contacts_error_device_blocked,
        )
        for ((failure, message) in expected) {
            val core = core()
            val vm = viewModel(core)
            vm.selectMode(VerificationLevel.InPerson)
            vm.continueFromMode()
            core.nextFailure = failure
            vm.showMyCode()
            val state = vm.state.value as AddContactState.Failed
            assertEquals(failure, state.reason)
            assertEquals(message, AddContactMessages.of(state))
        }
    }

    @Test
    fun aSuccessEndsOnTheNewContactTheNavigationOpens() {
        val core = core()
        core.nextContact = fakeContact(PEER_A, "Léa")
        val vm = viewModel(core)
        vm.toVerify()
        vm.confirm("Léa", fullCodeCompared = false)
        val done = vm.state.value as AddContactState.Done
        assertEquals(PEER_A, done.contact.peerSpaceId)
        assertNull("a new contact, not a re-verification", vm.reverifyPeer)
        assertFalse(done.reverified)
    }

    @Test
    fun aReverificationIsGivenTheContactAndEndsOnIt() {
        val core = core()
        core.contactsState.value = listOf(fakeContact(PEER_A, "Léa perso"))
        core.nextPrompt = FakeContactsCore.DEFAULT_PROMPT.copy(reverify = true)
        val vm = viewModel(core, reverifyPeer = PEER_A)
        assertEquals(PEER_A, vm.reverifyPeer)
        assertEquals("Léa perso", vm.targetName.value)
        vm.toVerify()
        vm.confirm("Léa perso", fullCodeCompared = false)
        val done = vm.state.value as AddContactState.Done
        assertEquals(PEER_A, done.contact.peerSpaceId)
        assertTrue(done.reverified)
    }

    @Test
    fun theRelayOfTheDeviceIsOnTheComparison() {
        val vm = viewModel(core(), relay = "relay.example.org")
        vm.toVerify()
        assertEquals("relay.example.org", (vm.state.value as AddContactState.Verify).relayAuthority)
        val without = viewModel(core(), relay = null)
        without.toVerify()
        assertNull((without.state.value as AddContactState.Verify).relayAuthority)
    }

    @Test
    fun aRemoteExchangeHasNoQrCodeOnTheViewModelEither() {
        val core = core()
        core.peerGate = CompletableDeferred()
        val vm = viewModel(core)
        vm.toCode(VerificationLevel.Remote)
        val shown = vm.state.value as AddContactState.ShowCode
        assertNull(shown.qr)
        assertEquals(VerificationLevel.Remote, shown.mode)
    }

    @Test
    fun theStateAndTheViewModelPrintNoCodeAndNoName() {
        val core = core()
        core.nextPrompt = ContactExchangePrompt(
            VerificationCode("482913"), SafetyCode("9257 6426 4818 1552 7200"), "Léa-DISPLAY", VerificationLevel.InPerson,
            reverify = false, fullCodeRequired = false, peerSpaceId = PEER_A, peerDeviceCount = 1,
        )
        val vm = viewModel(core)
        vm.toVerify()
        val printed = listOf(vm.state.value.toString(), vm.toString().substringAfter('@', ""))
        for (text in printed) {
            for (needle in listOf("482913", "9257", "6426", "1552", "7200", "crayon", "renard", "DISPLAY")) {
                assertFalse("$text leaks $needle", text.contains(needle))
            }
        }
    }
}
