package eu.shaffe.tomi.send

import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.PEER_A
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.OfferFile
import eu.shaffe.tomi.core.OfferMessage
import eu.shaffe.tomi.share.SharedStream
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.time.Duration

/**
 * The files offered to a contact: staged with a manifest, handed to the core by a background job once the undo window is over. Undo before the
 * deadline stops the job and wipes the staging; a failure is told without any name; nothing but the draft id and the deadline is a job's input.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class ContactOfferCoordinatorTest {

    private class Setup(
        val contacts: FakeContactsCore,
        val staging: MemoryOfferStaging,
        val scheduler: RecordingOfferScheduler,
        val outcomes: ContactSendOutcomes,
        val elapsed: LongArray,
        val coordinator: ContactOfferCoordinator,
    )

    private fun setup(): Setup {
        val contacts = FakeContactsCore().also { it.contactsState.value = listOf(fakeContact(PEER_A, "Léa")) }
        val staging = MemoryOfferStaging()
        val scheduler = RecordingOfferScheduler()
        val outcomes = ContactSendOutcomes()
        val elapsed = longArrayOf(10_000L)
        var n = 0
        val coordinator = ContactOfferCoordinator(contacts, scheduler, staging, outcomes, elapsedRealtimeMs = { elapsed[0] }, newId = { "draft-${++n}" }, ioDispatcher = Dispatchers.Unconfined)
        return Setup(contacts, staging, scheduler, outcomes, elapsed, coordinator)
    }

    /** An offer that is not hidden: what every test sends but the one about hidden content. */
    private suspend fun ContactOfferCoordinator.submit(
        peer: String,
        streams: List<SharedStream>,
        keepSecs: Long?,
        message: OfferMessage = OfferMessage.NONE,
    ) = submit(peer, streams, keepSecs, message = message, secret = false)

    private fun stream(name: String, size: Long? = 10) = SharedStream("content://x/$name", "application/pdf", name, size)

    // --- submit ---

    @Test
    fun `submit stages the files, writes the manifest and schedules the job on the shared deadline`() = runTest {
        val s = setup()
        val sent = s.coordinator.submit(PEER_A, listOf(stream("devis.pdf"), stream("plan.png")), keepSecs = 3_600)

        assertEquals("draft-1", sent.id)
        assertEquals(2, sent.fileCount)
        assertEquals(10_000L + SendCoordinator.UNDO_WINDOW_MS, sent.deadline.atElapsedMs)
        val (id, deadline) = s.scheduler.scheduled.single()
        assertEquals("draft-1", id)
        assertEquals(sent.deadline.atElapsedMs, deadline.atElapsedMs)

        val manifest = s.staging.read("draft-1")!!
        assertEquals(PEER_A, manifest.peer)
        assertEquals(3_600L, manifest.keepSecs)
        assertEquals(listOf("devis.pdf", "plan.png"), manifest.files.map { it.name })
        assertFalse(manifest.started)
        // Nothing went to the core yet: the undo window is not over.
        assertTrue(s.contacts.calls.none { it.startsWith("sendOffer") })
    }

    @Test
    fun `the job gets nothing but the draft id and the deadline`() {
        val input = OfferWorkInput("draft-1", UndoDeadline(13_000, 3_000))
        assertEquals(mapOf<String, Any>("draft_id" to "draft-1", "deadline_elapsed_ms" to 13_000L, "window_ms" to 3_000L), input.toMap())
        assertTrue(OfferWorkInput.KEYS.containsAll(input.toMap().keys))
        assertEquals(setOf("draft_id", "deadline_elapsed_ms", "window_ms"), OfferWorkInput.KEYS)
        // A name, a peer or a path has no key to travel under.
        val back = OfferWorkInput.fromMap(input.toMap())!!
        assertEquals("draft-1", back.draftId)
        assertEquals(13_000L, back.deadline!!.atElapsedMs)
        assertNull(OfferWorkInput.fromMap(emptyMap()))
        assertNull(OfferWorkInput.fromMap(mapOf("draft_id" to "x"))!!.deadline)
    }

    @Test
    fun `the scheduler fills the job input from that map and from nothing else`() {
        // WorkManager keeps the input of a job in a plain SQLite database. Reads the source (the tests run from the module directory).
        val source = java.io.File("src/main/java/eu/shaffe/tomi/send/ContactOfferWorker.kt")
        assertTrue("the test must run from the module directory (app/)", source.isFile)
        val text = source.readText()
        assertEquals("one input builder", 1, Regex("""Data\.Builder\(\)""").findAll(text).count())
        assertTrue(text.contains(".putAll(OfferWorkInput(draftId, deadline).toMap())"))
        assertFalse("nothing is put into the input by hand", Regex("""\.put(String|Long|Int|Boolean|Float|Double|StringArray|ByteArray)\(""").containsMatchIn(text))
        // The job reads the staging for everything else.
        assertTrue(text.contains("container.contactOffers.dispatch(input.draftId)"))
    }

    @Test
    fun `a limit exceeded is told before anything is copied`() = runTest {
        val s = setup()
        val tooMany = (1..33).map { stream("f$it") }
        assertEquals(ContactFailure.TooLarge, failureOf { s.coordinator.submit(PEER_A, tooMany, null) })
        val bigFile = listOf(stream("big.iso", size = 25L * 1024 * 1024 + 1))
        assertEquals(ContactFailure.TooLarge, failureOf { s.coordinator.submit(PEER_A, bigFile, null) })
        val together = (1..5).map { stream("p$it", size = 24L * 1024 * 1024) }
        assertEquals(ContactFailure.TooLarge, failureOf { s.coordinator.submit(PEER_A, together, null) })
        assertTrue("nothing was staged", s.staging.dirs.isEmpty())
        assertTrue(s.scheduler.scheduled.isEmpty())
    }

    @Test
    fun `a message alone is staged and handed to the core with its title, text and link`() = runTest {
        val s = setup()
        val message = OfferMessage(title = "Courses", text = "- pain\n- lait", markdown = true, url = "https://a.example")
        s.coordinator.submit(PEER_A, emptyList(), null, message = message)
        assertEquals(message, s.staging.read("draft-1")!!.message)
        assertEquals(OfferDispatch.Handed, s.coordinator.dispatch("draft-1"))
        assertEquals(message, s.contacts.sentMessages.single())
        assertTrue(s.contacts.sentFiles.single().isEmpty())
    }

    @Test
    fun `a hidden draft is handed to the core as hidden`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("code.pdf")), null, message = OfferMessage(text = "0000"), secret = true)
        assertEquals(OfferDispatch.Handed, s.coordinator.dispatch("draft-1"))
        assertTrue(s.contacts.outgoingState.value.single().hidden)
        assertTrue(s.staging.dirs.isEmpty())

        s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        assertEquals(OfferDispatch.Handed, s.coordinator.dispatch("draft-2"))
        assertEquals(listOf(true, false), s.contacts.sentSecrets)
        assertFalse(s.contacts.outgoingState.value.first().hidden)
    }

    @Test
    fun `a hidden draft for a contact who cannot read it is not sent at all, and nothing of it stays`() = runTest {
        val s = setup()
        s.contacts.contactsState.value = s.contacts.contactsState.value.map { it.copy(canSendHidden = false) }
        s.coordinator.submit(PEER_A, listOf(stream("code.pdf")), null, message = OfferMessage(text = "0000"), secret = true)
        assertEquals(OfferDispatch.Failed, s.coordinator.dispatch("draft-1"))
        assertEquals("told to the core as hidden, and never tried unhidden instead", listOf(true), s.contacts.sentSecrets)
        assertTrue(s.contacts.outgoingState.value.isEmpty())
        assertEquals(ContactFailure.HiddenNotSupported, s.outcomes.failures.replayCache.single())
        assertTrue(s.staging.dirs.isEmpty())
    }

    @Test
    fun `nothing at all is not an offer`() = runTest {
        val s = setup()
        assertEquals(ContactFailure.FileInvalid, failureOf { s.coordinator.submit(PEER_A, emptyList(), null) })
        assertTrue(s.staging.dirs.isEmpty())
    }

    @Test
    fun `a long message goes to a contact as it goes to my devices`() = runTest {
        val s = setup()
        // Far over the old limits of a contact (title 512, text 10 240, link 2 048 bytes): only the 1 MiB of an item, which the core checks.
        val long = OfferMessage(title = "é".repeat(1_000), text = "a".repeat(100_000), url = "https://a.example/" + "c".repeat(4_000))
        s.coordinator.submit(PEER_A, emptyList(), null, message = long)
        assertEquals(OfferDispatch.Handed, s.coordinator.dispatch("draft-1"))
        assertEquals(long, s.contacts.sentMessages.single())
    }

    @Test
    fun `the checks are hints, an undeclared size is not guessed`() {
        assertNull(ContactOfferCoordinator.precheck(listOf(stream("a.pdf", size = null))))
        assertNull(ContactOfferCoordinator.precheck((1..32).map { stream("f$it") }))
        assertNull(ContactOfferCoordinator.precheck(listOf(stream("a.pdf", size = 25L * 1024 * 1024))))
    }

    @Test
    fun `a file that could not be copied stops the offer, it is never sent without it`() = runTest {
        val s = setup()
        s.staging.skip = 1
        assertEquals(ContactFailure.TooLarge, failureOf { s.coordinator.submit(PEER_A, listOf(stream("a.pdf"), stream("b.pdf")), null) })
        assertTrue("what was copied is deleted", s.staging.dirs.isEmpty())
        assertTrue(s.scheduler.scheduled.isEmpty())
    }

    @Test
    fun `a manifest that cannot be written leaves nothing behind`() = runTest {
        val s = setup()
        s.staging.failWrites = true
        val failed = try {
            s.coordinator.submit(PEER_A, listOf(stream("a.pdf")), null)
            false
        } catch (_: IOException) {
            true
        }
        assertTrue(failed)
        assertTrue(s.staging.dirs.isEmpty())
        assertTrue(s.scheduler.scheduled.isEmpty())
    }

    private suspend fun failureOf(block: suspend () -> Unit): ContactFailure? = try {
        block()
        null
    } catch (e: ContactException) {
        e.reason
    }

    // --- undo ---

    @Test
    fun `undo before the deadline stops the job and wipes the staging`() = runTest {
        val s = setup()
        val sent = s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        assertNotNull(s.staging.read("draft-1"))
        s.elapsed[0] += 1_000

        assertEquals(CancelOutcome.Cancelled, s.coordinator.cancel(sent))

        assertEquals(listOf("draft-1"), s.scheduler.cancelled)
        assertNull(s.staging.read("draft-1"))
        assertTrue("not a file of it stays", s.staging.dirs.isEmpty())
        // And a job that runs anyway finds nothing, and tells nothing.
        assertEquals(OfferDispatch.Gone, s.coordinator.dispatch("draft-1"))
        assertTrue(s.contacts.calls.none { it.startsWith("sendOffer") })
    }

    @Test
    fun `undo after the deadline is too late and touches nothing`() = runTest {
        val s = setup()
        val sent = s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        s.elapsed[0] += SendCoordinator.UNDO_WINDOW_MS + 1

        assertEquals(CancelOutcome.TooLate, s.coordinator.cancel(sent))

        assertTrue(s.scheduler.cancelled.isEmpty())
        assertNotNull("the job still has its files", s.staging.read("draft-1"))
    }

    // --- the job ---

    @Test
    fun `the job hands the offer to the core and deletes the staging`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), keepSecs = 86_400)

        assertEquals(OfferDispatch.Handed, s.coordinator.dispatch("draft-1"))

        assertEquals(listOf(PEER_A), s.contacts.sentPeers)
        assertEquals(listOf<Duration?>(Duration.ofDays(1)), s.contacts.sentKeeps)
        assertEquals(listOf("devis.pdf"), s.contacts.sentFiles.single().map { it.name })
        assertTrue(s.staging.dirs.isEmpty())
        assertTrue("a success is not published", s.outcomes.failures.replayCache.isEmpty())
        // The core marks the contact as used itself: the job never does.
        assertTrue(s.contacts.calls.none { it.startsWith("touch") || it.startsWith("recent") })
    }

    @Test
    fun `no keep time is a null suggestion`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), keepSecs = null)
        s.coordinator.dispatch("draft-1")
        assertEquals(listOf<Duration?>(null), s.contacts.sentKeeps)
    }

    @Test
    fun `a failure is published without any name and the staging is deleted`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("devis-confidentiel.pdf")), null)
        s.contacts.nextFailure = ContactFailure.TooLarge

        assertEquals(OfferDispatch.Failed, s.coordinator.dispatch("draft-1"))

        val published = s.outcomes.failures.replayCache.single()
        assertEquals(ContactFailure.TooLarge, published)
        // Only the reason travels: it is an enum, there is no name, no path and no contact in it.
        assertFalse(published.toString().contains("Léa"))
        assertFalse(published.toString().contains("devis"))
        assertTrue(s.staging.dirs.isEmpty())
    }

    @Test
    fun `every refusal of the core reaches the feed as its reason`() = runTest {
        val reasons = listOf(
            ContactFailure.HiddenNotAllowed, ContactFailure.HiddenNotSupported, ContactFailure.FilesOnly, ContactFailure.TooLarge, ContactFailure.OfferLimit,
            ContactFailure.InboxFull, ContactFailure.NoConfirmedRecipient, ContactFailure.RecipientNotCapable, ContactFailure.NotAccepted,
        )
        for ((i, reason) in reasons.withIndex()) {
            val s = setup()
            s.coordinator.submit(PEER_A, listOf(stream("a$i.pdf")), null)
            s.contacts.nextFailure = reason
            assertEquals(OfferDispatch.Failed, s.coordinator.dispatch("draft-1"))
            assertEquals(reason, s.outcomes.failures.replayCache.single())
        }
    }

    @Test
    fun `a contact that is gone is told by its reason`() = runTest {
        val s = setup()
        // A manifest whose contact is unknown to the fake: the core answers "contact not found", and that reason is what the feed gets.
        s.staging.write("draft-9", OfferManifest("no-such-peer", null, listOf(OfferFile("/x", "a.pdf"))))
        assertEquals(OfferDispatch.Failed, s.coordinator.dispatch("draft-9"))
        assertEquals(ContactFailure.ContactNotFound, s.outcomes.failures.replayCache.single())
    }

    @Test
    fun `a failure stays for the feed until it has been shown`() = runTest {
        val outcomes = ContactSendOutcomes()
        outcomes.publish(ContactFailure.InboxFull)
        // Nobody was collecting: the next screen still gets it, once.
        assertEquals(listOf(ContactFailure.InboxFull), outcomes.failures.replayCache)
        outcomes.shown()
        assertTrue(outcomes.failures.replayCache.isEmpty())
    }

    @Test
    fun `a job that is stopped while the core has the offer runs to its end and leaves no clear copy`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        val gate = CompletableDeferred<Unit>()
        s.contacts.sendGate = gate

        val running = async { s.coordinator.dispatch("draft-1") }
        runCurrent()
        // WorkManager stops the job (a constraint, the process...): the call to the core and the deletion that follows are not interrupted.
        running.cancel()
        runCurrent()
        assertTrue("the core is still reading the files", s.staging.read("draft-1")!!.started)
        gate.complete(Unit)
        running.join()

        assertTrue("the staging is deleted all the same", s.staging.dirs.isEmpty())
        assertEquals(1, s.contacts.calls.count { it.startsWith("sendOffer") })
        // And the job that runs again finds nothing: no second offer.
        assertEquals(OfferDispatch.Gone, s.coordinator.dispatch("draft-1"))
        assertEquals("one call to the core, not two", 1, s.contacts.calls.count { it.startsWith("sendOffer") })
    }

    @Test
    fun `a draft whose marker is set and whose files are still there is never handed over again`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        // A process that died in the call leaves this: the manifest says started.
        s.staging.write("draft-1", s.staging.read("draft-1")!!.copy(started = true))

        assertEquals(OfferDispatch.AlreadyStarted, s.coordinator.dispatch("draft-1"))
        assertTrue(s.contacts.calls.none { it.startsWith("sendOffer") })
    }

    @Test
    fun `undo is too late once the job marked the offer as handed over, whatever the clock says`() = runTest {
        val s = setup()
        val sent = s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        // The job at the very edge of the deadline: the marker is set, and the clock still says the window is open.
        s.staging.write("draft-1", s.staging.read("draft-1")!!.copy(started = true))
        s.elapsed[0] += 1_000

        assertEquals(CancelOutcome.TooLate, s.coordinator.cancel(sent))

        assertTrue("the job is not stopped", s.scheduler.cancelled.isEmpty())
        assertNotNull("and its files stay", s.staging.read("draft-1"))
    }

    @Test
    fun `undo after the job handed the offer over and wiped its staging is too late, not cancelled`() = runTest {
        val s = setup()
        val sent = s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        s.elapsed[0] += 1_000

        assertEquals(OfferDispatch.Handed, s.coordinator.dispatch("draft-1"))

        assertEquals(CancelOutcome.TooLate, s.coordinator.cancel(sent))
        assertEquals(1, s.contacts.calls.count { it.startsWith("sendOffer") })
    }

    @Test
    fun `undo that wins the edge makes the job find nothing`() = runTest {
        val s = setup()
        val sent = s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        s.elapsed[0] += 2_999

        assertEquals(CancelOutcome.Cancelled, s.coordinator.cancel(sent))
        assertEquals(OfferDispatch.Gone, s.coordinator.dispatch("draft-1"))
        assertTrue(s.contacts.calls.none { it.startsWith("sendOffer") })
    }

    @Test
    fun `a file that cannot be read is not told as too large`() = runTest {
        val s = setup()
        s.staging.skip = 1
        s.staging.unreadable = 1
        assertEquals(ContactFailure.FileInvalid, failureOf { s.coordinator.submit(PEER_A, listOf(stream("a.pdf"), stream("b.pdf")), null) })
        assertTrue(s.staging.dirs.isEmpty())
    }

    @Test
    fun `nothing is sent when the marker cannot be written`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        s.staging.failWrites = true
        assertEquals(OfferDispatch.Failed, s.coordinator.dispatch("draft-1"))
        assertEquals(ContactFailure.Unexpected, s.outcomes.failures.replayCache.single())
        assertTrue(s.contacts.calls.none { it.startsWith("sendOffer") })
        assertTrue(s.staging.dirs.isEmpty())
    }

    @Test
    fun `a device that left its space sends nothing and keeps nothing`() = runTest {
        val s = setup()
        s.coordinator.submit(PEER_A, listOf(stream("devis.pdf")), null)
        s.coordinator.discard("draft-1")
        assertTrue(s.staging.dirs.isEmpty())
        assertEquals(OfferDispatch.Gone, s.coordinator.dispatch("draft-1"))
    }
}
