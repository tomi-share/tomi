package eu.shaffe.tomi.send

import eu.shaffe.tomi.security.KeyWrapper
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.PushbackInputStream
import java.security.GeneralSecurityException

/**
 * Seals what waits in `cache/offer-staging/` (the files offered to a contact and their manifest) under the key of the device, so that no
 * file, name or contact of a pending offer is ever **in clear at rest** (`AGENTS.md` rule 3).
 *
 * Nothing here is a primitive: the sealing is [KeyWrapper] (the Android Keystore's AES-GCM; a key that never leaves the secure hardware, and
 * that the core's own wrap key already uses). A file is cut in chunks of [CHUNK_BYTES], each sealed alone; a chunk is bound by its AAD to
 * the draft (`context`), to its place in the file and to whether it is the last one, so a chunk moved, repeated, dropped or a file cut at a
 * chunk boundary fails to open. A file is never read whole in memory.
 *
 * File layout: a list of records `u32be length || sealed chunk`, the last one flagged in its AAD. An empty file is one record of an empty chunk.
 */
class StagingSeal(private val wrapper: KeyWrapper) {

    /** A small part (the manifest) in one piece. */
    fun sealBytes(plain: ByteArray, context: String): ByteArray = wrapper.seal(plain, aad(context, 0, last = true))

    /** Throws [GeneralSecurityException] when [sealed] was altered, belongs to another draft or part, or the key is gone. */
    fun openBytes(sealed: ByteArray, context: String): ByteArray = wrapper.open(sealed, aad(context, 0, last = true))

    /** Seals [source] into [target] and returns how many bytes of [source] it held. [target] is deleted if anything fails. */
    fun sealFile(source: File, target: File, context: String): Long {
        try {
            source.inputStream().buffered(CHUNK_BYTES).use { input ->
                DataOutputStream(target.outputStream().buffered()).use { out ->
                    var total = 0L
                    var index = 0L
                    var current = readChunk(input)
                    while (true) {
                        // One chunk ahead: a chunk is the last one when it is short or when nothing follows it.
                        val next = if (current.size == CHUNK_BYTES) readChunk(input) else null
                        val last = next == null || next.isEmpty()
                        val sealed = wrapper.seal(current, aad(context, index, last))
                        out.writeInt(sealed.size)
                        out.write(sealed)
                        total += current.size
                        index++
                        if (last) return total
                        current = next!!
                    }
                }
            }
        } catch (e: Throwable) {
            target.delete()
            throw e
        }
    }

    private fun readChunk(input: InputStream): ByteArray {
        val buffer = ByteArray(CHUNK_BYTES)
        var filled = 0
        while (filled < CHUNK_BYTES) {
            val read = input.read(buffer, filled, CHUNK_BYTES - filled)
            if (read < 0) break
            filled += read
        }
        return if (filled == CHUNK_BYTES) buffer else buffer.copyOf(filled)
    }

    /**
     * Opens [source] into [target] (a clear file, which the caller deletes as soon as it is used). Throws [GeneralSecurityException] for a file that
     * was altered, cut or moved, [IOException] when it cannot be read. [target] is deleted if anything fails.
     */
    fun openFile(source: File, target: File, context: String) {
        try {
            val pushback = PushbackInputStream(source.inputStream().buffered(), 1)
            DataInputStream(pushback).use { input ->
                target.outputStream().buffered().use { out ->
                    var index = 0L
                    while (true) {
                        val size = try {
                            input.readInt()
                        } catch (_: EOFException) {
                            // The file ended with no chunk flagged as the last one: it was cut.
                            throw GeneralSecurityException("sealed file cut short")
                        }
                        if (size < 0 || size > CHUNK_BYTES + MAX_OVERHEAD_BYTES) throw GeneralSecurityException("not a sealed chunk")
                        val sealed = ByteArray(size).also(input::readFully)
                        val following = pushback.read()
                        if (following >= 0) pushback.unread(following)
                        val last = following < 0
                        out.write(wrapper.open(sealed, aad(context, index, last)))
                        index++
                        if (last) return
                    }
                }
            }
        } catch (e: Throwable) {
            target.delete()
            throw e
        }
    }

    private fun aad(context: String, index: Long, last: Boolean): ByteArray {
        val head = "$LABEL\u0000$context\u0000".toByteArray(Charsets.UTF_8)
        val tail = ByteArray(Long.SIZE_BYTES + 1)
        for (i in 0 until Long.SIZE_BYTES) tail[i] = (index ushr (8 * (Long.SIZE_BYTES - 1 - i))).toByte()
        tail[Long.SIZE_BYTES] = if (last) 1 else 0
        return head + tail
    }

    companion object {
        const val CHUNK_BYTES = 64 * 1024

        /** More than any AEAD adds to a chunk (IV, tag): a record longer than a chunk plus this is not ours. */
        private const val MAX_OVERHEAD_BYTES = 256
        private const val LABEL = "tomi/offer-staging/v1"
    }
}
