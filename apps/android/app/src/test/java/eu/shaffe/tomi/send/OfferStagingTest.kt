package eu.shaffe.tomi.send

import eu.shaffe.tomi.core.DraftAttachment
import eu.shaffe.tomi.core.OfferFile
import eu.shaffe.tomi.core.OfferMessage
import eu.shaffe.tomi.share.SharedStream
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.File
import java.nio.file.Files

/** The manifest of a staged offer, where it lives, and what the start-up purge and the departure leave of it. */
class OfferStagingTest {
    private lateinit var cache: File

    @Before
    fun setUp() {
        cache = Files.createTempDirectory("tomi-offer-test").toFile()
    }

    @After
    fun tearDown() {
        cache.deleteRecursively()
    }

    /** Stands for the copy of the shared streams: one file per stream under `offer-staging/<draftId>/`. */
    private class CopyingStaging(private val cache: File) : AttachmentStaging {
        override suspend fun stage(draftId: String, streams: List<SharedStream>): StagedAttachments {
            val dir = File(File(cache, FileAttachmentStaging.OFFER_ROOT), draftId).apply { mkdirs() }
            val staged = streams.mapIndexed { i, s ->
                val file = File(dir, "$i-${s.name}").apply { writeText("bytes") }
                DraftAttachment(file.absolutePath, s.name ?: "file", "application/pdf", 5)
            }
            return StagedAttachments(staged, 0)
        }

        override fun cleanup(draftId: String) = Unit
    }

    private val wrapper = SoftwareKeyWrapper()

    private fun staging() = FileOfferStaging(cache, CopyingStaging(cache), StagingSeal(wrapper))

    // --- the manifest ---

    @Test
    fun `a manifest comes back as it was written, names with quotes, accents and line breaks included`() {
        val manifest = OfferManifest(
            peer = "11111111-2222-4333-8444-555555555555",
            keepSecs = 604_800,
            files = listOf(OfferFile("/cache/a b/\"x\".pdf", "devis \"final\" – Léa\n(2).pdf"), OfferFile("/cache/2", "日本語.txt")),
            started = true,
        )
        assertEquals(manifest, OfferManifest.decode(manifest.encode()))
        assertEquals(null, OfferManifest.decode(manifest.copy(keepSecs = null).encode())!!.keepSecs)
    }

    @Test
    fun `the message of an offer comes back as it was written, and a manifest without one has none`() {
        val message = OfferMessage(title = "Devis \"final\"",text = "# Titre\nÀ signer\t\\ merci", markdown = true, url = "https://a.example/?q=1&r=2")
        val manifest = OfferManifest("p", null, emptyList(), message = message)
        assertEquals(manifest, OfferManifest.decode(manifest.encode()))
        // Written before messages existed: files only.
        val old = "{\"peer\":\"p\",\"keepSecs\":null,\"started\":false,\"files\":[]}"
        assertEquals(OfferMessage.NONE, OfferManifest.decode(old)!!.message)
        assertNull("a title that is not a text is no manifest", OfferManifest.decode("{\"peer\":\"p\",\"title\":1,\"files\":[]}"))
        assertFalse(manifest.toString().contains("Devis"))
        assertFalse(message.toString().contains("Titre"))
    }

    @Test
    fun `a manifest keeps that the content was hidden, and one of before the field is not`() {
        val manifest = OfferManifest("p", null, emptyList(), secret = true)
        assertEquals(manifest, OfferManifest.decode(manifest.encode()))
        val old = "{\"peer\":\"p\",\"keepSecs\":null,\"started\":false,\"files\":[]}"
        assertFalse(OfferManifest.decode(old)!!.secret)
        assertNull("anything but a boolean is no manifest", OfferManifest.decode("{\"peer\":\"p\",\"secret\":\"true\",\"files\":[]}"))
    }

    @Test
    fun `a text that is not a manifest is not an offer`() {
        for (bad in listOf("", "{", "[]", "{\"peer\":1}", "{\"peer\":\"p\",\"keepSecs\":\"x\",\"files\":[]}", "{\"peer\":\"p\",\"files\":[{}]}", "{}garbage")) {
            assertNull("accepted: $bad", OfferManifest.decode(bad))
        }
    }

    @Test
    fun `a manifest never prints a name`() {
        val manifest = OfferManifest("p", null, listOf(OfferFile("/cache/devis-confidentiel.pdf", "devis-confidentiel.pdf")))
        assertFalse(manifest.toString().contains("devis"))
        assertFalse(manifest.files.single().toString().contains("devis"))
    }

    // --- the staging on disk ---

    @Test
    fun `the files and the manifest live under offer-staging and nowhere else`() = runTest {
        val staging = staging()
        val staged = staging.stage("draft-1", listOf(SharedStream("content://x/a.pdf", name = "a.pdf")))
        staging.write("draft-1", OfferManifest("p", 3_600, staged.files))

        val dir = File(File(cache, "offer-staging"), "draft-1")
        assertTrue(File(dir, "manifest.sealed").isFile)
        assertTrue(File(staged.files.single().path).startsWith(dir))
        assertEquals("p", staging.read("draft-1")!!.peer)
        assertFalse("nothing in the folder of the items sent to the person's own devices", File(cache, "outgoing").exists())
    }

    @Test
    fun `rewriting the manifest replaces it whole`() = runTest {
        val staging = staging()
        staging.write("d", OfferManifest("p", null, listOf(OfferFile("/a", "a"))))
        staging.write("d", OfferManifest("p", null, listOf(OfferFile("/a", "a")), started = true))
        assertTrue(staging.read("d")!!.started)
        assertEquals(setOf("manifest.sealed", "started"), File(File(cache, "offer-staging"), "d").list()!!.toSet())
    }

    @Test
    fun `delete removes the files and the manifest, twice is fine`() = runTest {
        val staging = staging()
        val staged = staging.stage("draft-1", listOf(SharedStream("content://x/a.pdf", name = "a.pdf")))
        staging.write("draft-1", OfferManifest("p", null, staged.files))
        staging.delete("draft-1")
        staging.delete("draft-1")
        assertNull(staging.read("draft-1"))
        assertFalse(File(File(cache, "offer-staging"), "draft-1").exists())
    }

    @Test
    fun `an id that is not a plain name reaches nothing`() {
        val staging = staging()
        val outside = File(cache, "keep.txt").apply { writeText("x") }
        staging.delete("../keep.txt")
        staging.delete("..")
        assertNull(staging.read("../x"))
        assertTrue(outside.isFile)
        val refused = try {
            staging.write("../escape", OfferManifest("p", null, emptyList()))
            false
        } catch (_: IllegalArgumentException) {
            true
        }
        assertTrue(refused)
    }

    // --- sealed at rest ---

    @Test
    fun `nothing of an offer is in clear on the disk, names included, and it opens for the core only on demand`() = runTest {
        val staging = staging()
        val staged = staging.stage("draft-1", listOf(SharedStream("content://x/devis-confidentiel.pdf", name = "devis-confidentiel.pdf")))
        staging.write("draft-1", OfferManifest("contact-space", 3_600, staged.files))

        val dir = File(File(cache, "offer-staging"), "draft-1")
        val everything = dir.walkTopDown().filter { it.isFile }.toList()
        assertTrue(everything.isNotEmpty())
        for (file in everything) {
            assertFalse("a name on the disk: ${file.name}", file.name.contains("devis"))
            val bytes = String(file.readBytes(), Charsets.ISO_8859_1)
            assertFalse("clear content in ${file.name}", bytes.contains("bytes") && file.name != "started")
            assertFalse("the contact in clear in ${file.name}", bytes.contains("contact-space"))
            assertFalse("a file name in clear in ${file.name}", bytes.contains("devis"))
        }
        assertFalse("no clear copy of the file stays", File(dir, "0-devis-confidentiel.pdf").exists())

        val manifest = staging.read("draft-1")!!
        val clear = staging.open("draft-1", manifest.files)
        assertEquals("bytes", File(clear.single().path).readText())
        assertEquals("devis-confidentiel.pdf", clear.single().name)
        staging.delete("draft-1")
        assertFalse("the opened copy goes with the draft", dir.exists())
    }

    @Test
    fun `a manifest or a file moved to another draft, altered, or whose key is gone is as good as none`() = runTest {
        val staging = staging()
        val staged = staging.stage("a", listOf(SharedStream("content://x/a.pdf", name = "a.pdf")))
        staging.write("a", OfferManifest("p", null, staged.files))
        val dirA = File(File(cache, "offer-staging"), "a")
        val dirB = File(File(cache, "offer-staging"), "b").apply { mkdirs() }
        File(dirA, "manifest.sealed").copyTo(File(dirB, "manifest.sealed"))
        assertNull("another draft", staging.read("b"))

        File(dirA, "manifest.sealed").also { it.writeBytes(it.readBytes().also { b -> b[b.size - 1] = (b[b.size - 1].toInt() xor 1).toByte() }) }
        assertNull("altered", staging.read("a"))

        staging.write("a", OfferManifest("p", null, staged.files))
        assertNotNull(staging.read("a"))
        wrapper.lost = true
        assertNull("the key of the Keystore is gone", staging.read("a"))
    }

    // --- the purge of the start-up ---

    private fun draft(name: String, ageMs: Long, now: Long, started: Boolean = false): File {
        val dir = File(File(cache, FileAttachmentStaging.OFFER_ROOT), name).apply { mkdirs() }
        File(dir, "0.sealed").writeText("sealed copy")
        // The purge does not open the manifest: it looks for it, and for the mark of a job that handed the offer over.
        File(dir, "manifest.sealed").writeText("sealed manifest")
        if (started) File(dir, "started").createNewFile()
        assertTrue(dir.setLastModified(now - ageMs))
        return dir
    }

    @Test
    fun `the purge of the start-up keeps a draft younger than 24 hours and deletes an older one`() {
        val now = System.currentTimeMillis()
        val young = draft("young", ageMs = 23 * 3_600_000L, now = now)
        val old = draft("old", ageMs = 25 * 3_600_000L, now = now)
        val outgoing = File(File(cache, FileAttachmentStaging.ROOT), "item").apply { mkdirs() }
        File(outgoing, "a.bin").writeText("x")

        val lost = FileAttachmentStaging.purgeAll(cache, nowMs = now)

        assertTrue("its job is persistent and still waits for it", young.isDirectory)
        assertFalse(old.exists())
        assertEquals("one offer that was never handed over was lost", 1, lost)
        assertFalse("the items sent to the person's own devices are emptied as before", outgoing.exists())
    }

    @Test
    fun `a draft handed to the core goes at the next start whatever its age`() {
        val now = System.currentTimeMillis()
        val started = draft("started", ageMs = 1_000, now = now, started = true)
        val startedOld = draft("started-old", ageMs = 30 * 3_600_000L, now = now, started = true)
        val waiting = draft("waiting", ageMs = 1_000, now = now)

        val lost = FileAttachmentStaging.purgeAll(cache, nowMs = now)

        assertFalse("the core has its own copy: no clear copy stays after a job that stopped in the call", started.exists())
        assertFalse(startedOld.exists())
        assertTrue(waiting.isDirectory)
        assertEquals("a handed-over draft is not a lost offer", 0, lost)
    }

    @Test
    fun `a draft with no manifest was never scheduled and goes`() {
        val now = System.currentTimeMillis()
        val noManifest = File(File(cache, FileAttachmentStaging.OFFER_ROOT), "bare").apply { mkdirs() }
        File(noManifest, "a.bin").writeText("x")

        assertEquals("nothing that was scheduled is lost", 0, FileAttachmentStaging.purgeAll(cache, nowMs = now))

        assertFalse(noManifest.exists())
    }

    @Test
    fun `only offers that were waiting are counted, and the person is told once`() {
        val now = System.currentTimeMillis()
        draft("old-1", ageMs = 40 * 3_600_000L, now = now)
        draft("old-2", ageMs = 50 * 3_600_000L, now = now)
        draft("old-started", ageMs = 50 * 3_600_000L, now = now, started = true)
        val lost = FileAttachmentStaging.purgeAll(cache, nowMs = now)
        assertEquals(2, lost)

        val outcomes = ContactSendOutcomes()
        outcomes.publishInterrupted(0)
        assertTrue("nothing lost, nothing said", outcomes.failures.replayCache.isEmpty())
        outcomes.publishInterrupted(lost)
        assertEquals(listOf(eu.shaffe.tomi.core.ContactFailure.SendInterrupted), outcomes.failures.replayCache)
    }

    @Test
    fun `the purge does not fail without any staging`() {
        FileAttachmentStaging.purgeAll(cache, nowMs = System.currentTimeMillis())
        assertNotNull(cache.listFiles())
    }

    @Test
    fun `leaving the space wipes every staged offer whatever its age`() {
        val now = System.currentTimeMillis()
        draft("young", ageMs = 1_000, now = now)
        draft("older", ageMs = 10 * 3_600_000L, now = now)
        FileAttachmentStaging.wipeOffers(cache)
        assertFalse(File(cache, FileAttachmentStaging.OFFER_ROOT).exists())
    }
}
