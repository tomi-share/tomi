package eu.shaffe.tomi.core

import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/** The in-memory contacts of the tests, and the default of a core that has none ([ContactsCore.Unavailable]). */
class FakeContactsCoreTest {
    private val peer = FakeContactsCore.PEER_A

    private suspend fun reasonOf(block: suspend () -> Unit): ContactFailure {
        try {
            block()
        } catch (e: ContactException) {
            return e.reason
        }
        fail("a ContactException was expected")
        throw AssertionError()
    }

    @Test
    fun aCoreWithoutContactsIsUnavailableAndEveryCallSaysSo() = runBlocking {
        val none = ContactsCore.Unavailable
        assertFalse(none.available.value)
        assertEquals(ContactFailure.Unavailable, reasonOf { none.contact(peer) })
        assertEquals(ContactFailure.Unavailable, reasonOf { none.sendOffer(peer, emptyList(), secret = false) })
        assertEquals(ContactFailure.Unavailable, reasonOf { none.startInvite(VerificationLevel.InPerson) })
        assertEquals(ContactFailure.Unavailable, reasonOf { none.accept("o", false) })
        assertEquals(ContactFailure.Unavailable, reasonOf { none.presentedName() })
    }

    @Test
    fun aCoreHasNoContactsByDefault() {
        assertSame(ContactsCore.Unavailable, FakeTomiCore(TestScope()).contacts)
        val fake = FakeContactsCore()
        assertSame(fake, FakeTomiCore(TestScope(), contacts = fake).contacts)
    }

    @Test
    fun anExchangeAddsAContactAndNeedsAPresentedName() = runBlocking {
        val fake = FakeContactsCore()
        assertEquals(ContactFailure.PresentedNameRequired, reasonOf { fake.startInvite(VerificationLevel.InPerson) })
        assertNull(fake.presentedName())
        fake.setPresentedName("Alex")
        val session = fake.startInvite(VerificationLevel.InPerson)
        assertEquals("4821-crayon-renard", session.code()!!.reveal())
        assertEquals(FakeContactsCore.DEFAULT_PROMPT, session.awaitPeer())
        session.confirm("Léa", fullCodeCompared = false)
        assertEquals("Léa", session.awaitDone().petname)
        assertEquals(listOf("Léa"), fake.contacts.first().map { it.petname })
    }

    @Test
    fun aRemoteReverificationNeedsTheFullCodeLikeTheCore() = runBlocking {
        val fake = FakeContactsCore().apply {
            setPresentedName("Alex")
            nextPrompt = FakeContactsCore.DEFAULT_PROMPT.copy(fullCodeRequired = true)
        }
        val session = fake.join(SensitiveText("4821-crayon-renard"), VerificationLevel.Remote)
        session.awaitPeer()
        assertEquals(ContactFailure.FullCodeRequired, reasonOf { session.confirm(null, fullCodeCompared = false) })
        session.confirm(null, fullCodeCompared = true)
        assertEquals(ExchangePhase.AwaitConfirmation, session.phase())
    }

    @Test
    fun cancellingAnExchangeIsIdempotent() = runBlocking {
        val fake = FakeContactsCore().apply { setPresentedName("Alex") }
        val session = fake.startInvite(VerificationLevel.Remote)
        assertNull("no QR code in a remote exchange", session.qr())
        session.cancel()
        session.cancel()
        assertEquals(ExchangePhase.Cancelled, session.phase())
        assertNull(session.code())
    }

    @Test
    fun sendingTracksAnOfferThatCanBeWithdrawnOnce() = runBlocking {
        val fake = FakeContactsCore()
        fake.contactsState.value = listOf(FakeContactsCore.fakeContact())
        val id = fake.sendOffer(peer, listOf(OfferFile("/p/a", "a.pdf")), keep = null, secret = false)
        assertEquals(listOf(id), fake.outgoingOffers.first().map { it.offerId })
        assertEquals(OfferState.Pending, fake.outgoingOffers.first().single().state)
        assertEquals(listOf(listOf(OfferFile("/p/a", "a.pdf"))), fake.sentFiles.toList())
        fake.withdraw(id)
        assertEquals(OfferState.Withdrawn, fake.outgoingOffers.first().single().state)
        assertEquals(ContactFailure.Closed, reasonOf { fake.withdraw(id) })
    }

    @Test
    fun aBlockThatFailsLeavesTheContactListedAsBlockedAndABlockThatWorksRemovesIt() = runBlocking {
        val fake = FakeContactsCore()
        fake.contactsState.value = listOf(FakeContactsCore.fakeContact())
        fake.nextFailure = ContactFailure.Network
        assertEquals(ContactFailure.Network, reasonOf { fake.block(peer) })
        // Like the core: the flag holds even though the relay was not reached.
        assertTrue(fake.contactsState.value.single().blocked)
        fake.block(peer)
        assertTrue(fake.contactsState.value.isEmpty())
    }

    @Test
    fun aFinishedSentOfferIsClearedAnUnfinishedOneIsNot() = runBlocking {
        val fake = FakeContactsCore()
        fake.contactsState.value = listOf(FakeContactsCore.fakeContact())
        val id = fake.sendOffer(peer, listOf(OfferFile("/p/a", "a.pdf")), keep = null, secret = false)
        val other = fake.sendOffer(peer, listOf(OfferFile("/p/b", "b.pdf")), keep = null, secret = false)
        assertEquals(ContactFailure.NotFinished, reasonOf { fake.dismissOffer(id) })
        assertEquals(2, fake.outgoingOffers.first().size)
        fake.withdraw(id)
        fake.dismissOffer(id)
        assertEquals(listOf(other), fake.outgoingOffers.first().map { it.offerId })
        assertEquals(ContactFailure.OfferNotFound, reasonOf { fake.dismissOffer(id) })
        assertEquals(ContactFailure.OfferNotFound, reasonOf { fake.dismissOffer("nope") })
    }

    @Test
    fun aContactThatCannotReceiveIsRefusedLikeTheCore() = runBlocking {
        val fake = FakeContactsCore()
        val old = ContactDevice(ByteArray(32), "1111 2222 3333 4444", capable = false, confirmed = true)
        fake.contactsState.value = listOf(
            FakeContactsCore.fakeContact(devices = listOf(old)),
            FakeContactsCore.fakeContact(peer = "other", state = ContactLinkState.Suspended),
        )
        assertEquals(ContactFailure.NoConfirmedRecipient, reasonOf { fake.sendItem(peer, "item", hidden = false) })
        assertEquals(ContactFailure.Suspended, reasonOf { fake.sendItem("other", "item", hidden = false) })
        assertEquals(ContactFailure.ContactNotFound, reasonOf { fake.sendItem("nobody", "item", hidden = false) })
        // Once the contact has a device that can receive, it is possible.
        fake.contactsState.value = listOf(FakeContactsCore.fakeContact())
        assertEquals("offer-1", fake.sendItem(peer, "item", hidden = false))
        // Hidden content needs a Tomi that reads it.
        fake.contactsState.value = listOf(FakeContactsCore.fakeContact().copy(canSendHidden = false))
        assertEquals(ContactFailure.HiddenNotSupported, reasonOf { fake.sendItem(peer, "item", hidden = true) })
    }

    @Test
    fun aRequestIsAcceptedOnceAndForgottenOnDismiss() = runBlocking {
        val fake = FakeContactsCore()
        fake.requestsState.value = listOf(
            ContactRequest(
                "o1", null, RequestStatus.Pending, java.time.Instant.EPOCH, java.time.Instant.EPOCH, false, null, null, null,
            ),
        )
        assertEquals("item-of-o1", fake.accept("o1", keep = true))
        assertEquals(RequestStatus.Accepted, fake.requests.first().single().status)
        assertEquals(ContactFailure.Closed, reasonOf { fake.refuse("o1") })
        assertEquals(ContactFailure.OfferNotFound, reasonOf { fake.accept("nope", false) })
        fake.dismiss("o1")
        assertTrue(fake.requests.first().isEmpty())
    }

    @Test
    fun theNextFailureHitsTheNextCallOnly() = runBlocking {
        val fake = FakeContactsCore()
        fake.nextFailure = ContactFailure.Network
        assertEquals(ContactFailure.Network, reasonOf { fake.syncInbox().let { } })
        fake.syncInbox()
        assertEquals(listOf("syncInbox", "syncInbox"), fake.calls.toList())
    }
}
