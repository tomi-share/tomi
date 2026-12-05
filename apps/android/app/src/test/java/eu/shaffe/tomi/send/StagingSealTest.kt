package eu.shaffe.tomi.send

import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.security.GeneralSecurityException
import kotlin.random.Random

/** What waits in the staging of the offers is sealed: a file is cut in sealed chunks, each bound to its draft, its place and its end. */
class StagingSealTest {
    private lateinit var dir: File
    private val seal = StagingSeal(SoftwareKeyWrapper())

    @Before
    fun setUp() {
        dir = Files.createTempDirectory("tomi-seal-test").toFile()
    }

    @After
    fun tearDown() {
        dir.deleteRecursively()
    }

    private fun roundTrip(size: Int) {
        val plain = Random(size).nextBytes(size)
        val clear = File(dir, "clear").apply { writeBytes(plain) }
        val sealed = File(dir, "sealed")
        assertEquals(size.toLong(), seal.sealFile(clear, sealed, "d/file/0"))
        val back = File(dir, "back")
        seal.openFile(sealed, back, "d/file/0")
        assertArrayEquals("size $size", plain, back.readBytes())
        // Only for a file long enough that a match cannot be chance: one byte of a short file is found in 30 random bytes now and then.
        if (size >= 32) assertFalse("the plaintext is not in the sealed file", contains(sealed.readBytes(), plain.copyOf(32)))
    }

    private fun contains(haystack: ByteArray, needle: ByteArray): Boolean {
        for (start in 0..haystack.size - needle.size) {
            var i = 0
            while (i < needle.size && haystack[start + i] == needle[i]) i++
            if (i == needle.size) return true
        }
        return false
    }

    @Test
    fun `files round trip at every chunk boundary`() {
        val chunk = StagingSeal.CHUNK_BYTES
        for (size in listOf(0, 1, chunk - 1, chunk, chunk + 1, 2 * chunk, 3 * chunk + 17)) roundTrip(size)
    }

    @Test
    fun `a file cut at a chunk boundary does not open`() {
        val chunk = StagingSeal.CHUNK_BYTES
        val clear = File(dir, "clear").apply { writeBytes(Random(1).nextBytes(chunk * 2 + 5)) }
        val sealed = File(dir, "sealed")
        seal.sealFile(clear, sealed, "d/file/0")
        val bytes = sealed.readBytes()
        // The first record: 4 bytes of length, then the sealed chunk. Keeping only that one is a cut at a boundary.
        val firstLength = java.nio.ByteBuffer.wrap(bytes, 0, 4).int
        File(dir, "cut").writeBytes(bytes.copyOf(4 + firstLength))
        val refused = try {
            seal.openFile(File(dir, "cut"), File(dir, "out"), "d/file/0")
            false
        } catch (_: GeneralSecurityException) {
            true
        }
        assertTrue(refused)
        assertFalse("no clear file stays after a refusal", File(dir, "out").exists())
    }

    @Test
    fun `a changed byte, another draft or another slot does not open`() {
        val clear = File(dir, "clear").apply { writeBytes(Random(2).nextBytes(1000)) }
        val sealed = File(dir, "sealed")
        seal.sealFile(clear, sealed, "d1/file/0")
        fun opens(context: String, file: File = sealed) = try {
            seal.openFile(file, File(dir, "out"), context)
            true
        } catch (_: GeneralSecurityException) {
            false
        }
        assertTrue(opens("d1/file/0"))
        assertFalse("another draft", opens("d2/file/0"))
        assertFalse("another slot", opens("d1/file/1"))
        val flipped = File(dir, "flipped").apply { writeBytes(sealed.readBytes().also { it[it.size - 1] = (it[it.size - 1].toInt() xor 1).toByte() }) }
        assertFalse("a changed byte", opens("d1/file/0", flipped))
    }

    @Test
    fun `chunks moved around do not open`() {
        val chunk = StagingSeal.CHUNK_BYTES
        val clear = File(dir, "clear").apply { writeBytes(Random(3).nextBytes(chunk * 3)) }
        val sealed = File(dir, "sealed")
        seal.sealFile(clear, sealed, "d/file/0")
        val bytes = sealed.readBytes()
        val records = mutableListOf<ByteArray>()
        var at = 0
        while (at < bytes.size) {
            val length = java.nio.ByteBuffer.wrap(bytes, at, 4).int
            records += bytes.copyOfRange(at, at + 4 + length)
            at += 4 + length
        }
        assertEquals(3, records.size)
        File(dir, "swapped").writeBytes(records[1] + records[0] + records[2])
        val refused = try {
            seal.openFile(File(dir, "swapped"), File(dir, "out"), "d/file/0")
            false
        } catch (_: GeneralSecurityException) {
            true
        }
        assertTrue(refused)
    }

    @Test
    fun `a small part is sealed in one piece and bound to its place`() {
        val sealed = seal.sealBytes("manifest".toByteArray(), "d/manifest")
        assertEquals("manifest", String(seal.openBytes(sealed, "d/manifest")))
        val refused = try {
            seal.openBytes(sealed, "d/file/0")
            false
        } catch (_: GeneralSecurityException) {
            true
        }
        assertTrue(refused)
    }
}
