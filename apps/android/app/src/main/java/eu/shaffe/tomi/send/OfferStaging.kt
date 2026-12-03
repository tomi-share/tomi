package eu.shaffe.tomi.send

import eu.shaffe.tomi.core.OfferFile
import eu.shaffe.tomi.share.SharedStream
import java.io.File
import java.io.IOException

/**
 * The files of an offer, copied to private storage: [skipped] are the streams that could not be copied, [unreadable] of them because they could not
 * be read at all (the others were over the limits).
 */
data class StagedOffer(val files: List<OfferFile>, val skipped: Int, val unreadable: Int = 0)

/**
 * Where an offer waits for the end of its undo window and for the background job that hands it to the core: the files and a manifest
 * ([OfferManifest]), under `cache/offer-staging/<draftId>/`. Nothing of it is kept in the data of the job.
 */
interface OfferStaging {
    suspend fun stage(draftId: String, streams: List<SharedStream>): StagedOffer

    fun write(draftId: String, manifest: OfferManifest)

    /** The manifest, or null when there is none (the draft was undone, purged, or never staged) or it cannot be read. */
    fun read(draftId: String): OfferManifest?

    /** The files and the manifest are deleted. Idempotent. */
    fun delete(draftId: String)
}

/**
 * [OfferStaging] on the cache directory. The files are copied by [attachments], which must be a staging rooted at [FileAttachmentStaging.OFFER_ROOT]
 * (the same limits as an attachment: 25 MB a file, 100 MB in all). The draft ids are ours (UUIDs): an id that is not a plain name is refused.
 */
class FileOfferStaging(private val cacheDir: File, private val attachments: AttachmentStaging) : OfferStaging {

    override suspend fun stage(draftId: String, streams: List<SharedStream>): StagedOffer {
        val staged = attachments.stage(draftId, streams)
        return StagedOffer(staged.attachments.map { OfferFile(path = it.path, name = it.name) }, staged.skipped, staged.unreadable)
    }

    override fun write(draftId: String, manifest: OfferManifest) {
        val dir = dirOf(draftId).apply { mkdirs() }
        val target = File(dir, MANIFEST)
        // Written whole, then moved: a job that reads it while it is rewritten ("started") never sees half a file.
        val temp = File(dir, "$MANIFEST.tmp")
        temp.writeText(manifest.encode(), Charsets.UTF_8)
        if (!temp.renameTo(target)) {
            target.delete()
            if (!temp.renameTo(target)) throw IOException("manifest not written")
        }
    }

    override fun read(draftId: String): OfferManifest? {
        if (!SAFE_ID.matches(draftId)) return null
        val file = File(dirOf(draftId), MANIFEST)
        if (!file.isFile) return null
        return try {
            OfferManifest.decode(file.readText(Charsets.UTF_8))
        } catch (_: IOException) {
            null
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

    internal companion object {
        const val MANIFEST = "manifest.json"
        private val SAFE_ID = Regex("[A-Za-z0-9-]{1,64}")
    }
}
