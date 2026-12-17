package eu.shaffe.tomi.ui.send

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.PEER_A
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.FakeTomiCore
import eu.shaffe.tomi.send.ContactOfferCoordinator
import eu.shaffe.tomi.send.ContactSendOutcomes
import eu.shaffe.tomi.send.MemoryOfferStaging
import eu.shaffe.tomi.send.RecordingOfferScheduler
import eu.shaffe.tomi.send.SendCoordinator
import eu.shaffe.tomi.send.SendScheduling
import eu.shaffe.tomi.send.StagedAttachments
import eu.shaffe.tomi.send.AttachmentStaging
import eu.shaffe.tomi.send.UndoDeadline
import eu.shaffe.tomi.share.ExpiryChoice
import eu.shaffe.tomi.share.OwnAuthorityCheck
import eu.shaffe.tomi.share.SharedStream
import eu.shaffe.tomi.ui.contacts.ContactMessages
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * The recipient of the compose screen: the person's own devices until they choose a contact, never restored; hidden content goes to a contact only
 * once confirmed; a send to a contact goes through the offer coordinator, a send to the devices is exactly what it was.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class SendViewModelRecipientTest {
    private val peerB = "99999999-2222-4333-8444-555555555555"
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
        override fun schedule(itemId: String, deadline: UndoDeadline) {
            scheduled += itemId
        }

        override fun ensureScheduled(itemId: String) = Unit
        override fun cancel(itemId: String) = Unit
    }

    private object NoFiles : AttachmentStaging {
        override suspend fun stage(draftId: String, streams: List<SharedStream>) = StagedAttachments(emptyList(), 0)
        override fun cleanup(draftId: String) = Unit
    }

    private class Harness(
        val vm: SendViewModel,
        val contacts: FakeContactsCore,
        val core: FakeTomiCore,
        val sendScheduler: RecordingSendScheduler,
        val offerScheduler: RecordingOfferScheduler,
        val offerStaging: MemoryOfferStaging,
    )

    private fun TestScope.harness(
        vararg list: Contact,
        available: Boolean = true,
        own: OwnAuthorityCheck = OwnAuthorityCheck { false },
    ): Harness {
        val fake = FakeContactsCore(initiallyAvailable = available).also { it.contactsState.value = list.toList() }
        val core = FakeTomiCore(backgroundScope, contacts = fake, startPaired = true)
        val sendScheduler = RecordingSendScheduler()
        val elapsed = { 10_000L }
        val sendCoordinator = SendCoordinator(core, sendScheduler, NoFiles, elapsedRealtimeMs = elapsed, newId = { "item-1" })
        val offerScheduler = RecordingOfferScheduler()
        val offerStaging = MemoryOfferStaging()
        val offers = ContactOfferCoordinator(
            fake, offerScheduler, offerStaging, ContactSendOutcomes(),
            elapsedRealtimeMs = elapsed, newId = { "draft-1" }, ioDispatcher = Dispatchers.Unconfined,
        )
        val vm = SendViewModel(core, own, sendCoordinator, offers)
        return Harness(vm, fake, core, sendScheduler, offerScheduler, offerStaging)
    }

    private fun stream(name: String = "devis.pdf", size: Long? = 10) = SharedStream("content://x/$name", "application/pdf", name, size)

    // --- the default ---

    @Test
    fun `a draft starts on my devices and the section lists the contacts`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        assertEquals(Recipient.MyDevices, h.vm.recipient)
        assertEquals(listOf("Léa"), h.vm.contactChoices.first { it.isNotEmpty() }.map { it.petname })
    }

    @Test
    fun `a new view model starts on my devices again, whatever the last one chose`() = runTest {
        val first = harness(fakeContact(PEER_A, "Léa"))
        first.vm.onRecipientChange(lea)
        assertEquals(lea, first.vm.recipient)
        // Nothing carries the choice over: not a preference, not the contact's "recent".
        val second = harness(fakeContact(PEER_A, "Léa").copy(lastUsed = java.time.Instant.now()))
        assertEquals(Recipient.MyDevices, second.vm.recipient)
    }

    @Test
    fun `a link that fills an empty draft starts it on my devices, one that is added to a draft in progress changes nothing`() = runTest {
        val link = eu.shaffe.tomi.deeplink.DeepLink.Send(title = null, url = "https://a.example", text = null, droppedParameters = false)
        val empty = harness(fakeContact(PEER_A, "Léa"))
        empty.vm.onRecipientChange(lea)
        empty.vm.prefill(link)
        assertEquals("a link never fills text under a contact", Recipient.MyDevices, empty.vm.recipient)
        assertEquals("https://a.example", empty.vm.text)

        val inProgress = harness(fakeContact(PEER_A, "Léa"))
        inProgress.vm.onAttach(listOf(stream()))
        inProgress.vm.onRecipientChange(lea)
        inProgress.vm.prefill(link)
        assertEquals("the draft in progress is kept as it is", lea, inProgress.vm.recipient)
        assertEquals(1, inProgress.vm.attachments.size)
    }

    // --- what a contact allows ---

    @Test
    fun `hidden content goes to a contact only once it was confirmed for that contact`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"), fakeContact(peerB, "Marc"))
        h.vm.onTextChange("mot de passe")
        h.vm.onAttach(listOf(stream("cni.pdf")))
        h.vm.onSecretChange(true)
        h.vm.onRecipientChange(lea)
        assertEquals(lea, h.vm.contactToConfirm)
        assertTrue(h.vm.canSend)

        h.vm.send()
        h.vm.send(confirmedPeer = peerB)
        assertTrue("not confirmed, or for another contact: nothing", h.offerStaging.dirs.isEmpty())
        assertFalse(h.vm.leaveAfterSend)

        h.vm.send(confirmedPeer = PEER_A)
        val manifest = h.offerStaging.read("draft-1")!!
        assertTrue("told to the core as hidden", manifest.secret)
        assertEquals("mot de passe", manifest.message.text)
        assertEquals(listOf("cni.pdf"), manifest.files.map { it.name })
        // Undo gives the hidden draft back as it was, the next send asks again.
        h.vm.undo()
        assertTrue(h.vm.secret)
        assertEquals(lea, h.vm.contactToConfirm)
    }

    @Test
    fun `nothing is asked for content that is not hidden, nor for my devices`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onTextChange("bonjour")
        h.vm.onRecipientChange(lea)
        assertNull(h.vm.contactToConfirm)
        h.vm.onRecipientChange(Recipient.MyDevices)
        h.vm.onSecretChange(true)
        assertNull(h.vm.contactToConfirm)
    }

    @Test
    fun `a sensitive paste under a contact hides the content and keeps the contact, who has to be confirmed`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onRecipientChange(lea)
        h.vm.onPasted("hunter2", null, sensitive = true)
        assertTrue(h.vm.secret && h.vm.secretLocked)
        assertEquals(lea, h.vm.recipient)
        h.vm.send()
        assertTrue(h.offerStaging.dirs.isEmpty())
    }

    @Test
    fun `hidden content for a contact whose Tomi cannot read it is not sent, hidden or not`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa").copy(canSendHidden = false))
        h.vm.onTextChange("mot de passe")
        h.vm.onSecretChange(true)
        h.vm.onRecipientChange(lea)

        h.vm.send(confirmedPeer = PEER_A)

        assertEquals(ContactMessages.of(ContactFailure.HiddenNotSupported), h.vm.notice)
        assertTrue(h.offerStaging.dirs.isEmpty())
        assertTrue(h.sendScheduler.scheduled.isEmpty())
        assertEquals("the draft stays as it is", "mot de passe", h.vm.text)
        assertEquals(lea, h.vm.recipient)
        assertTrue(h.vm.secret)
        // Once the list is there, the section says it before the person tries.
        h.vm.contactChoices.first { it.isNotEmpty() }
        assertEquals(RecipientHint.HiddenNotSupported, h.vm.recipientRules.hint)
        assertFalse(h.vm.canSend)
    }

    // --- "Send" on a contact's sheet ---

    @Test
    fun `Send on a contact's sheet chooses the contact and keeps the draft in progress`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onTitleChange("Devis")
        h.vm.onTextChange("Voici le devis.")
        h.vm.onAttach(listOf(stream()))
        h.vm.onExpiryChange(ExpiryChoice.Day7)

        h.vm.chooseContact(lea)

        assertEquals(lea, h.vm.recipient)
        assertEquals("Devis", h.vm.title)
        assertEquals("Voici le devis.", h.vm.text)
        assertEquals(1, h.vm.attachments.size)
        assertEquals("a choice a contact can have is kept", ExpiryChoice.Day7, h.vm.expiry)
        assertEquals(RecipientHint.Approval, h.vm.recipientRules.hint)
        assertTrue(h.vm.canSend)
        assertNull("nothing to tell", h.vm.notice)
    }

    @Test
    fun `Send on a contact's sheet with an empty draft opens it for that contact, with nothing to send yet`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.chooseContact(lea)
        assertEquals(lea, h.vm.recipient)
        assertFalse(h.vm.canSend)
    }

    @Test
    fun `Send on a contact's sheet keeps a hidden draft hidden`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onTextChange("mot de passe")
        h.vm.onSecretChange(true)

        h.vm.chooseContact(lea)

        assertEquals(lea, h.vm.recipient)
        assertTrue(h.vm.secret)
        assertEquals("mot de passe", h.vm.text)
        assertEquals(lea, h.vm.contactToConfirm)
    }

    @Test
    fun `a title, a text and a link go to a contact with the files`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream()))
        h.vm.onRecipientChange(lea)
        h.vm.onTitleChange("Devis")
        h.vm.onTextChange("Voici le devis.\nÀ signer.")
        assertTrue(h.vm.canSend)
        assertEquals(RecipientHint.Approval, h.vm.recipientRules.hint)

        h.vm.send()

        val manifest = h.offerStaging.read("draft-1")!!
        assertEquals("Devis", manifest.message.title)
        assertEquals("Voici le devis.\nÀ signer.", manifest.message.text)
        assertFalse(manifest.message.markdown)
        assertEquals(listOf("devis.pdf"), manifest.files.map { it.name })
    }

    @Test
    fun `a message with no file goes to a contact, a link as a link and Markdown as Markdown`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onRecipientChange(lea)
        assertFalse("nothing to send yet", h.vm.canSend)
        h.vm.onTextChange("https://a.example/devis")
        assertTrue(h.vm.canSend)

        h.vm.send()

        val link = h.offerStaging.read("draft-1")!!
        assertEquals("https://a.example/devis", link.message.url)
        assertTrue(link.files.isEmpty())

        val md = harness(fakeContact(PEER_A, "Léa"))
        md.vm.onRecipientChange(lea)
        md.vm.onTextChange("# Courses\n- pain\n- lait")
        md.vm.send()
        val manifest = md.offerStaging.read("draft-1")!!
        assertEquals("# Courses\n- pain\n- lait", manifest.message.text)
        assertTrue(manifest.message.markdown)
    }

    @Test
    fun `a long text goes to a contact as it goes to my devices`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onRecipientChange(lea)
        // Over the old 10 240 bytes of a contact: only the 1 MiB of an item counts, and the core checks it.
        h.vm.onTextChange("é".repeat(5_121))
        assertTrue(h.vm.canSend)
        assertEquals(RecipientHint.Approval, h.vm.recipientRules.hint)
        h.vm.send()
        assertEquals("é".repeat(5_121), h.offerStaging.read("draft-1")!!.message.text)
    }

    @Test
    fun `the expiry of a contact never is After reading`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream()))
        h.vm.onRecipientChange(lea)
        h.vm.onExpiryChange(ExpiryChoice.AfterFirstRead)
        assertEquals(ExpiryChoice.Never, h.vm.expiry)
        h.vm.onExpiryChange(ExpiryChoice.Day7)
        assertEquals(ExpiryChoice.Day7, h.vm.expiry)
    }

    // --- sending ---

    @Test
    fun `a send to a contact goes through the offer coordinator and not the outbox of the devices`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream("devis.pdf"), stream("plan.png")))
        h.vm.onRecipientChange(lea)
        h.vm.onExpiryChange(ExpiryChoice.Day7)

        h.vm.send()

        assertEquals("draft-1", h.offerScheduler.scheduled.single().first)
        val manifest = h.offerStaging.read("draft-1")!!
        assertEquals(PEER_A, manifest.peer)
        assertEquals(7 * 86_400L, manifest.keepSecs)
        assertEquals(listOf("devis.pdf", "plan.png"), manifest.files.map { it.name })
        assertTrue("the items of the devices are untouched", h.sendScheduler.scheduled.isEmpty())
        assertNull(h.core.getItem("item-1"))
        // The screen hands over to the feed with the banner, and the draft is a new one on my devices.
        assertTrue(h.vm.leaveAfterSend)
        assertNotNull(h.vm.submission)
        assertTrue(h.vm.attachments.isEmpty())
        assertEquals(Recipient.MyDevices, h.vm.recipient)
        assertEquals(ExpiryChoice.Never, h.vm.expiry)
        // The core was not called yet: the undo window is not over.
        assertTrue(h.contacts.calls.none { it.startsWith("sendOffer") })
    }

    @Test
    fun `a send to my devices is what it always was`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onTextChange("bonjour")

        h.vm.send()

        assertEquals(listOf("item-1"), h.sendScheduler.scheduled)
        assertNotNull(h.core.getItem("item-1"))
        assertTrue(h.offerScheduler.scheduled.isEmpty())
        assertTrue(h.offerStaging.dirs.isEmpty())
        assertTrue(h.contacts.calls.isEmpty())
        assertTrue(h.vm.leaveAfterSend)
    }

    @Test
    fun `undo of a send to a contact stops the job, wipes the staging and gives the draft back with its recipient`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream("devis.pdf")))
        h.vm.onRecipientChange(lea)
        h.vm.send()

        h.vm.undo()

        assertEquals(listOf("draft-1"), h.offerScheduler.cancelled)
        assertTrue(h.offerStaging.dirs.isEmpty())
        assertEquals(listOf("devis.pdf"), h.vm.attachments.map { it.name })
        assertEquals(lea, h.vm.recipient)
        assertNull(h.vm.submission)
    }

    @Test
    fun `undo after a send to my devices that follows a send to a contact is about that item and leaves the offer alone`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream("devis.pdf")))
        h.vm.onRecipientChange(lea)
        h.vm.send()
        // Within the window of the offer, another draft goes to the person's own devices: the banner is that item's now.
        h.vm.onTextChange("bonjour")
        h.vm.send()
        assertNotNull(h.core.getItem("item-1"))

        h.vm.undo()

        assertTrue("the undo of another send does not cancel the offer", h.offerScheduler.cancelled.isEmpty())
        assertNotNull("the offer still waits for its job", h.offerStaging.read("draft-1"))
        assertNull("it is the item that was undone", h.core.getItem("item-1"))
        assertEquals("bonjour", h.vm.text)
        assertNull(h.vm.submission)
    }

    @Test
    fun `a contact removed or suspended meanwhile is never sent to and nothing goes to my devices instead`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream()))
        h.vm.onRecipientChange(lea)
        h.contacts.contactsState.value = listOf(fakeContact(PEER_A, "Léa", state = ContactLinkState.Suspended))

        h.vm.send()

        assertEquals(R.string.notice_recipient_gone, h.vm.notice)
        assertEquals(Recipient.MyDevices, h.vm.recipient)
        assertTrue(h.offerStaging.dirs.isEmpty())
        assertTrue(h.sendScheduler.scheduled.isEmpty())
        assertEquals("the draft stays as it is", 1, h.vm.attachments.size)
        assertFalse(h.vm.leaveAfterSend)
    }

    @Test
    fun `contacts that are not offered anymore leave nothing to send to`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream()))
        h.vm.onRecipientChange(lea)
        h.contacts.setAvailable(false)

        h.vm.send()

        assertEquals(R.string.notice_recipient_gone, h.vm.notice)
        assertTrue(h.offerStaging.dirs.isEmpty())
    }

    @Test
    fun `a file of Tomi itself or a scheme that is not a shared file is never offered, and nothing goes out partly`() = runTest {
        val own = OwnAuthorityCheck { it == "eu.shaffe.tomi.fileprovider" }
        val h = harness(fakeContact(PEER_A, "Léa"), own = own)
        h.vm.onAttach(
            listOf(
                stream("ok.pdf"),
                SharedStream("content://eu.shaffe.tomi.fileprovider/cache/secret.bin", "application/octet-stream", "secret.bin", 5),
            ),
        )
        h.vm.onRecipientChange(lea)

        h.vm.send()

        assertEquals(ContactMessages.of(ContactFailure.FileInvalid), h.vm.notice)
        assertTrue("not even the other file", h.offerStaging.dirs.isEmpty())
        assertEquals(2, h.vm.attachments.size)
        // The person removes the offending file and sends: the flag of a send in progress was released.
        h.vm.onRemoveAttachment(1)
        h.vm.send()
        assertTrue(h.vm.leaveAfterSend)
        assertEquals(listOf("ok.pdf"), h.offerStaging.read("draft-1")!!.files.map { it.name })

        val other = harness(fakeContact(PEER_A, "Léa"))
        other.vm.onAttach(listOf(SharedStream("file:///data/data/eu.shaffe.tomi/files/x", null, "x", 1)))
        other.vm.onRecipientChange(lea)
        other.vm.send()
        assertEquals(ContactMessages.of(ContactFailure.FileInvalid), other.vm.notice)
        assertTrue(other.offerStaging.dirs.isEmpty())
    }

    @Test
    fun `a limit exceeded is a message and the draft is kept`() = runTest {
        val h = harness(fakeContact(PEER_A, "Léa"))
        h.vm.onAttach(listOf(stream("big.iso", size = 26L * 1024 * 1024)))
        h.vm.onRecipientChange(lea)

        h.vm.send()

        assertEquals(ContactMessages.of(ContactFailure.TooLarge), h.vm.notice)
        assertEquals(1, h.vm.attachments.size)
        assertTrue(h.offerStaging.dirs.isEmpty())
        assertFalse(h.vm.leaveAfterSend)
        // Sending again is possible: the flag of a send in progress is released.
        h.vm.onRemoveAttachment(0)
        h.vm.onAttach(listOf(stream("small.pdf")))
        h.vm.send()
        assertTrue(h.vm.leaveAfterSend)
    }
}
