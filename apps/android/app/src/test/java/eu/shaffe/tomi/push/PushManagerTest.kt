package eu.shaffe.tomi.push

import eu.shaffe.tomi.core.FakeTomiCore
import eu.shaffe.tomi.core.TomiCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

/**
 * What [PushManager] does with the address of the phone: registered once in a real space, again when it changes, taken back when push is
 * turned off or nothing can be used any more, one service at a time in the order UnifiedPush then FCM, and nothing at all outside a real
 * space. The services and the core are doubles; time is virtual.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PushManagerTest {
    private val fakeScope = CoroutineScope(Job())

    @After
    fun tearDown() {
        fakeScope.coroutineContext[Job]?.cancel()
    }

    private class FakeProvider(override val service: PushService, var usable: Boolean = true, var choice: Boolean = false) : PushProvider {
        val calls = mutableListOf<String>()
        var picked: String? = null
        override fun isUsable() = usable
        override fun start() {
            calls += "start"
        }
        override fun stop() {
            calls += "stop"
        }
        override fun needsChoice() = choice && picked == null
        override fun choices() = if (choice) listOf(PushChoice("a", "App A", picked == "a"), PushChoice("b", "App B", picked == "b")) else emptyList()
        override fun choose(id: String) {
            picked = id
        }
        override fun label() = if (service == PushService.UnifiedPush) "ntfy" else null
        fun count(call: String) = calls.count { it == call }
    }

    /** The calls the manager makes to the relay, in order, and the failures to make it throw. */
    private class RecordingCore(inner: FakeTomiCore, paired: Boolean, demo: Boolean) : TomiCore by inner {
        val pairedFlow = MutableStateFlow(paired)
        val demoFlow = MutableStateFlow(demo)
        val calls = mutableListOf<String>()
        var failNext = 0

        /** What the relay lists (null: it does not say, an older relay). */
        var relayServices: Set<String>? = null
        override suspend fun relayPushServices(): Set<String>? = relayServices
        override val isPaired: StateFlow<Boolean> = pairedFlow
        override val isDemo: StateFlow<Boolean> = demoFlow

        override suspend fun registerPush(provider: String, token: String) {
            if (failNext > 0) {
                failNext--
                throw IOException("offline")
            }
            calls += "register $provider $token"
        }

        override suspend fun unregisterPush() {
            calls += "unregister"
        }
    }

    private class MemoryPreference(override var enabled: Boolean = true, override var relayMayHoldAddress: Boolean = false) : PushPreference

    private class Setup(
        val core: RecordingCore,
        val up: FakeProvider,
        val fcm: FakeProvider,
        val preference: MemoryPreference,
        val online: MutableStateFlow<Boolean>,
        val manager: PushManager,
    )

    private fun TestScope.setup(
        paired: Boolean = true,
        demo: Boolean = false,
        upUsable: Boolean = true,
        fcmUsable: Boolean = true,
        preference: MemoryPreference = MemoryPreference(),
        online: Boolean = true,
        relayServices: Set<String>? = null,
    ): Setup {
        val core = RecordingCore(FakeTomiCore(fakeScope, startPaired = paired), paired, demo)
        core.relayServices = relayServices
        val up = FakeProvider(PushService.UnifiedPush, upUsable)
        val fcm = FakeProvider(PushService.Fcm, fcmUsable)
        val onlineFlow = MutableStateFlow(online)
        val manager = PushManager(listOf(up, fcm), core, preference, backgroundScope, onlineFlow, MutableStateFlow(true))
        manager.start()
        runCurrent()
        return Setup(core, up, fcm, preference, onlineFlow, manager)
    }

    @Test
    fun theFirstUsableServiceIsStartedAndItsAddressIsRegisteredOnce() = runTest {
        val s = setup()
        assertEquals(1, s.up.count("start"))
        assertEquals("the other service is not asked", emptyList<String>(), s.fcm.calls)
        assertEquals("nothing to register before the service gives an address", emptyList<String>(), s.core.calls)

        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(listOf("register unifiedpush https://ntfy.example.org/up1"), s.core.calls)
        assertTrue(s.preference.relayMayHoldAddress)
        assertTrue(s.manager.state.value.registered)
        assertEquals(PushService.UnifiedPush, s.manager.state.value.service)
        assertEquals("ntfy", s.manager.state.value.label)

        // The same address again (the distributor sends it at each registration, the app calls refresh): nothing more.
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        s.manager.refresh()
        runCurrent()
        assertEquals(1, s.core.calls.size)
        assertEquals("the service is started once per run", 1, s.up.count("start"))

        // A changed address is registered again.
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up2")
        runCurrent()
        assertEquals("register unifiedpush https://ntfy.example.org/up2", s.core.calls.last())
        assertEquals(2, s.core.calls.size)
    }

    @Test
    fun aServiceTheRelayDoesNotListIsNeverStartedNorRegistered() = runTest {
        // The relay serves FCM only: UnifiedPush would be registered and never used, so FCM takes over although it comes second.
        val s = setup(relayServices = setOf("fcm"))
        assertEquals(emptyList<String>(), s.up.calls)
        assertEquals(1, s.fcm.count("start"))
        s.manager.onAddress(PushService.Fcm, "fcm-token")
        runCurrent()
        assertEquals(listOf("register fcm fcm-token"), s.core.calls)
        assertEquals(PushService.Fcm, s.manager.state.value.service)
        assertTrue(s.manager.state.value.relayOffers)
    }

    @Test
    fun aRelayThatListsNoServiceOfOursOffersNothingAndKeepsTheScreenAway() = runTest {
        val s = setup(relayServices = emptySet())
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(emptyList<String>(), s.up.calls)
        assertEquals(emptyList<String>(), s.fcm.calls)
        assertEquals(emptyList<String>(), s.core.calls)
        val state = s.manager.state.value
        assertNull(state.service)
        assertFalse(state.relayOffers)
        assertFalse("the feed offers no hint, a distributor would change nothing", PushHint.shouldShow(state, dismissed = false))
    }

    @Test
    fun aRelayThatSwitchesTheServiceOnIsUsedAtTheNextLook() = runTest {
        val s = setup(relayServices = emptySet())
        assertFalse(s.manager.state.value.relayOffers)

        // The next session lists UnifiedPush; the app looks again when it comes back to the foreground.
        s.core.relayServices = setOf("unifiedpush")
        s.manager.refresh()
        runCurrent()
        assertTrue(s.manager.state.value.relayOffers)
        assertEquals(1, s.up.count("start"))
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(listOf("register unifiedpush https://ntfy.example.org/up1"), s.core.calls)
        assertTrue(s.manager.state.value.registered)
    }

    @Test
    fun aRelayThatDoesNotSayWhatItServesIsUsedAsBefore() = runTest {
        val s = setup(relayServices = null)
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(listOf("register unifiedpush https://ntfy.example.org/up1"), s.core.calls)
        assertTrue(s.manager.state.value.relayOffers)
    }

    @Test
    fun nothingHappensOutsideARealSpace() = runTest {
        val demo = setup(demo = true)
        demo.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(emptyList<String>(), demo.up.calls)
        assertEquals(emptyList<String>(), demo.core.calls)
        assertFalse(demo.manager.state.value.inSpace)

        val unpaired = setup(paired = false)
        unpaired.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(emptyList<String>(), unpaired.up.calls)
        assertEquals(emptyList<String>(), unpaired.core.calls)
    }

    @Test
    fun joiningASpaceStartsTheServiceAndRegisters() = runTest {
        val s = setup(paired = false)
        s.core.pairedFlow.value = true
        runCurrent()
        assertEquals(1, s.up.count("start"))
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(listOf("register unifiedpush https://ntfy.example.org/up1"), s.core.calls)
    }

    @Test
    fun leavingTheSpaceStopsTheServiceAndTheRelayForgetsByItself() = runTest {
        val s = setup()
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertTrue(s.preference.relayMayHoldAddress)

        s.core.pairedFlow.value = false
        runCurrent()
        assertEquals(1, s.up.count("stop"))
        assertFalse("the relay dropped it when the device left", s.preference.relayMayHoldAddress)
        assertEquals("no call to a relay that no longer knows this device", 1, s.core.calls.size)
    }

    @Test
    fun withoutAUnifiedPushDistributorFcmIsUsed() = runTest {
        val s = setup(upUsable = false)
        assertEquals(emptyList<String>(), s.up.calls)
        assertEquals(1, s.fcm.count("start"))
        s.manager.onAddress(PushService.Fcm, "fcm-token")
        runCurrent()
        assertEquals(listOf("register fcm fcm-token"), s.core.calls)
        assertEquals(PushService.Fcm, s.manager.state.value.service)
    }

    @Test
    fun withBothAvailableOnlyUnifiedPushIsUsed() = runTest {
        val s = setup()
        // FCM renews its token whatever we do: kept, never registered while UnifiedPush is in use.
        s.manager.onAddress(PushService.Fcm, "fcm-token")
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(listOf("register unifiedpush https://ntfy.example.org/up1"), s.core.calls)
        assertEquals(emptyList<String>(), s.fcm.calls)
        assertEquals(setOf(PushService.UnifiedPush, PushService.Fcm), s.manager.state.value.usable)
    }

    @Test
    fun whenTheDistributorDisappearsFcmTakesOverAndReplacesTheRegistration() = runTest {
        val s = setup()
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        s.manager.onAddress(PushService.Fcm, "fcm-token")
        runCurrent()

        s.up.usable = false
        s.manager.refresh()
        runCurrent()
        assertEquals(1, s.up.count("stop"))
        assertEquals(1, s.fcm.count("start"))
        assertEquals("register fcm fcm-token", s.core.calls.last())
        assertFalse("replaced, not unregistered", "unregister" in s.core.calls)
        assertEquals(PushService.Fcm, s.manager.state.value.service)
    }

    @Test
    fun whenNothingCanBeUsedAnyMoreTheRelayForgets() = runTest {
        val s = setup(fcmUsable = false)
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()

        s.up.usable = false
        s.manager.refresh()
        runCurrent()
        assertEquals(1, s.up.count("stop"))
        assertEquals("unregister", s.core.calls.last())
        assertFalse(s.preference.relayMayHoldAddress)
        assertNull(s.manager.state.value.service)
        assertTrue(s.manager.state.value.usable.isEmpty())
    }

    @Test
    fun theSwitchStopsTheServiceAndTellsTheRelay_andTurningItOnStartsAgain() = runTest {
        val s = setup()
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()

        s.manager.setEnabled(false)
        runCurrent()
        assertFalse(s.preference.enabled)
        assertEquals(1, s.up.count("stop"))
        assertEquals("unregister", s.core.calls.last())
        assertFalse(s.manager.state.value.enabled)
        assertNull(s.manager.state.value.service)

        s.manager.setEnabled(true)
        runCurrent()
        assertTrue(s.preference.enabled)
        assertEquals("asked again", 2, s.up.count("start"))
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals("register unifiedpush https://ntfy.example.org/up1", s.core.calls.last())
        assertEquals(2, s.core.calls.count { it.startsWith("register") })
    }

    @Test
    fun aSwitchOffThatCouldNotReachTheRelayIsDoneAtTheNextStart() = runTest {
        // The previous run turned push off while offline: the relay may still hold the address.
        val s = setup(preference = MemoryPreference(enabled = false, relayMayHoldAddress = true))
        assertEquals(listOf("unregister"), s.core.calls)
        assertFalse(s.preference.relayMayHoldAddress)
        assertEquals("a service that is off is not asked anything", emptyList<String>(), s.up.calls)

        // And nothing is sent when the relay is known to hold nothing.
        val clean = setup(preference = MemoryPreference(enabled = false))
        assertEquals(emptyList<String>(), clean.core.calls)
    }

    @Test
    fun anAddressGivenWhileOfflineIsRegisteredWhenTheNetworkComes() = runTest {
        val s = setup(online = false)
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(emptyList<String>(), s.core.calls)
        assertFalse(s.manager.state.value.registered)

        s.online.value = true
        runCurrent()
        assertEquals(listOf("register unifiedpush https://ntfy.example.org/up1"), s.core.calls)
        assertTrue(s.manager.state.value.registered)
    }

    @Test
    fun aRefusedRegistrationIsReportedAndTriedAgain() = runTest {
        val s = setup()
        s.core.failNext = 1
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()
        assertEquals(emptyList<String>(), s.core.calls)
        assertTrue(s.manager.state.value.relayFailed)
        assertFalse(s.manager.state.value.registered)

        s.manager.refresh()
        runCurrent()
        assertEquals(listOf("register unifiedpush https://ntfy.example.org/up1"), s.core.calls)
        assertFalse(s.manager.state.value.relayFailed)
        assertTrue(s.manager.state.value.registered)
    }

    @Test
    fun severalDistributorsAndNoChoiceDoNotBlockTheOtherService() = runTest {
        val s = setup()
        s.up.choice = true
        s.manager.refresh()
        runCurrent()
        // Nothing was started on UnifiedPush before the choice appeared, then FCM takes over until the person chooses.
        assertTrue(s.manager.state.value.needsChoice)
        assertTrue(s.manager.state.value.canChoose)
        assertEquals(listOf(PushChoice("a", "App A", false), PushChoice("b", "App B", false)), s.manager.choices(PushService.UnifiedPush))

        s.manager.choose(PushService.UnifiedPush, "b")
        runCurrent()
        assertEquals("b", s.up.picked)
        assertFalse(s.manager.state.value.needsChoice)
        assertEquals(PushService.UnifiedPush, s.manager.state.value.service)
        assertTrue("the choice started the service", s.up.count("start") >= 1)
    }

    @Test
    fun aServiceThatSaysItWasUnregisteredIsLeftAloneUntilTheSwitchIsToggled() = runTest {
        val s = setup()
        s.manager.onAddress(PushService.UnifiedPush, "https://ntfy.example.org/up1")
        runCurrent()

        s.manager.onAddressLost(PushService.UnifiedPush)
        runCurrent()
        assertEquals(1, s.up.count("stop"))
        assertEquals("FCM takes over", PushService.Fcm, s.manager.state.value.service)
        assertEquals(1, s.up.count("start"))

        s.manager.refresh()
        runCurrent()
        assertEquals("not asked again against the person's will", 1, s.up.count("start"))

        s.manager.setEnabled(false)
        runCurrent()
        s.manager.setEnabled(true)
        runCurrent()
        assertEquals("a fresh start asks it again", 2, s.up.count("start"))
    }

    @Test
    fun theAddressIsNeverReadable() {
        val a = PushAddress(PushService.UnifiedPush, "https://ntfy.example.org/up-secret")
        assertFalse(a.toString().contains("secret"))
        assertFalse(a.toString().contains("ntfy"))
        assertEquals(a, PushAddress(PushService.UnifiedPush, "https://ntfy.example.org/up-secret"))
        assertFalse(a == PushAddress(PushService.Fcm, "https://ntfy.example.org/up-secret"))
    }
}
