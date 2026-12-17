package eu.shaffe.tomi.core

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.tomi_core.ContactStateKind
import uniffi.tomi_core.ExchangePhaseKind
import uniffi.tomi_core.FfiInboxReport
import uniffi.tomi_core.FfiItem
import uniffi.tomi_core.FfiItemContent
import uniffi.tomi_core.OfferStateKind
import uniffi.tomi_core.ReadPolicyKind
import uniffi.tomi_core.RequestStatusKind
import uniffi.tomi_core.TextContent
import uniffi.tomi_core.TextFormat
import uniffi.tomi_core.VerificationLevelKind
import java.time.Duration
import java.time.Instant

/** The records of the contacts of the core, as the app's model (ContactsMapping.kt, RealCoreMapping.kt). */
class ContactsMappingTest {
    private fun item(provenance: uniffi.tomi_core.FfiProvenance?) = FfiItem(
        id = "item-1",
        content = FfiItemContent.Readable("t", TextContent("plain", null, null, TextFormat.PLAIN), null, emptyList(), false),
        sourceDeviceId = "dev-pc",
        sourceDeviceName = "PC-Bureau",
        createdAtMs = 1_800_000_000_000L,
        expiresAtMs = null,
        readPolicy = ReadPolicyKind.NORMAL,
        read = false,
        outgoing = false,
        deliveries = emptyList(),
        pinned = false,
        pinnedAtMs = null,
        archived = false,
        archivedAtMs = null,
        provenance = provenance,
    )

    @Test
    fun theProvenanceOfAnItemIsMapped() {
        val domain = item(ffiProvenance("Léa")).toDomain()!!
        assertEquals(Provenance(PEER, "Léa", VerificationLevel.InPerson, Instant.ofEpochMilli(1_793_836_800_000L)), domain.provenance)
    }

    @Test
    fun anItemWithoutProvenanceStaysWithout() {
        assertNull(item(null).toDomain()!!.provenance)
    }

    @Test
    fun theProvenanceDefaultsToNoneInTheBindingsAndInTheModel() {
        // The generated record has a default for the field (an older caller still compiles), and so has the model.
        val withoutArgument = FfiItem(
            "i", FfiItemContent.Readable(null, null, null, emptyList(), false), "d", "n", 0L, null, ReadPolicyKind.NORMAL, false, false,
            emptyList(), false, null, false, null,
        )
        assertNull(withoutArgument.provenance)
        assertNull(readableItem("i", DeviceRef("d", "n"), Instant.EPOCH).provenance)
    }

    @Test
    fun theProvenanceNameIsTheOneOfAcceptanceAndTheLevelFollowsTheCore() {
        val remote = uniffi.tomi_core.FfiProvenance(PEER, "Alex", VerificationLevelKind.REMOTE, 5L)
        val p = item(remote).toDomain()!!.provenance!!
        assertEquals("Alex", p.petname)
        assertEquals(VerificationLevel.Remote, p.level)
        assertEquals(Instant.ofEpochMilli(5L), p.acceptedAt)
    }

    @Test
    fun aContactIsMappedFieldForField() {
        val c = ffiContact(devices = listOf(ffiContactDevice(key = 7), ffiContactDevice(key = 8, fingerprint = "1111 2222 3333 4444", capable = false, confirmed = false)))
            .toDomain()
        assertEquals(PEER, c.peerSpaceId)
        assertEquals("Léa-PETNAME", c.petname)
        assertEquals("Léa-PRESENTED", c.presentedName)
        assertEquals(ContactLinkState.Active, c.state)
        assertEquals(VerificationLevel.InPerson, c.level)
        assertTrue(c.favourite)
        assertFalse(c.blocked)
        assertEquals(Instant.ofEpochMilli(1_793_836_800_000L), c.lastUsed)
        assertEquals(listOf("9257", "6426", "4818", "1552", "7200"), c.safetyCode.groups())
        assertEquals(2, c.devices.size)
        assertArrayEquals(ByteArray(32) { 7 }, c.devices[0].key)
        assertEquals("AAAA BBBB CCCC DDDD", c.devices[0].fingerprint)
        assertTrue(c.devices[0].capable && c.devices[0].confirmed)
        assertFalse(c.devices[1].capable || c.devices[1].confirmed)
        assertTrue(c.canSend)
        assertFalse("the core did not say so", c.canSendHidden)
        assertTrue(ffiContact().copy(canSendHidden = true).toDomain().canSendHidden)
        assertFalse(c.needsVerification)
    }

    @Test
    fun aContactWithoutLevelOrLastUseKeepsThemNull() {
        val c = ffiContact(level = null, lastUsedMs = null).toDomain()
        assertNull(c.level)
        assertNull(c.lastUsed)
    }

    @Test
    fun aSuspendedLinkIsSuspendedAndCannotSend() {
        val c = ffiContact(state = ContactStateKind.SUSPENDED, devices = emptyList()).toDomain()
        assertEquals(ContactLinkState.Suspended, c.state)
        assertFalse(c.canSend)
    }

    @Test
    fun aRemovedLinkReadsAsSuspendedBecauseNothingCanBeSentToIt() {
        assertEquals(ContactLinkState.Suspended, ffiContact(state = ContactStateKind.REMOVED).toDomain().state)
    }

    @Test
    fun theKeyOfADeviceIsACopy() {
        val device = ffiContactDevice(key = 9)
        val mapped = ffiContact(devices = listOf(device)).toDomain().devices[0]
        device.ed25519[0] = 0
        assertEquals(9.toByte(), mapped.key[0])
    }

    @Test
    fun everyLevelPhaseStatusAndOfferStateIsMapped() {
        assertEquals(VerificationLevel.InPerson, VerificationLevelKind.IN_PERSON.toDomain())
        assertEquals(VerificationLevel.Remote, VerificationLevelKind.REMOTE.toDomain())
        assertEquals(VerificationLevelKind.IN_PERSON, VerificationLevel.InPerson.toFfi())
        assertEquals(VerificationLevelKind.REMOTE, VerificationLevel.Remote.toFfi())
        assertEquals(
            ExchangePhase.entries,
            listOf(
                ExchangePhaseKind.AWAIT_PEER, ExchangePhaseKind.VERIFY, ExchangePhaseKind.AWAIT_CONFIRMATION, ExchangePhaseKind.COMPLETING,
                ExchangePhaseKind.DONE, ExchangePhaseKind.CANCELLED, ExchangePhaseKind.FAILED,
            ).map { it.toDomain() },
        )
        assertEquals(
            RequestStatus.entries,
            RequestStatusKind.entries.map { ffiRequest().copy(status = it).toDomain().status },
        )
        assertEquals(
            OfferState.entries,
            OfferStateKind.entries.map { ffiOutgoingOffer().copy(state = it).toDomain().state },
        )
    }

    @Test
    fun aRequestIsMapped() {
        val r = ffiRequest().toDomain()
        assertEquals("offer-1", r.offerId)
        assertEquals(RequestSender(PEER, "Léa-PETNAME", VerificationLevel.Remote), r.from)
        assertEquals(RequestStatus.Pending, r.status)
        assertEquals(Instant.ofEpochMilli(10), r.receivedAt)
        assertEquals(Instant.ofEpochMilli(20), r.expiresAt)
        assertFalse(r.handledElsewhere)
        assertNull(r.reason)
        assertNull(r.itemId)
        val preview = r.preview!!
        assertEquals(listOf(RequestFile("a-SECRET.pdf", 5), RequestFile("b-SECRET.png", 6)), preview.files)
        assertEquals(11L, preview.totalBytes)
        assertEquals(Duration.ofHours(1), preview.keepSuggestion)
        assertEquals("files alone carry no message", OfferMessage.NONE, preview.message)
        assertFalse(preview.hidden || preview.hasExecutable)
        assertEquals(2, preview.fileCount)
    }

    @Test
    fun aHiddenRequestHasACountAndASizeAndNothingElse() {
        val ffi = ffiRequest().preview!!.copy(names = emptyList(), sizes = emptyList(), count = 3u, totalBytes = 42uL, hidden = true, hasExecutable = true)
        val preview = ffiRequest().copy(preview = ffi).toDomain().preview!!
        assertTrue(preview.hidden && preview.hasExecutable)
        assertEquals(3, preview.fileCount)
        assertEquals(42L, preview.totalBytes)
        assertTrue(preview.files.isEmpty())
        assertEquals(OfferMessage.NONE, preview.message)
    }

    @Test
    fun theMessageOfARequestIsMappedAndAnEmptyFieldIsNone() {
        val withMessage = ffiRequest().preview!!.copy(title = "Courses", text = "- pain", markdown = true, url = "", names = emptyList(), sizes = emptyList(), count = 0u)
        val preview = ffiRequest().copy(preview = withMessage).toDomain().preview!!
        assertEquals(OfferMessage(title = "Courses", text = "- pain", markdown = true, url = null), preview.message)
        assertTrue(preview.files.isEmpty())
    }

    @Test
    fun anUnattributedRequestHasNoSenderAndAnAnsweredOneNoPreview() {
        val r = ffiRequest(withContact = false).copy(preview = null, itemId = "item", reason = "offer_stale").toDomain()
        assertNull(r.from)
        assertNull(r.preview)
        assertEquals("item", r.itemId)
        assertEquals("offer_stale", r.reason)
    }

    @Test
    fun aPreviewWithoutKeepSuggestionHasNone() {
        val preview = ffiRequest().preview!!.copy(keepSecs = null)
        assertNull(ffiRequest().copy(preview = preview).toDomain().preview!!.keepSuggestion)
    }

    @Test
    fun aSizeThatIsMissingReadsAsZeroInsteadOfDroppingTheFile() {
        val preview = ffiRequest().preview!!.copy(sizes = listOf(5uL))
        val files = ffiRequest().copy(preview = preview).toDomain().preview!!.files
        assertEquals(listOf(RequestFile("a-SECRET.pdf", 5), RequestFile("b-SECRET.png", 0)), files)
    }

    @Test
    fun aSizeAboveLongIsClamped() {
        assertEquals(Long.MAX_VALUE, ULong.MAX_VALUE.toLongClamped())
        assertEquals(Int.MAX_VALUE, UInt.MAX_VALUE.toIntClamped())
        assertEquals(7L, 7uL.toLongClamped())
    }

    @Test
    fun anOutgoingOfferIsMapped() {
        val o = ffiOutgoingOffer().toDomain()
        assertEquals("offer-2", o.offerId)
        assertEquals(PEER, o.peerSpaceId)
        assertEquals(OfferState.NotAccepted, o.state)
        assertEquals(Instant.ofEpochMilli(1), o.createdAt)
        assertEquals(Instant.ofEpochMilli(2), o.changedAt)
        assertEquals(Instant.ofEpochMilli(3), o.expiresAt)
        assertEquals(2, o.fileCount)
        assertEquals(99L, o.totalBytes)
        assertEquals(listOf("x-SECRET.txt", ""), o.names)
        assertFalse(o.withdrawable)
        assertTrue(o.dismissable)
        assertFalse(ffiOutgoingOffer(dismissable = false).toDomain().dismissable)
        assertFalse(o.hasMessage)
        assertEquals(OfferMessage.NONE, o.message)
        assertTrue(o.sizes.isEmpty())
    }

    @Test
    fun theMessageAndSizesOfAnOutgoingOfferAreMapped() {
        val o = ffiOutgoingOffer().copy(title = "Devis", hasMessage = true, text = "", markdown = false, url = "https://a.example", sizes = listOf(5uL, ULong.MAX_VALUE)).toDomain()
        assertTrue(o.hasMessage)
        assertEquals(OfferMessage(title = "Devis", url = "https://a.example"), o.message)
        assertEquals(listOf(5L, Long.MAX_VALUE), o.sizes)
        val elsewhere = ffiOutgoingOffer().copy(hasMessage = true).toDomain()
        assertTrue("sent from another device: a message exists but is not known here", elsewhere.hasMessage && elsewhere.message.isEmpty)
        assertFalse(o.hidden)
        assertTrue(ffiOutgoingOffer().copy(hidden = true).toDomain().hidden)
    }

    @Test
    fun anInboxReportIsMapped() {
        val report = FfiInboxReport(newRequests = 1u, rejected = 2u, replayed = 3u, closed = 4u, offline = true, failed = 5u).toDomain()
        assertEquals(InboxReport(1, 2, 3, 4, offline = true, failed = 5), report)
    }

    @Test
    fun theSafetyCodeIsReadInItsGroups() {
        assertEquals(listOf("9257", "6426"), SafetyCode("9257 6426").groups())
        assertEquals(listOf("9257", "6426"), SafetyCode("9257  6426 ").groups())
        assertEquals(listOf("9257", "6426"), SafetyCode("9257-6426").groups())
        assertNotNull(SafetyCode("").groups())
        assertTrue(SafetyCode("").groups().isEmpty())
    }
}
