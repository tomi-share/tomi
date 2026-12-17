package eu.shaffe.tomi.share

import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.DraftAttachment
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.PEER_A
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.FakeTomiCore
import eu.shaffe.tomi.send.AttachmentStaging
import eu.shaffe.tomi.send.ContactOfferCoordinator
import eu.shaffe.tomi.send.ContactSendOutcomes
import eu.shaffe.tomi.send.MemoryOfferStaging
import eu.shaffe.tomi.send.RecordingOfferScheduler
import eu.shaffe.tomi.send.SendCoordinator
import eu.shaffe.tomi.send.SendScheduling
import eu.shaffe.tomi.send.StagedAttachments
import eu.shaffe.tomi.send.UndoDeadline
import eu.shaffe.tomi.ui.send.Recipient
import eu.shaffe.tomi.ui.send.RecipientHint
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import uniffi.tomi_core.TomiException

/**
 * The share target: the quick path (one tap) and the confirmation of a hidden item stay on "My devices"; only the options sheet opened from the
 * "Sent" banner can choose a contact, and then it is files only and never hidden.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class ShareViewModelRecipientTest {
    private val lea = Recipient.Contact(PEER_A, "Léa")

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private class RecordingSendScheduler : SendScheduling {
        val scheduled = mutableListOf<String>()
        val cancelled = mutableListOf<String>()
        override fun schedule(itemId: String, deadline: UndoDeadline) {
            scheduled += itemId
        }

        override fun ensureScheduled(itemId: String) = Unit
        override fun cancel(itemId: String) {
            cancelled += itemId
        }
    }

    /**
     * The staging of the person's own devices: copies nothing, counts its calls, and can wait for a test to let it end. It keeps every file
     * (a share whose files were all left out is not sent).
     */
    private class CountingStaging : AttachmentStaging {
        var calls = 0
        var gate: CompletableDeferred<Unit>? = null

        override suspend fun stage(draftId: String, streams: List<SharedStream>): StagedAttachments {
            calls++
            gate?.await()
            val kept = streams.map { DraftAttachment("/staged/${it.name}", it.name ?: "file", it.mime ?: "application/octet-stream", it.size ?: 0) }
            return StagedAttachments(kept, 0)
        }

        override fun cleanup(draftId: String) = Unit
    }

    private class Harness(
        val vm: ShareViewModel,
        val contacts: FakeContactsCore,
        val sendScheduler: RecordingSendScheduler,
        val offerScheduler: RecordingOfferScheduler,
        val offerStaging: MemoryOfferStaging,
        val elapsed: LongArray,
        val sendStaging: CountingStaging,
        val core: FakeTomiCore,
    )

    private fun TestScope.harness(): Harness {
        val fake = FakeContactsCore().also { it.contactsState.value = listOf(fakeContact(PEER_A, "Léa")) }
        val core = FakeTomiCore(backgroundScope, contacts = fake, startPaired = true)
        val elapsed = longArrayOf(10_000L)
        val sendScheduler = RecordingSendScheduler()
        val sendStaging = CountingStaging()
        val sendCoordinator = SendCoordinator(core, sendScheduler, sendStaging, elapsedRealtimeMs = { elapsed[0] }, newId = { "item-1" })
        val offerScheduler = RecordingOfferScheduler()
        val offerStaging = MemoryOfferStaging()
        val offers = ContactOfferCoordinator(
            fake, offerScheduler, offerStaging, ContactSendOutcomes(),
            elapsedRealtimeMs = { elapsed[0] }, newId = { "draft-1" }, ioDispatcher = Dispatchers.Unconfined,
        )
        return Harness(ShareViewModel(core, OwnAuthorityCheck { false }, sendCoordinator, offers), fake, sendScheduler, offerScheduler, offerStaging, elapsed, sendStaging, core)
    }

    private fun files(vararg names: String, size: Long? = 10) = ShareInput(streams = names.map { SharedStream("content://x/$it", "application/pdf", it, size) })

    private fun Harness.share(input: ShareInput) = vm.start { input }

    private fun Harness.options() {
        vm.openOptions()
        assertTrue(vm.state.value is ShareUiState.Options)
    }

    // --- the quick path ---

    @Test
    fun `files the relay does not take are told as such, any other failure stays the generic one`() = runTest {
        val h = harness()
        h.core.enqueueFailure = TomiException.InvalidInput("too_large_for_relay: files larger in all than the relay limit")
        h.share(files("devis.pdf"))
        assertEquals(ShareUiState.TooLargeForRelay, h.vm.state.value)
        assertTrue(h.sendScheduler.scheduled.isEmpty())

        val other = harness()
        other.core.enqueueFailure = TomiException.InvalidInput("item too large for the relay")
        other.share(files("devis.pdf"))
        assertEquals(ShareUiState.Failed, other.vm.state.value)
    }

    @Test
    fun `the quick path goes to my devices and never asks the contacts anything`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))

        assertTrue(h.vm.state.value is ShareUiState.Sent)
        assertEquals(listOf("item-1"), h.sendScheduler.scheduled)
        assertTrue(h.offerScheduler.scheduled.isEmpty())
        assertTrue(h.contacts.calls.isEmpty())
    }

    @Test
    fun `the confirmation of a hidden item has no recipient and cannot get one`() = runTest {
        val h = harness()
        h.share(ShareInput(text = "Hx7!pQ2-secret", markedSensitive = true))

        val confirm = h.vm.state.value as ShareUiState.Confirm
        assertNull("only the options sheet has a recipient", h.vm.rulesOf(confirm))
        h.vm.onRecipientChange(lea)
        assertEquals("nothing changes", confirm, h.vm.state.value)
        h.vm.confirm()
        assertTrue(h.vm.state.value is ShareUiState.Sent)
        assertTrue(h.offerScheduler.scheduled.isEmpty())
    }

    // --- the options sheet ---

    @Test
    fun `the options sheet starts on my devices`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        assertEquals(Recipient.MyDevices, (h.vm.state.value as ShareUiState.Options).recipient)
    }

    @Test
    fun `files chosen for a contact in the options sheet are staged for the offer job`() = runTest {
        val h = harness()
        h.share(files("devis.pdf", "plan.png"))
        h.options()
        h.vm.onRecipientChange(lea)
        h.vm.onExpiryChange(ExpiryChoice.Day1)

        h.vm.confirm()

        val sent = h.vm.state.value as ShareUiState.SentToContact
        assertEquals("draft-1", sent.submission.id)
        assertEquals(PEER_A, h.offerStaging.read("draft-1")!!.peer)
        assertEquals(86_400L, h.offerStaging.read("draft-1")!!.keepSecs)
        assertEquals(listOf("devis.pdf", "plan.png"), h.offerStaging.read("draft-1")!!.files.map { it.name })
        assertEquals("only the quick send of before was scheduled, and Options cancelled it", listOf("item-1"), h.sendScheduler.cancelled)
        assertTrue(h.contacts.calls.none { it.startsWith("sendOffer") })
    }

    @Test
    fun `a shared text or link goes to a contact with the files`() = runTest {
        for (text in listOf("a caption", "https://a.example/devis")) {
            val h = harness()
            h.share(ShareInput(text = text, streams = files("devis.pdf").streams))
            h.options()
            h.vm.onRecipientChange(lea)
            val rules = h.vm.rulesOf(h.vm.state.value)!!
            assertEquals(text, RecipientHint.Approval, rules.hint)
            assertTrue(text, rules.canSend)

            h.vm.confirm()

            assertTrue(text, h.vm.state.value is ShareUiState.SentToContact)
            val staged = h.offerStaging.read("draft-1")!!
            assertEquals(listOf("devis.pdf"), staged.files.map { it.name })
            if (text.startsWith("https://")) {
                assertEquals(text, staged.message.url)
                assertNull(staged.message.text)
            } else {
                assertEquals(text, staged.message.text)
                assertFalse(staged.message.markdown)
            }
        }
    }

    @Test
    fun `a shared text with no file goes to a contact too`() = runTest {
        val h = harness()
        h.share(ShareInput(text = "# Courses\n- pain\n- lait"))
        h.options()
        h.vm.onRecipientChange(lea)
        assertTrue(h.vm.rulesOf(h.vm.state.value)!!.canSend)

        h.vm.confirm()

        val staged = h.offerStaging.read("draft-1")!!
        assertTrue(staged.files.isEmpty())
        assertEquals("# Courses\n- pain\n- lait", staged.message.text)
        assertTrue("Markdown goes as Markdown", staged.message.markdown)
    }

    @Test
    fun `the subject of shared files goes to a contact as their title`() = runTest {
        val h = harness()
        h.share(ShareInput(subject = "Devis", streams = files("devis.pdf").streams))
        h.options()
        h.vm.onRecipientChange(lea)
        val rules = h.vm.rulesOf(h.vm.state.value)!!
        assertTrue(rules.canSend)
        assertEquals(RecipientHint.Approval, rules.hint)

        h.vm.confirm()

        assertTrue(h.vm.state.value is ShareUiState.SentToContact)
        val staged = h.offerStaging.read("draft-1")!!
        assertEquals(listOf("devis.pdf"), staged.files.map { it.name })
        assertEquals("Devis", staged.message.title)
    }

    @Test
    fun `a long text goes to a contact as it goes to my devices`() = runTest {
        val h = harness()
        h.share(ShareInput(text = "mot ".repeat(2_600), streams = files("devis.pdf").streams))
        h.options()
        h.vm.onRecipientChange(lea)
        val rules = h.vm.rulesOf(h.vm.state.value)!!
        assertEquals(RecipientHint.Approval, rules.hint)
        assertTrue(rules.canSend)

        h.vm.confirm()

        assertTrue(h.vm.state.value is ShareUiState.SentToContact)
        // Over the old 10 240 bytes of a contact: only the 1 MiB of an item counts, and the core checks it.
        assertTrue(h.offerStaging.read("draft-1")!!.message.text!!.length > 10_240)
    }

    @Test
    fun `some of the files left out before the sheet make the offer incomplete and it is not sent`() = runTest {
        val h = harness()
        val names = (1..StreamPolicy.MAX_STREAMS + 1).map { "f$it.pdf" }.toTypedArray()
        h.share(files(*names))
        // The person's own devices got the first 32, as always.
        assertTrue(h.vm.state.value is ShareUiState.Sent)
        h.options()
        val options = h.vm.state.value as ShareUiState.Options
        assertEquals(1, options.parsed.droppedStreams)
        h.vm.onRecipientChange(lea)
        val rules = h.vm.rulesOf(h.vm.state.value)!!
        assertEquals(RecipientHint.FilesIncomplete, rules.hint)
        assertFalse(rules.canSend)

        h.vm.confirm()

        assertTrue(h.offerStaging.dirs.isEmpty())
        assertTrue(h.vm.state.value is ShareUiState.Options)
    }

    // --- a file the sending app flagged ---

    @Test
    fun `a sensitive flag of the sending app stays locked into the options sheet, and a contact gets it hidden`() = runTest {
        val h = harness()
        h.share(ShareInput(streams = files("releve.pdf").streams, markedSensitive = true))
        assertTrue((h.vm.state.value as ShareUiState.Confirm).secretLocked)
        h.vm.confirm()
        assertTrue(h.vm.state.value is ShareUiState.Sent)

        h.options()

        val options = h.vm.state.value as ShareUiState.Options
        assertTrue(options.secretLocked)
        assertTrue(options.secret)
        h.vm.onSecretChange(false)
        assertTrue("the switch stays on", (h.vm.state.value as ShareUiState.Options).secret)
        h.vm.onRecipientChange(lea)
        assertEquals(RecipientHint.Approval, h.vm.rulesOf(h.vm.state.value)!!.hint)
        assertEquals(lea, h.vm.contactToConfirm(h.vm.state.value))

        h.vm.confirm()
        h.vm.confirm(confirmedPeer = "another")
        assertTrue("not confirmed for this contact: nothing", h.offerStaging.dirs.isEmpty())
        h.vm.confirm(confirmedPeer = PEER_A)
        assertTrue(h.offerStaging.read("draft-1")!!.secret)

        // Options again: the sheet comes back as it was, hidden and locked.
        h.vm.openOptions()
        val back = h.vm.state.value as ShareUiState.Options
        assertTrue(back.secret && back.secretLocked)
        assertEquals(lea, back.recipient)
    }

    @Test
    fun `content that only looks like a secret goes to a contact hidden, even if the switch was turned off`() = runTest {
        val h = harness()
        h.share(ShareInput(text = "Tr0ub4dor&3"))
        val confirm = h.vm.state.value as ShareUiState.Confirm
        assertFalse(confirm.secretLocked)
        // The person turns the switch off in the confirmation and sends.
        h.vm.onSecretChange(false)
        h.vm.confirm()
        h.options()

        val options = h.vm.state.value as ShareUiState.Options
        assertFalse(options.secret)
        assertTrue(options.parsed.looksSecret)
        assertFalse("my devices: the person decides", options.switchLocked)
        h.vm.onRecipientChange(lea)
        h.vm.onSecretChange(false)
        val forLea = h.vm.state.value as ShareUiState.Options
        assertTrue("the switch is on again and stays on", forLea.secret && forLea.switchLocked)
        h.vm.confirm()
        assertTrue(h.offerStaging.dirs.isEmpty())
        h.vm.confirm(confirmedPeer = PEER_A)
        assertTrue(h.offerStaging.read("draft-1")!!.secret)
    }

    @Test
    fun `hidden content for a contact whose Tomi cannot read it is not sent, hidden or not`() = runTest {
        val h = harness()
        h.contacts.contactsState.value = listOf(fakeContact(PEER_A, "Léa").copy(canSendHidden = false))
        h.share(files("cni.pdf"))
        h.options()
        h.vm.onSecretChange(true)
        h.vm.onRecipientChange(lea)
        h.vm.confirm(confirmedPeer = PEER_A)
        assertEquals(ShareUiState.ContactFailed(ContactFailure.HiddenNotSupported), h.vm.state.value)
        assertTrue(h.offerStaging.dirs.isEmpty())
        assertEquals("only the quick send of before", listOf("item-1"), h.sendScheduler.scheduled)
    }

    // --- a second tap ---

    @Test
    fun `two taps on Send make one send to a contact`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        h.vm.onRecipientChange(lea)
        val gate = CompletableDeferred<Unit>()
        h.offerStaging.stageGate = gate

        h.vm.confirm()
        assertTrue("the sheet disables its button", h.vm.busy.value)
        h.vm.confirm()
        gate.complete(Unit)

        assertEquals(1, h.offerStaging.stageCalls)
        assertEquals(1, h.offerScheduler.scheduled.size)
        assertFalse(h.vm.busy.value)
        assertTrue(h.vm.state.value is ShareUiState.SentToContact)
    }

    @Test
    fun `two taps on Send of the confirmation make one send to my devices`() = runTest {
        val h = harness()
        h.share(ShareInput(text = "Tr0ub4dor&3", markedSensitive = true))
        val gate = CompletableDeferred<Unit>()
        h.sendStaging.gate = gate

        h.vm.confirm()
        h.vm.confirm()
        gate.complete(Unit)

        assertEquals(1, h.sendStaging.calls)
        assertEquals(listOf("item-1"), h.sendScheduler.scheduled)
        assertFalse(h.vm.busy.value)
    }

    @Test
    fun `a send that fails frees the button again`() = runTest {
        val h = harness()
        h.share(files("big.iso", size = 26L * 1024 * 1024))
        h.options()
        h.vm.onRecipientChange(lea)
        h.vm.confirm()
        assertFalse(h.vm.busy.value)
    }

    @Test
    fun `under a contact the content can be hidden and After reading is not offered`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        h.vm.onRecipientChange(lea)

        h.vm.onSecretChange(true)
        h.vm.onExpiryChange(ExpiryChoice.AfterFirstRead)

        val options = h.vm.state.value as ShareUiState.Options
        assertTrue(options.secret)
        assertFalse("the person turned it on and can turn it off", options.switchLocked)
        assertEquals(ExpiryChoice.Never, options.expiry)
        assertEquals(lea, options.recipient)
        h.vm.onSecretChange(false)
        assertNull("nothing to confirm any more", h.vm.contactToConfirm(h.vm.state.value))
    }

    @Test
    fun `my devices in the options sheet sends as the quick path does`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        h.vm.confirm()
        assertTrue(h.vm.state.value is ShareUiState.Sent)
        assertTrue(h.offerScheduler.scheduled.isEmpty())
    }

    @Test
    fun `a contact removed meanwhile leaves the sheet on my devices and sends nothing`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        h.vm.onRecipientChange(lea)
        h.contacts.contactsState.value = emptyList()

        h.vm.confirm()

        assertEquals(Recipient.MyDevices, (h.vm.state.value as ShareUiState.Options).recipient)
        assertTrue(h.offerStaging.dirs.isEmpty())
    }

    @Test
    fun `a limit exceeded ends in a card with the reason and no name`() = runTest {
        val h = harness()
        h.share(files("big.iso", size = 26L * 1024 * 1024))
        h.options()
        h.vm.onRecipientChange(lea)

        h.vm.confirm()

        assertEquals(ShareUiState.ContactFailed(ContactFailure.TooLarge), h.vm.state.value)
    }

    // --- undo ---

    @Test
    fun `undo of a send to a contact before the deadline stops the job`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        h.vm.onRecipientChange(lea)
        h.vm.confirm()
        var done = false

        h.vm.undo { done = true }

        assertTrue(done)
        assertEquals(listOf("draft-1"), h.offerScheduler.cancelled)
        assertTrue(h.offerStaging.dirs.isEmpty())
    }

    @Test
    fun `undo after the deadline says the transfer left, and its card withdraws it`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        h.vm.onRecipientChange(lea)
        h.vm.confirm()
        h.elapsed[0] += SendCoordinator.UNDO_WINDOW_MS + 1
        var done = false

        h.vm.undo { done = true }

        assertFalse(done)
        assertEquals(ShareUiState.TooLateContact, h.vm.state.value)
        assertTrue(h.offerScheduler.cancelled.isEmpty())
    }

    @Test
    fun `options from the banner of a contact send bring the sheet back on that contact`() = runTest {
        val h = harness()
        h.share(files("devis.pdf"))
        h.options()
        h.vm.onRecipientChange(lea)
        h.vm.confirm()

        h.vm.openOptions()

        val options = h.vm.state.value as ShareUiState.Options
        assertEquals(lea, options.recipient)
        assertTrue(h.offerStaging.dirs.isEmpty())
    }
}
