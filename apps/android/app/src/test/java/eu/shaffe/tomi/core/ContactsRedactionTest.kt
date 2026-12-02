package eu.shaffe.tomi.core

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Duration
import java.time.Instant

/**
 * A name is content (AGENTS.md, golden rule 3) and a code is a secret: nothing of the contacts model prints one, in a log line, a crash
 * report or a `"$state"`. Every class that holds a name, a path or a code is checked with distinctive values.
 */
class ContactsRedactionTest {
    private val needles = listOf("PETNAME", "PRESENTED", "DISPLAY", "SECRET-FILE", "SECRET-PATH", "9257", "6426", "482913", "482 913", "4821-crayon", "AAAA BBBB")

    private fun assertClean(vararg printed: Any?) {
        for (p in printed) {
            val text = p.toString()
            needles.forEach { assertFalse("$text leaks $it", text.contains(it)) }
        }
    }

    private val safety = SafetyCode("9257 6426 4818 1552 7200")
    private val device = ContactDevice(ByteArray(32) { 7 }, "AAAA BBBB CCCC DDDD", capable = true, confirmed = true)
    private val contact = Contact(
        peerSpaceId = PEER, petname = "Léa-PETNAME", presentedName = "Léa-PRESENTED", state = ContactLinkState.Active,
        level = VerificationLevel.InPerson, favourite = true, blocked = false, lastUsed = Instant.EPOCH, safetyCode = safety,
        devices = listOf(device), needsVerification = false, canSend = true,
    )
    private val sender = RequestSender(PEER, "Léa-PETNAME", VerificationLevel.Remote, fromNewDevice = true)
    private val preview = RequestPreview(listOf(RequestFile("a-SECRET-FILE.pdf", 5)), 5, Duration.ofHours(1))
    private val request = ContactRequest("offer-1", sender, RequestStatus.Pending, Instant.EPOCH, Instant.EPOCH, false, null, null, preview)
    private val offer = OutgoingOffer("offer-2", PEER, OfferState.Pending, Instant.EPOCH, Instant.EPOCH, Instant.EPOCH, 1, 5, listOf("a-SECRET-FILE.pdf"), true, false)
    private val provenance = Provenance(PEER, "Léa-PETNAME", VerificationLevel.InPerson, Instant.EPOCH)
    private val prompt = ContactExchangePrompt(
        VerificationCode("482 913"), safety, "Léa-DISPLAY", VerificationLevel.InPerson, reverify = false, fullCodeRequired = false,
        peerSpaceId = PEER, peerDeviceCount = 1,
    )

    @Test
    fun theRecordsOfTheModelNeverPrintANameOrACode() {
        assertClean(contact, device, sender, preview, request, offer, provenance, prompt, safety, VerificationCode("482 913"))
        assertClean(RequestFile("a-SECRET-FILE.pdf", 5), OfferFile("/SECRET-PATH/a-SECRET-FILE.pdf", "a-SECRET-FILE.pdf"))
    }

    @Test
    fun theContainersOfThemDoNotEither() {
        assertClean(
            listOf(contact), listOf(request), listOf(offer), mapOf("k" to contact), Pair(contact, request),
            readableItem("i", DeviceRef("d", "n"), Instant.EPOCH, provenance = provenance),
        )
    }

    @Test
    fun theSafetyCodeIsOnlyReachableOnPurpose() {
        assertTrue(safety.groups().isNotEmpty())
        assertFalse(safety.toString().contains("9257"))
        assertFalse(contact.copy(safetyCode = safety).toString().contains("1552"))
    }

    @Test
    fun theShapeIsStillThere() {
        // What is printed is useful to read a log, and carries no content.
        assertTrue(contact.toString().contains("devices=1"))
        assertTrue(request.toString().contains("offer-1"))
        assertTrue(offer.toString().contains("fileCount=1"))
        assertTrue(provenance.toString().contains("InPerson"))
    }

    @Test
    fun theExceptionsOfTheContactsCarryNoNameEither() {
        val e = ContactException(ContactFailure.NotAccepted, IllegalStateException("cause"))
        assertClean(e, e.message)
        assertTrue(e.message!!.contains("NotAccepted"))
    }

    @Test
    fun anItemWithAProvenanceKeepsItsNameOutOfItsDescription() {
        val item = readableItem("i", DeviceRef("d", "n"), Instant.EPOCH, provenance = provenance)
        assertClean(item)
        assertTrue(item.provenance === provenance)
    }
}
