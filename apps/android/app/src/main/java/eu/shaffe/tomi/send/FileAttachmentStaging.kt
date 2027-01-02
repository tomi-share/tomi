package eu.shaffe.tomi.send

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import eu.shaffe.tomi.core.AttachmentUris
import eu.shaffe.tomi.core.DraftAttachment
import eu.shaffe.tomi.share.SharedStream
import eu.shaffe.tomi.share.StreamPolicy
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException

/**
 * Copies shared content to `cache/<root>/<draftId>/` with the attachment size limits
 * (the largest file of the space, 25 MB for an offer; 100 MB per item). Files over the limit are skipped, the others are kept. [root] is [ROOT] (`outgoing`, the items sent to
 * the person's own devices) or [OFFER_ROOT] (`offer-staging`, the files offered to a contact).
 */
class FileAttachmentStaging(private val context: Context, private val root: String = ROOT) : AttachmentStaging {

    override suspend fun stage(draftId: String, streams: List<SharedStream>): StagedAttachments =
        withContext(Dispatchers.IO) {
            if (streams.isEmpty()) return@withContext StagedAttachments(emptyList(), 0)
            val dir = File(File(context.cacheDir, root), draftId).apply { mkdirs() }
            val staged = mutableListOf<DraftAttachment>()
            var skipped = 0
            var unreadable = 0
            var total = 0L
            val maxFile = if (root == OFFER_ROOT) StreamPolicy.MAX_OFFER_FILE_BYTES else StreamPolicy.maxFileBytes
            streams.forEachIndexed { index, stream ->
                val declared = stream.size
                if (declared != null && (declared > maxFile || total + declared > StreamPolicy.MAX_ITEM_BYTES)) {
                    skipped++
                    return@forEachIndexed
                }
                val raw = stream.name ?: Uri.parse(stream.uri).lastPathSegment ?: "file-$index"
                // Two names: a strict one for the staged copy on this device, and the file's own name for the other devices
                // (cleaned of separators and reserved characters only). The strict one dropped apostrophes, brackets, `&`...:
                // "Capture d'écran.png" arrived everywhere as "Capture décran.png".
                val name = safeName(raw)
                val shownName = AttachmentUris.cleanName(raw.substringAfterLast('/').substringAfterLast('\\')) ?: name
                val target = File(dir, "$index-$name")
                val copied = try {
                    copyBounded(stream.uri, target, maxFile.coerceAtMost(StreamPolicy.MAX_ITEM_BYTES - total))
                } catch (_: IOException) {
                    UNREADABLE
                } catch (_: SecurityException) {
                    UNREADABLE
                }
                if (copied < 0) {
                    target.delete()
                    skipped++
                    if (copied == UNREADABLE) unreadable++
                } else {
                    total += copied
                    staged += DraftAttachment(target.absolutePath, shownName, stream.mime ?: "application/octet-stream", copied)
                }
            }
            StagedAttachments(staged, skipped, unreadable)
        }

    override fun cleanup(draftId: String) {
        File(File(context.cacheDir, root), draftId).deleteRecursively()
    }

    /** Returns the number of bytes copied, [UNREADABLE] if the source cannot be read, or [TOO_LARGE] if it is larger than [limit]. */
    private fun copyBounded(uri: String, target: File, limit: Long): Long {
        val input = context.contentResolver.openInputStream(Uri.parse(uri)) ?: return UNREADABLE
        input.use { source ->
            target.outputStream().use { sink ->
                val buffer = ByteArray(BUFFER_SIZE)
                var copied = 0L
                while (true) {
                    val read = source.read(buffer)
                    if (read < 0) break
                    copied += read
                    if (copied > limit) return TOO_LARGE
                    sink.write(buffer, 0, read)
                }
                return copied
            }
        }
    }

    private fun safeName(raw: String): String {
        val base = raw.substringAfterLast('/').substringAfterLast('\\')
        val cleaned = base.filter { it.isLetterOrDigit() || it in "._- ()" }.trim().trim('.')
        return cleaned.take(MAX_NAME).ifEmpty { "file" }
    }

    internal companion object {
        /** Directory of `cacheDir` that holds the staged copies; emptied when the device leaves its space. */
        const val ROOT = "outgoing"

        /**
         * Directory of `cacheDir` that holds the files offered to a contact while they wait for the end of the undo window and for their job.
         * Emptied when the device leaves its space.
         */
        const val OFFER_ROOT = "offer-staging"

        /**
         * How long an offer may wait in [OFFER_ROOT] (the job runs when the network is back): a draft younger than this survives the purge of the
         * start-up, so that a job that was queued before the process died still finds its files.
         */
        const val OFFER_MAX_AGE_MS = 24L * 60 * 60 * 1000

        /**
         * Deletes the staged copies left by a process that died. They are clear copies of what the user shared (a secret's file included) and are
         * normally removed at the end of the send; one left behind must not stay. Called at start-up, before anything stages.
         * [ROOT] is emptied (its send is done in the same process, or the item was queued with its own copy). In [OFFER_ROOT]:
         * - a draft whose job already handed it to the core (`started`) goes whatever its age: the core has its own copy, and a job that stopped
         *   there must not leave a clear copy behind (this runs before the container exists, so nothing is still reading it);
         * - a draft with no readable manifest was never scheduled: it goes;
         * - a draft that was not handed over yet is kept while it is younger than [OFFER_MAX_AGE_MS], because the job that sends it is persistent,
         *   and goes after.
         * Returns how many drafts that were NOT handed over were deleted: files the person chose that will not be sent (told once, see
         * [ContactSendOutcomes.publishInterrupted]).
         */
        fun purgeAll(cacheDir: File, nowMs: Long = System.currentTimeMillis()): Int {
            File(cacheDir, ROOT).deleteRecursively()
            val offers = File(cacheDir, OFFER_ROOT).listFiles() ?: return 0
            var lost = 0
            for (draft in offers) {
                // The manifest is sealed: the purge does not open it (it has no use of it), it only looks for it and for the "started" mark.
                val scheduled = draft.isDirectory && File(draft, FileOfferStaging.MANIFEST).isFile
                when {
                    !scheduled || File(draft, FileOfferStaging.STARTED).isFile -> draft.deleteRecursively()
                    nowMs - draft.lastModified() >= OFFER_MAX_AGE_MS -> {
                        draft.deleteRecursively()
                        lost++
                    }
                }
            }
            return lost
        }

        /** Deletes every staged offer, whatever its age (the device left its space). */
        fun wipeOffers(cacheDir: File) {
            File(cacheDir, OFFER_ROOT).deleteRecursively()
        }

        private const val BUFFER_SIZE = 64 * 1024
        private const val UNREADABLE = -1L
        private const val TOO_LARGE = -2L
        const val MAX_NAME = 120
    }
}

/** Reads display name and size of a content URI offered by another app. */
internal fun readStreamMetadata(context: Context, uri: Uri): SharedStream {
    val resolver = context.contentResolver
    var name: String? = null
    var size: Long? = null
    try {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (nameIndex >= 0 && !cursor.isNull(nameIndex)) name = cursor.getString(nameIndex)
                if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) size = cursor.getLong(sizeIndex)
            }
        }
    } catch (_: RuntimeException) {
        // A misbehaving provider must not break the share: keep going without metadata.
    }
    return SharedStream(uri.toString(), resolver.getType(uri), name, size)
}
