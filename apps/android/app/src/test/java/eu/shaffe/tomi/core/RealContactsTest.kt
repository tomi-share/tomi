package eu.shaffe.tomi.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import uniffi.tomi_core.FfiContactExchange
import uniffi.tomi_core.FfiInboxReport
import uniffi.tomi_core.TomiException
import uniffi.tomi_core.VerificationLevelKind
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * The contacts of the real core, on the JVM, against stand-ins of the UniFFI objects (NativeFakes.kt): what the adapter asks of the core,
 * on which thread, how it reports what comes back, and that a cancelled coroutine never leaves an exchange open at the relay.
 */
class RealContactsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val changes = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    private val notified = AtomicInteger()

    @After
    fun tearDown() {
        scope.cancel()
    }

    private fun contacts(
        native: NativeFake,
        retry: List<Long> = listOf(0L, 0L),
        makeThumbnail: (String, ByteArray) -> DraftThumbnail? = { _, _ -> null },
    ) = RealContacts(
        native,
        BlockingBridge(scope, Dispatchers.IO),
        changes,
        notify = { notified.incrementAndGet() },
        retryDelaysMs = retry,
        makeThumbnail = makeThumbnail,
    )

    private suspend fun reasonOf(block: suspend () -> Unit): ContactFailure {
        try {
            block()
        } catch (e: ContactException) {
            return e.reason
        }
        fail("a ContactException was expected")
        throw AssertionError()
    }

    // --- Availability and the lists ------------------------------------------------------------------------------------------

    @Test
    fun contactsAreUnavailableUntilTheCoreSaysSoAndNothingIsReadMeanwhile() = runBlocking {
        val native = NativeFake()
        val c = contacts(native)
        assertFalse(c.available.value)
        assertEquals(emptyList<Contact>(), c.contacts.first())
        assertEquals(emptyList<ContactRequest>(), c.requests.first())
        assertEquals(emptyList<OutgoingOffer>(), c.outgoingOffers.first())
        assertTrue("no list is read while the relay does not offer contacts: ${native.calls}", native.calls.isEmpty())
    }

    @Test
    fun theListsAreReadAndMappedOnceTheRelayOffersContacts() = runBlocking {
        val native = NativeFake().apply {
            contactsAvailableNow = true
            listContactsImpl = { listOf(ffiContact(petname = "Léa")) }
            listRequestsImpl = { listOf(ffiRequest()) }
            listOutgoingOffersImpl = { listOf(ffiOutgoingOffer()) }
        }
        val c = contacts(native)
        assertEquals(listOf("Léa"), c.contacts.first().map { it.petname })
        assertTrue(c.available.value)
        assertEquals(listOf("offer-1"), c.requests.first().map { it.offerId })
        assertEquals(listOf("offer-2"), c.outgoingOffers.first().map { it.offerId })
        assertTrue("the offers of every contact are asked for", native.calls.contains("listOutgoingOffers:null"))
    }

    @Test
    fun aRelayThatStopsOfferingContactsEmptiesTheLists() = runBlocking {
        val native = NativeFake().apply {
            contactsAvailableNow = true
            listContactsImpl = { listOf(ffiContact()) }
        }
        val c = contacts(native)
        assertEquals(1, c.contacts.first().size)
        native.contactsAvailableNow = false
        assertEquals(emptyList<Contact>(), c.contacts.first())
        assertFalse(c.available.value)
    }

    @Test
    fun aFailedReadKeepsTheLastList() = runBlocking {
        val native = NativeFake().apply {
            contactsAvailableNow = true
            listContactsImpl = { listOf(ffiContact(petname = "Léa")) }
            listRequestsImpl = { listOf(ffiRequest()) }
            listOutgoingOffersImpl = { listOf(ffiOutgoingOffer()) }
        }
        val c = contacts(native)
        val before = c.contacts.first()
        assertEquals(1, c.requests.first().size)
        assertEquals(1, c.outgoingOffers.first().size)

        native.listContactsImpl = { throw TomiException.Storage("disk") }
        native.listRequestsImpl = { throw TomiException.Network("down") }
        native.listOutgoingOffersImpl = { throw IllegalStateException("object has already been destroyed") }
        assertEquals("a failed read is not an empty list", before, c.contacts.first())
        assertEquals(1, c.requests.first().size)
        assertEquals(1, c.outgoingOffers.first().size)

        native.listContactsImpl = { emptyList() }
        assertEquals("a successful empty read is an empty list", emptyList<Contact>(), c.contacts.first())
    }

    @Test
    fun aChangeOfTheCoreReReadsTheList() = runBlocking {
        val reads = AtomicInteger()
        val native = NativeFake().apply {
            contactsAvailableNow = true
            listContactsImpl = { listOf(ffiContact(petname = "n${reads.incrementAndGet()}")) }
        }
        val seen = CopyOnWriteArrayList<String>()
        val got = CountDownLatch(2)
        val job = scope.launch {
            contacts(native).contacts.collect { list ->
                seen += list.single().petname
                got.countDown()
            }
        }
        // The collector reads at once, then again at each change.
        while (seen.isEmpty()) kotlinx.coroutines.delay(5)
        while (got.count > 0) {
            changes.tryEmit(Unit)
            kotlinx.coroutines.delay(20)
        }
        job.cancel()
        assertTrue(seen.size >= 2)
        assertNotEquals(seen.first(), seen.last())
    }

    // --- Threads and what runs to its end ------------------------------------------------------------------------------------

    @Test
    fun everyBlockingCallRunsOffTheCallersThread() = runBlocking {
        val caller = Thread.currentThread()
        val threads = CopyOnWriteArrayList<Thread>()
        fun here() = threads.add(Thread.currentThread())
        val native = NativeFake().apply {
            contactImpl = { here(); ffiContact() }
            recentContactsImpl = { here(); emptyList() }
            renameContactImpl = { _, _ -> here(); ffiContact() }
            setFavouriteImpl = { _, _ -> here(); ffiContact() }
            refreshContactsImpl = { here() }
            refreshContactDevicesImpl = { here(); ffiContact() }
            removeContactImpl = { here() }
            blockContactImpl = { here() }
            unblockContactImpl = { here() }
            sendOfferImpl = { _, _ -> here(); "offer" }
            sendItemToContactImpl = { _, _ -> here(); "offer" }
            withdrawOfferImpl = { here() }
            dismissOutgoingOfferImpl = { here() }
            syncInboxImpl = { here(); FfiInboxReport(0u, 0u, 0u, 0u, false, 0u) }
            acceptOfferImpl = { _, _ -> here(); "item" }
            refuseOfferImpl = { here() }
            dismissRequestImpl = { here() }
            presentedNameImpl = { here(); "Alex" }
            setPresentedNameImpl = { here() }
            startContactInviteImpl = { here(); ContactExchangeFake() }
            joinContactImpl = { _, _ -> here(); ContactExchangeFake() }
        }
        val c = contacts(native)
        c.contact(PEER)
        c.recent(3)
        c.rename(PEER, "x")
        c.setFavourite(PEER, true)
        c.refreshAll()
        c.refreshDevices(PEER)
        c.remove(PEER)
        c.block(PEER)
        c.unblock(PEER)
        c.sendOffer(PEER, listOf(OfferFile("/p/a", "a")), secret = false)
        c.sendItem(PEER, "item", hidden = false)
        c.withdraw("offer")
        c.dismissOffer("offer")
        c.syncInbox()
        c.accept("offer", keep = false)
        c.refuse("offer")
        c.dismiss("offer")
        c.presentedName()
        c.setPresentedName("Alex")
        c.startInvite(VerificationLevel.InPerson)
        c.join(SensitiveText("4821-crayon-renard"), VerificationLevel.Remote)
        assertEquals(21, threads.size)
        assertTrue("a call ran on the caller's thread", threads.none { it === caller })
    }

    @Test
    fun theCallsMapOntoTheMethodsOfTheCoreWithTheirArguments() = runBlocking {
        val drafts = CopyOnWriteArrayList<uniffi.tomi_core.FfiOfferDraft>()
        val native = NativeFake().apply {
            sendOfferImpl = { _, d -> drafts += d; "offer-9" }
            recentContactsImpl = { emptyList() }
            acceptOfferImpl = { _, _ -> "item-9" }
            sendItemToContactImpl = { _, _ -> "offer-10" }
            sendHiddenOfferImpl = { _, d -> drafts += d; "offer-11" }
            sendHiddenItemToContactImpl = { _, _ -> "offer-12" }
        }
        val c = contacts(native)
        assertEquals("offer-9", c.sendOffer(PEER, listOf(OfferFile("/p/a", "a.pdf"), OfferFile("/p/b", "b.png")), Duration.ofHours(2), secret = false))
        assertEquals("hidden content has its own call", "offer-11", c.sendOffer(PEER, listOf(OfferFile("/p/a", "a.pdf")), secret = true))
        assertEquals("item-9", c.accept("o", keep = true))
        assertEquals("offer-10", c.sendItem(PEER, "i", hidden = false))
        assertEquals("offer-12", c.sendItem(PEER, "h", hidden = true))
        c.recent(-4)

        val first = drafts[0]
        assertEquals(listOf("a.pdf", "b.png"), first.files.map { it.name })
        assertEquals(listOf("/p/a", "/p/b"), first.files.map { it.path })
        assertEquals(7_200uL, first.keepSecs)
        assertNull("no keep time is no suggestion", drafts[1].keepSecs)
        assertEquals("the core is told what is hidden", listOf(false, true), drafts.map { it.secret })
        assertNull("files alone carry no message", first.title ?: first.text ?: first.url)
        assertFalse(first.markdown)
        assertTrue("an offer is accepted with thumbnails", native.calls.contains("acceptOfferWithThumbnails:o:true"))
        assertFalse(native.calls.contains("acceptOffer:o:true"))
        assertTrue(native.calls.contains("sendItemToContact:$PEER:i"))
        assertTrue(native.calls.contains("sendHiddenItemToContact:$PEER:h"))
        assertFalse("a hidden item never goes by the other call", native.calls.contains("sendItemToContact:$PEER:h"))
        assertTrue("a negative limit is none, not a huge number", native.calls.contains("recentContacts:0"))
    }

    @Test
    fun aMessageGoesToTheCoreWithItsTitleTextAndLinkAndEmptyFieldsAsNone() = runBlocking {
        val drafts = CopyOnWriteArrayList<uniffi.tomi_core.FfiOfferDraft>()
        val native = NativeFake().apply { sendOfferImpl = { _, d -> drafts += d; "offer" } }
        val c = contacts(native)
        c.sendOffer(PEER, emptyList(), message = OfferMessage(title = "Courses", text = "- pain", markdown = true, url = "https://a.example"), secret = false)
        c.sendOffer(PEER, emptyList(), message = OfferMessage(title = "", text = "", markdown = true, url = ""), secret = false)
        val full = drafts[0]
        assertTrue(full.files.isEmpty())
        assertEquals("Courses", full.title)
        assertEquals("- pain", full.text)
        assertTrue(full.markdown)
        assertEquals("https://a.example", full.url)
        val empty = drafts[1]
        assertNull(empty.title)
        assertNull(empty.text)
        assertNull(empty.url)
        assertFalse("Markdown with no text is no Markdown", empty.markdown)
    }

    @Test
    fun theThumbnailerOfAnAcceptanceHandsTheThumbnailBackAndAFailureIsNone() = runBlocking {
        val seen = CopyOnWriteArrayList<String>()
        val native = NativeFake().apply { acceptOfferImpl = { _, _ -> "item" } }
        val c = contacts(native, makeThumbnail = { mime, data ->
            seen += mime + ":" + data.size
            when (mime) {
                "image/png" -> DraftThumbnail(byteArrayOf(1, 2, 3), "image/jpeg")
                "image/gif" -> throw IllegalStateException("cannot decode")
                else -> null
            }
        })
        c.accept("o", keep = false)
        val thumbnailer = native.lastThumbnailer!!
        val made = thumbnailer.thumbnail("image/png", ByteArray(10))!!
        assertEquals("image/jpeg", made.mime)
        assertEquals(listOf<Byte>(1, 2, 3), made.data.toList())
        assertNull("a failure of the maker is no thumbnail", thumbnailer.thumbnail("image/gif", ByteArray(4)))
        assertNull(thumbnailer.thumbnail("application/pdf", ByteArray(4)))
        assertEquals(listOf("image/png:10", "image/gif:4", "application/pdf:4"), seen)
    }

    @Test
    fun clearingASentOfferCallsTheCoreAndTellsTheCollectorsAndNothingElse() = runBlocking {
        val native = NativeFake().apply { dismissOutgoingOfferImpl = { } }
        val c = contacts(native)
        c.dismissOffer("offer-3")
        assertEquals(listOf("dismissOutgoingOffer:offer-3"), native.calls.filter { it.startsWith("dismiss") })
        assertEquals("the list of sent offers is read again", 1, notified.get())
        // Not the call that forgets a request: it is another table of the core.
        assertTrue(native.calls.none { it.startsWith("dismissRequest") })
        native.dismissOutgoingOfferImpl = { throw pairingError("offer_not_finished") }
        assertEquals(ContactFailure.NotFinished, reasonOf { c.dismissOffer("offer-4") })
        native.dismissOutgoingOfferImpl = { throw pairingError("offer_not_found") }
        assertEquals(ContactFailure.OfferNotFound, reasonOf { c.dismissOffer("offer-5") })
        assertEquals("a refused write is still announced, like the others", 3, notified.get())
    }

    @Test
    fun theCollectorsAreToldAfterAWriteWhateverItsOutcome() = runBlocking {
        val native = NativeFake().apply {
            removeContactImpl = { }
            sendOfferImpl = { _, _ -> throw TomiException.Network("down") }
        }
        val c = contacts(native)
        c.remove(PEER)
        assertEquals(1, notified.get())
        assertEquals(ContactFailure.Network, reasonOf { c.sendOffer(PEER, listOf(OfferFile("/p/a", "a")), secret = false) })
        assertEquals("a failed upload may have left its offer behind", 2, notified.get())
    }

    // --- Errors --------------------------------------------------------------------------------------------------------------

    @Test
    fun theFailuresOfTheCoreAreContactExceptions() = runBlocking {
        val native = NativeFake().apply {
            contactImpl = { throw pairingError("contact_not_found") }
            sendOfferImpl = { _, _ -> throw pairingError("offer_limit") }
            acceptOfferImpl = { _, _ -> throw pairingError("offer_claimed") }
            withdrawOfferImpl = { throw pairingError("offer_closed") }
            dismissOutgoingOfferImpl = { throw pairingError("offer_not_finished") }
            refuseOfferImpl = { throw pairingError("not_accepted") }
            removeContactImpl = { throw relayError(503, "unavailable") }
            renameContactImpl = { _, _ -> throw TomiException.InvalidInput("bad name") }
        }
        val c = contacts(native)
        assertEquals(ContactFailure.ContactNotFound, reasonOf { c.contact(PEER) })
        assertEquals(ContactFailure.OfferLimit, reasonOf { c.sendOffer(PEER, listOf(OfferFile("/p", "a")), secret = false) })
        assertEquals(ContactFailure.Claimed, reasonOf { c.accept("o", false) })
        assertEquals(ContactFailure.Closed, reasonOf { c.withdraw("o") })
        assertEquals(ContactFailure.NotFinished, reasonOf { c.dismissOffer("o") })
        assertEquals(ContactFailure.NotAccepted, reasonOf { c.refuse("o") })
        assertEquals(ContactFailure.Network, reasonOf { c.remove(PEER) })
        assertEquals("an invalid input is unexpected outside a join", ContactFailure.Unexpected, reasonOf { c.rename(PEER, "") })
    }

    @Test
    fun noPresentedNameYetIsNullAndAnythingElseIsAnError() = runBlocking {
        val native = NativeFake().apply { presentedNameImpl = { throw pairingError("presented_name_required") } }
        val c = contacts(native)
        assertNull(c.presentedName())
        native.presentedNameImpl = { throw relayError(500, "x") }
        assertEquals(ContactFailure.Network, reasonOf { c.presentedName() })
        native.presentedNameImpl = { "Alex" }
        assertEquals("Alex", c.presentedName())
    }

    @Test
    fun anUnreadableCodeIsAnInvalidCodeForAJoinOnly() = runBlocking {
        val native = NativeFake().apply {
            joinContactImpl = { _, _ -> throw TomiException.InvalidInput("bad code") }
            startContactInviteImpl = { throw TomiException.InvalidInput("bad") }
        }
        val c = contacts(native)
        assertEquals(ContactFailure.InvalidCode, reasonOf { c.join(SensitiveText("nope"), VerificationLevel.InPerson) })
        assertEquals(ContactFailure.Unexpected, reasonOf { c.startInvite(VerificationLevel.InPerson) })
    }

    @Test
    fun theStartAndTheJoinGoToTheCoreWithTheLevelAndTheCodeAsItIs() = runBlocking {
        val given = CopyOnWriteArrayList<String>()
        val native = NativeFake().apply {
            startContactInviteImpl = { ContactExchangeFake().apply { inRemoteMode = it == uniffi.tomi_core.VerificationLevelKind.REMOTE } }
            joinContactImpl = { code, _ -> given += code; ContactExchangeFake() }
        }
        val c = contacts(native)
        val invite = c.startInvite(VerificationLevel.Remote)
        assertEquals(VerificationLevel.Remote, invite.mode)
        assertNull("no QR code in a remote exchange", invite.qr())
        c.join(SensitiveText("4821-crayon-renard"), VerificationLevel.InPerson)
        assertEquals(listOf("4821-crayon-renard"), given)
        assertEquals(listOf("startContactInvite:REMOTE", "joinContact:IN_PERSON"), native.calls)
    }

    // --- An exchange that nobody will hold ------------------------------------------------------------------------------------

    private fun cancelledWhileCreating(createdBy: (RealContacts) -> suspend () -> Unit, fake: ContactExchangeFake, wire: (NativeFake, FfiContactExchange, CountDownLatch, CountDownLatch) -> Unit) =
        runBlocking {
            val entered = CountDownLatch(1)
            val release = CountDownLatch(1)
            val native = NativeFake()
            wire(native, fake, entered, release)
            val call = createdBy(contacts(native))
            val job = scope.launch { call() }
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            job.cancel()
            release.countDown()
            job.join()
            assertTrue("the exchange that nobody holds is closed at the relay", fake.closed.await(5, TimeUnit.SECONDS))
            assertEquals(listOf("cancel", "close"), fake.events)
        }

    @Test
    fun aStartInviteThatIsCancelledMeanwhileClosesTheExchangeItOpened() {
        cancelledWhileCreating(
            createdBy = { c -> { c.startInvite(VerificationLevel.InPerson) } },
            fake = ContactExchangeFake(),
            wire = { native, fake, entered, release ->
                native.startContactInviteImpl = { entered.countDown(); release.await(5, TimeUnit.SECONDS); fake }
            },
        )
    }

    @Test
    fun aJoinThatIsCancelledMeanwhileClosesTheExchangeItOpened() {
        cancelledWhileCreating(
            createdBy = { c -> { c.join(SensitiveText("4821-crayon-renard"), VerificationLevel.InPerson) } },
            fake = ContactExchangeFake(),
            wire = { native, fake, entered, release ->
                native.joinContactImpl = { _, _ -> entered.countDown(); release.await(5, TimeUnit.SECONDS); fake }
            },
        )
    }

    @Test
    fun anExchangeThatIsNotCancelledStaysOpenForItsCaller() = runBlocking {
        val fake = ContactExchangeFake()
        val native = NativeFake().apply { startContactInviteImpl = { fake } }
        val session = contacts(native).startInvite(VerificationLevel.InPerson)
        assertEquals(emptyList<String>(), fake.events)
        assertEquals("4821", session.channelId)
    }

    @Test
    fun anExchangeThatCannotBeWrappedIsClosedAtTheRelayBeforeTheFailureGoesOn() = runBlocking {
        // The handle refuses its first read: nobody will ever hold it, and the channel is open at the relay.
        val fake = object : ContactExchangeFake() {
            override fun mode(): VerificationLevelKind = throw IllegalStateException("boom")
        }
        val native = NativeFake().apply { startContactInviteImpl = { fake } }
        try {
            contacts(native).startInvite(VerificationLevel.InPerson)
            fail("the failure was expected")
        } catch (e: IllegalStateException) {
            assertEquals("boom", e.message)
        }
        assertEquals(listOf("cancel", "close"), fake.events)
    }

    @Test
    fun anExchangeThatTheCoreRefusedToOpenLeavesNothingToClose() = runBlocking {
        val native = NativeFake().apply { startContactInviteImpl = { throw pairingError("exchange_busy") } }
        assertEquals(ContactFailure.ExchangeBusy, reasonOf { contacts(native).startInvite(VerificationLevel.InPerson) })
    }
}
