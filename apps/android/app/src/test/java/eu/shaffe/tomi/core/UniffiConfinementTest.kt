package eu.shaffe.tomi.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * The records of the Rust core must stay inside the adapter. A generated record is a data class whose `toString()` prints every field,
 * the verification code and the pairing code included (crates/core/src/ffi.rs): the rule that keeps them out of a state, a log or a message
 * is structural. Reads the sources of the module; the unit tests of Gradle run from the module directory.
 */
class UniffiConfinementTest {
    private val root = File("src/main/java")

    private fun sources(): List<File> {
        assertTrue("the test must run from the module directory (app/)", root.isDirectory)
        return root.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
    }

    private fun File.rel(): String = relativeTo(root).invariantSeparatorsPath

    private fun File.mentions(vararg words: String): Boolean = readText().let { text -> words.any { text.contains(it) } }

    @Test
    fun onlyTheAdapterAndTheFactoryImportTheGeneratedBindings() {
        val importers = sources()
            .filter { file -> file.readLines().any { it.trimStart().startsWith("import uniffi.") } }
            .map { it.rel() }
            .filterNot { it.startsWith("eu/shaffe/tomi/core/") || it == "eu/shaffe/tomi/CoreFactory.kt" }
        assertEquals("these files use the generated records", emptyList<String>(), importers)
    }

    @Test
    fun theVerificationCodeOfTheCoreIsReadByTheSessionAdaptersOnly() {
        val allowed = setOf(
            "eu/shaffe/tomi/core/RealInviteSession.kt",
            "eu/shaffe/tomi/core/RealTomiCore.kt",
            // The prompt of a contact exchange carries its verification code in the same field.
            "eu/shaffe/tomi/core/RealContactExchange.kt",
        )
        val prompts = sources().filter { it.mentions("FfiVerifyPrompt", "FfiJoinPrompt") }.map { it.rel() }
        assertTrue("these files name the prompt records: $prompts", allowed.containsAll(prompts))

        // The `sas` field of a prompt: read where the record is converted, nowhere else.
        val sasReaders = sources().filter { Regex("""\.sas\b""").containsMatchIn(it.readText()) }.map { it.rel() }
        assertTrue("these files read the sas field: $sasReaders", sasReaders.isNotEmpty() && allowed.containsAll(sasReaders))
    }

    @Test
    fun theCodesOfAContactExchangeAreReadByItsAdapterOnly() {
        // `FfiContactPrompt` carries the verification code and the safety code: converted in RealContactExchange.kt, nowhere else.
        val adapter = "eu/shaffe/tomi/core/RealContactExchange.kt"
        val readers = sources().filter { it.mentions("FfiContactPrompt") }.map { it.rel() }
        assertEquals("these files name the prompt record of a contact exchange", listOf(adapter), readers)
    }

    /** The secrets of the pairing, the contacts, and the departure (an erasure, its verdicts and the clipboard of the space). */
    private val named = setOf(
        "eu/shaffe/tomi/core/RealTomiCore.kt",
        "eu/shaffe/tomi/core/RealInviteSession.kt",
        "eu/shaffe/tomi/core/RealCoreMapping.kt",
        // The contacts: names of people and of files, and the codes of an exchange.
        "eu/shaffe/tomi/core/Contacts.kt",
        "eu/shaffe/tomi/core/ContactsCore.kt",
        "eu/shaffe/tomi/core/ContactsMapping.kt",
        "eu/shaffe/tomi/core/ContactErrors.kt",
        "eu/shaffe/tomi/core/RealContacts.kt",
        "eu/shaffe/tomi/core/RealContactExchange.kt",
        // The add-a-contact flow: the codes of an exchange, the names typed for the people, the screen that draws them.
        "eu/shaffe/tomi/ui/contacts/ContactExchangeFlow.kt",
        "eu/shaffe/tomi/ui/contacts/AddContactViewModel.kt",
        "eu/shaffe/tomi/ui/contacts/AddContactScreen.kt",
        // The requests received: the names of people and of files, shown on one screen and never printed; the notification built from nothing.
        "eu/shaffe/tomi/ui/contacts/RequestsScreen.kt",
        "eu/shaffe/tomi/ui/contacts/RequestsViewModel.kt",
        "eu/shaffe/tomi/ui/contacts/RequestLogic.kt",
        "eu/shaffe/tomi/ui/contacts/ExecutableNames.kt",
        "eu/shaffe/tomi/ui/feed/CardSourceLogic.kt",
        // Sending files to a contact: the names of the contact and of the files, in the recipient section, the picker, the cards of the sent
        // offers, the manifest of a staged offer and the job that hands it to the core.
        "eu/shaffe/tomi/ui/send/RecipientLogic.kt",
        "eu/shaffe/tomi/ui/send/RecipientPicker.kt",
        "eu/shaffe/tomi/ui/send/SendViewModel.kt",
        "eu/shaffe/tomi/share/ShareViewModel.kt",
        "eu/shaffe/tomi/ui/contacts/SentOfferCard.kt",
        "eu/shaffe/tomi/ui/feed/SentOffersLogic.kt",
        "eu/shaffe/tomi/send/ContactOfferCoordinator.kt",
        "eu/shaffe/tomi/send/ContactOfferWorker.kt",
        "eu/shaffe/tomi/send/ContactSendOutcomes.kt",
        "eu/shaffe/tomi/send/OfferManifest.kt",
        "eu/shaffe/tomi/send/OfferStaging.kt",
        "eu/shaffe/tomi/notify/RequestNotifier.kt",
        "eu/shaffe/tomi/notify/RequestNotifications.kt",
        "eu/shaffe/tomi/notify/RequestNotificationContent.kt",
        "eu/shaffe/tomi/notify/RequestNotificationSink.kt",
        "eu/shaffe/tomi/core/PairingErrors.kt",
        "eu/shaffe/tomi/core/Pairing.kt",
        "eu/shaffe/tomi/core/BlockingBridge.kt",
        "eu/shaffe/tomi/core/LeaveSpace.kt",
        "eu/shaffe/tomi/core/DepartureRetrier.kt",
        "eu/shaffe/tomi/ui/feed/LeaveSpaceDialog.kt",
        "eu/shaffe/tomi/ui/feed/DepartureBanner.kt",
        "eu/shaffe/tomi/ui/feed/EraseWithoutProofDialog.kt",
        "eu/shaffe/tomi/LeftSpaceCleanup.kt",
    )

    @Test
    fun nothingThatTouchesASecretOfThePairingOrTheDepartureLogsAnything() {
        val guarded = sources().filter { it.rel().startsWith("eu/shaffe/tomi/ui/pairing/") || it.rel() in named }
        assertTrue("the pairing screens are there", guarded.count { it.rel().startsWith("eu/shaffe/tomi/ui/pairing/") } >= 12)
        assertEquals("every named file exists", named, guarded.map { it.rel() }.filter { it in named }.toSet())
        val logging = Regex("""\bLog\.[a-z]\(|\bprintln\(|\bprint\(|\.printStackTrace\(|Timber\.""")
        val offenders = guarded.filter { logging.containsMatchIn(it.readText()) }.map { it.rel() }
        assertEquals("these files log", emptyList<String>(), offenders)
    }
}
