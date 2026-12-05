package eu.shaffe.tomi.send

import eu.shaffe.tomi.core.OfferFile
import eu.shaffe.tomi.share.SharedStream
import java.io.IOException

/** The staging of an offer in memory: the files "copied" are records, the manifest is the real text of `manifest.json`. For the tests of the screens too. */
class MemoryOfferStaging : OfferStaging {
    val dirs = linkedMapOf<String, MutableMap<String, String>>()

    /** The first streams that are not copied (unreadable, or over the limits), as the real staging skips them. */
    var skip = 0

    /** How many of the skipped streams could not be read at all (the others were over the limits). */
    var unreadable = 0
    var failWrites = false

    /** How many times [stage] was called. */
    var stageCalls = 0

    /** While set, [stage] waits for it: the files are being copied (a test completes it to end the staging). */
    var stageGate: kotlinx.coroutines.CompletableDeferred<Unit>? = null

    override suspend fun stage(draftId: String, streams: List<SharedStream>): StagedOffer {
        stageCalls++
        stageGate?.await()
        val dir = dirs.getOrPut(draftId) { linkedMapOf() }
        val staged = streams.drop(skip).mapIndexed { i, s ->
            val path = "/cache/offer-staging/$draftId/$i-${s.name}"
            dir[path] = "bytes"
            OfferFile(path, s.name ?: "file")
        }
        return StagedOffer(staged, skip.coerceAtMost(streams.size), unreadable.coerceAtMost(skip))
    }

    override fun write(draftId: String, manifest: OfferManifest) {
        if (failWrites) throw IOException("disk full")
        dirs.getOrPut(draftId) { linkedMapOf() }["manifest.json"] = manifest.encode()
    }

    override fun read(draftId: String): OfferManifest? = dirs[draftId]?.get("manifest.json")?.let(OfferManifest::decode)

    /** The files as they are: the fake keeps no bytes to open. */
    override fun open(draftId: String, files: List<OfferFile>): List<OfferFile> = files

    override fun delete(draftId: String) {
        dirs.remove(draftId)
    }
}

/** What the background job of an offer was asked to do. */
class RecordingOfferScheduler : OfferScheduling {
    val scheduled = mutableListOf<Pair<String, UndoDeadline>>()
    val cancelled = mutableListOf<String>()

    override fun schedule(draftId: String, deadline: UndoDeadline) {
        scheduled += draftId to deadline
    }

    override fun cancel(draftId: String) {
        cancelled += draftId
    }
}
