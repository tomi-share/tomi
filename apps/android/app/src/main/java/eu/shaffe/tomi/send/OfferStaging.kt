package eu.shaffe.tomi.send

import eu.shaffe.tomi.core.OfferFile
import eu.shaffe.tomi.share.SharedStream
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException

/**
 * The files of an offer, copied to private storage: [skipped] are the streams that could not be copied, [unreadable] of them because they could not
 * be read at all (the others were over the limits).
 */
data class StagedOffer(val files: List<OfferFile>, val skipped: Int, val unreadable: Int = 0)

/**
 * Where an offer waits for the end of its undo window and for the background job that hands it to the core: the files and a manifest
 * ([OfferManifest]), under `cache/offer-staging/<draftId>/`, **sealed** ([StagingSeal]): no file, no name and no contact is in clear at rest.
 * Nothing of it is kept in the data of the job.
 */
interface OfferStaging {
    suspend fun stage(draftId: String, streams: List<SharedStream>): StagedOffer

    fun write(draftId: String, manifest: OfferManifest)

    /** The manifest, or null when there is none (the draft was undone, purged, or never staged) or it cannot be read. */
    fun read(draftId: String): OfferManifest?

    /**
     * The clear files of [files] (the ones [stage] returned), for the core to read: written under `<draft>/open/` and deleted with the draft by [delete],
     * which the caller does as soon as the core has them. Throws [IOException] or [GeneralSecurityException] when one cannot be opened.
     */
    fun open(draftId: String, files: List<OfferFile>): List<OfferFile>

    /** The files and the manifest are deleted. Idempotent. */
    fun delete(draftId: String)
}

/**
 * [OfferStaging] on the cache directory. The files are copied by [attachments], which must be a staging rooted at [FileAttachmentStaging.OFFER_ROOT]
 * (the same limits as an attachment: 25 MB a file, 100 MB in all), then **sealed at once** and the clear copy deleted: it exists for the time of the
 * copy only. A sealed file is `<index>.sealed` (no name on the disk) and the manifest `manifest.sealed`; an empty `started` file next to it says
 * that the job handed the offer to the core (read by the purge of the start-up, which has no use of the manifest). The draft ids are ours (UUIDs): an
 * id that is not a plain name is refused.
 */
class FileOfferStaging(
    private val cacheDir: File,
    private val attachments: AttachmentStaging,
    private val seal: StagingSeal,
) : OfferStaging {

    override suspend fun stage(draftId: String, streams: List<SharedStream>): StagedOffer {
        val staged = attachments.stage(draftId, streams)
        val dir = dirOf(draftId)
        try {
            val files = staged.attachments.mapIndexed { index, attachment ->
                val clear = File(attachment.path)
                val sealed = File(dir, "$index$SEALED")
                try {
                    seal.sealFile(clear, sealed, context(draftId, "file/$index"))
                } finally {
                    // The clear copy goes whether or not it could be sealed.
                    clear.delete()
                }
                OfferFile(path = sealed.absolutePath, name = attachment.name)
            }
            return StagedOffer(files, staged.skipped, staged.unreadable)
        } catch (e: Throwable) {
            // Nothing sealed is worth keeping without its manifest, and no clear file may stay.
            dir.deleteRecursively()
            throw e
        }
    }

    override fun write(draftId: String, manifest: OfferManifest) {
        val dir = dirOf(draftId).apply { mkdirs() }
        val target = File(dir, MANIFEST)
        // Written whole, then moved: a job that reads it while it is rewritten ("started") never sees half a file.
        val temp = File(dir, "$MANIFEST.tmp")
        temp.writeBytes(seal.sealBytes(manifest.encode().toByteArray(Charsets.UTF_8), context(draftId, "manifest")))
        if (!temp.renameTo(target)) {
            target.delete()
            if (!temp.renameTo(target)) throw IOException("manifest not written")
        }
        if (manifest.started) File(dir, STARTED).createNewFile()
    }

    override fun read(draftId: String): OfferManifest? {
        if (!SAFE_ID.matches(draftId)) return null
        val file = File(dirOf(draftId), MANIFEST)
        if (!file.isFile) return null
        return try {
            OfferManifest.decode(String(seal.openBytes(file.readBytes(), context(draftId, "manifest")), Charsets.UTF_8))
        } catch (_: IOException) {
            null
        } catch (_: GeneralSecurityException) {
            // Altered, or the key of the Keystore is gone: the files cannot be opened either, the draft is as good as none.
            null
        }
    }

    override fun open(draftId: String, files: List<OfferFile>): List<OfferFile> {
        require(SAFE_ID.matches(draftId)) { "not a draft id" }
        val dir = File(dirOf(draftId), OPEN).apply { mkdirs() }
        return files.mapIndexed { index, file ->
            val clear = File(dir, index.toString())
            seal.openFile(File(file.path), clear, context(draftId, "file/$index"))
            OfferFile(path = clear.absolutePath, name = file.name)
        }
    }

    override fun delete(draftId: String) {
        if (!SAFE_ID.matches(draftId)) return
        dirOf(draftId).deleteRecursively()
    }

    private fun dirOf(draftId: String): File {
        require(SAFE_ID.matches(draftId)) { "not a draft id" }
        return File(File(cacheDir, FileAttachmentStaging.OFFER_ROOT), draftId)
    }

    /** What binds a sealed part to its draft and its place: a part moved to another draft or slot does not open. */
    private fun context(draftId: String, part: String) = "$draftId/$part"

    internal companion object {
        const val MANIFEST = "manifest.sealed"

        /** An empty file: the job handed the offer to the core. */
        const val STARTED = "started"
        const val SEALED = ".sealed"
        const val OPEN = "open"
        private val SAFE_ID = Regex("[A-Za-z0-9-]{1,64}")
    }
}
