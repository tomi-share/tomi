package eu.shaffe.tomi.send

import android.os.SystemClock
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.OfferMessage
import eu.shaffe.tomi.share.SharedStream
import eu.shaffe.tomi.share.StreamPolicy
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.time.Duration
import java.util.UUID

/** Schedules and cancels the background job that hands a staged offer to the core (WorkManager in production). */
interface OfferScheduling {
    /**
     * Replaces any pending job for [draftId]. The job must not hand the offer over before [deadline] (it waits for the remaining time itself) and
     * runs once the network is available. It is given nothing but the id and the deadline: the rest is in the staging.
     */
    fun schedule(draftId: String, deadline: UndoDeadline)

    fun cancel(draftId: String)
}

/** What the screen keeps to offer "Undo" after a send to a contact. */
data class ContactSubmission(
    val id: String,
    val fileCount: Int,
    /** End of the undo window; the banner and the background job share it. */
    val deadline: UndoDeadline,
) {
    override fun toString(): String = "ContactSubmission(id=$id, fileCount=$fileCount)"
}

/** What the background job did with a staged offer. */
enum class OfferDispatch {
    /** The core took it: the offer is in the list of the sent offers (or its failure is published). */
    Handed,

    /** The core refused it ([ContactSendOutcomes] says why), or could not be called. */
    Failed,

    /** There is nothing staged under this id: it was undone or purged. Nothing happens, and nothing is told. */
    Gone,

    /** The offer was already handed to the core (a stopped job that runs again): never twice. */
    AlreadyStarted,
}

/**
 * Sending to a contact from the send screens (a message, files, or both): stage the files and the message, then let a background job hand them to
 * the core after the undo window.
 * The core does the work (consent, limits, encryption, upload, resume); this keeps the files until it has read them.
 *
 * - The checks here ([precheck]) are HINTS to say "too large" before copying anything. The core enforces the same limits.
 * - Hidden content goes along as such ([OfferManifest.secret]) up to the core, which sends it hidden or not at all. The screen asked first: a
 *   confirmation with the name of the contact, then a fresh authentication. It waits sealed, like everything staged here.
 * - The staging is `cache/offer-staging/<draftId>/` with a manifest ([OfferManifest]); nothing goes into the data of the job (WorkManager keeps
 *   it in a plain SQLite database), which only has the draft id and the deadline.
 * - Undo before the deadline stops the job and deletes the staging. After it the offer is the core's: the person withdraws it from its card.
 * - The core marks the contact as used itself ([ContactsCore.sendOffer]): nothing here touches "recent".
 */
class ContactOfferCoordinator(
    private val contacts: ContactsCore,
    private val scheduler: OfferScheduling,
    private val staging: OfferStaging,
    private val outcomes: ContactSendOutcomes,
    /** Monotonic real-time clock in ms; replaced in tests. */
    private val elapsedRealtimeMs: () -> Long = { SystemClock.elapsedRealtime() },
    private val newId: () -> String = { UUID.randomUUID().toString() },
    /** Where the disk work runs; replaced in tests. */
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    /** "Check started, then act" of [cancel] and of [dispatch] are each one step under it. */
    private val lock = Mutex()

    /**
     * Stages [streams] and [message] for [peer] and schedules the job. [keepSecs] is the suggested keep time (see
     * [eu.shaffe.tomi.share.ExpiryPolicy.keepSecs]). [secret]: whether the content is hidden, as the screen
     * knows it: it is then sent hidden. A [ContactException] ([ContactFailure.TooLarge], [ContactFailure.FileInvalid]) says why nothing
     * was staged; anything else is an I/O failure. Nothing stays behind when it throws.
     */
    suspend fun submit(
        peer: String,
        streams: List<SharedStream>,
        keepSecs: Long?,
        undoWindowMs: Long = SendCoordinator.UNDO_WINDOW_MS,
        message: OfferMessage = OfferMessage.NONE,
        secret: Boolean,
    ): ContactSubmission {
        precheck(streams)?.let { throw ContactException(it) }
        val id = newId()
        try {
            val staged = staging.stage(id, streams)
            // A file that could not be copied is never dropped quietly: an offer is what the person chose, all of it or nothing. One that
            // cannot be read is not "too large": the message says so.
            if (staged.skipped > 0) {
                throw ContactException(if (staged.skipped > staged.unreadable) ContactFailure.TooLarge else ContactFailure.FileInvalid)
            }
            if (staged.files.isEmpty() && message.isEmpty) throw ContactException(ContactFailure.FileInvalid)
            io { staging.write(id, OfferManifest(peer = peer, keepSecs = keepSecs, files = staged.files, message = message, secret = secret)) }
            val deadline = UndoDeadline.startingAt(elapsedRealtimeMs(), undoWindowMs)
            scheduler.schedule(id, deadline)
            return ContactSubmission(id, staged.files.size, deadline)
        } catch (e: Throwable) {
            io { staging.delete(id) }
            throw e
        }
    }

    /**
     * Undo. Before the deadline nothing was handed to the core: the job is stopped and the staging deleted. After it the offer belongs to the core
     * ([CancelOutcome.TooLate]), and the person takes it back with "Withdraw" on its card. The deadline is not the whole answer: a job that runs
     * at the very edge may already have marked the offer as handed over ([OfferManifest.started]), and then it is too late whatever the clock says.
     * [lock] makes "check started, then delete" here and "check started, then mark" in [dispatch] one step each, so exactly one of them wins.
     */
    suspend fun cancel(submission: ContactSubmission): CancelOutcome {
        if (submission.deadline.isOver(elapsedRealtimeMs())) return CancelOutcome.TooLate
        return lock.withLock {
            // No manifest: the job already handed the offer over (and deleted its staging), or it was cancelled before. Either way
            // there is nothing left to take back here, and "cancelled" would be a lie.
            val manifest = io { staging.read(submission.id) }
            if (manifest == null || manifest.started) {
                CancelOutcome.TooLate
            } else {
                scheduler.cancel(submission.id)
                io { staging.delete(submission.id) }
                CancelOutcome.Cancelled
            }
        }
    }

    /**
     * What the background job does once the undo window is over: reads the manifest and hands the offer to the core. A failure is published
     * ([ContactSendOutcomes]) and the staging is deleted, whatever the outcome.
     *
     * All of it runs to its end even when the job is stopped ([NonCancellable]): the core already runs a send that was handed to it, so stopping
     * here would only leave the clear copies of the files behind, with the offer handed over and its manifest marked [OfferManifest.started].
     * A stopped job that runs again finds nothing ([OfferDispatch.Gone]), or the marker ([OfferDispatch.AlreadyStarted]) if it was stopped by the
     * process dying; the purge of the next start deletes such a draft whatever its age ([FileAttachmentStaging.purgeAll]).
     */
    suspend fun dispatch(draftId: String): OfferDispatch = withContext(NonCancellable) {
        val manifest = lock.withLock {
            val read = staging.read(draftId) ?: return@withContext OfferDispatch.Gone
            if (read.started) return@withContext OfferDispatch.AlreadyStarted
            // Before the call, so that a job run again never sends a second offer (and Undo, in [cancel], sees that it is too late).
            try {
                staging.write(draftId, read.copy(started = true))
            } catch (_: java.io.IOException) {
                // The marker cannot be written: nothing is sent (it could not be told apart from a second run), and the person is told.
                outcomes.publish(ContactFailure.Unexpected)
                staging.delete(draftId)
                return@withContext OfferDispatch.Failed
            }
            read
        }
        var outcome = OfferDispatch.Handed
        try {
            // The files wait sealed: they are opened for the core only now, and go with the staging right after (the `delete` below).
            val clear = io { staging.open(draftId, manifest.files) }
            contacts.sendOffer(manifest.peer, clear, manifest.keepSecs?.let(Duration::ofSeconds), manifest.message, secret = manifest.secret)
        } catch (e: ContactException) {
            outcomes.publish(e.reason)
            outcome = OfferDispatch.Failed
        } catch (_: Exception) {
            outcomes.publish(ContactFailure.Unexpected)
            outcome = OfferDispatch.Failed
        }
        staging.delete(draftId)
        outcome
    }

    /** The staging of [draftId] is deleted (the device left its space before the job ran). Idempotent. */
    suspend fun discard(draftId: String) {
        io { staging.delete(draftId) }
    }

    /** Disk work off the thread of the caller, and finished even when the caller is cancelled (a half-deleted staging is a clear copy left behind). */
    private suspend fun <T> io(block: () -> T): T = withContext(ioDispatcher + NonCancellable) { block() }

    companion object {
        /** Files an offer carries (`spec/contacts-v1.md` 6.1): as many as an item, what the screens take ([StreamPolicy.MAX_STREAMS]). */
        const val MAX_FILES = StreamPolicy.MAX_STREAMS

        /**
         * A hint: [ContactFailure.TooLarge] when [streams] are more than 32, one of them is declared above 25 MiB or together above 100 MiB.
         * A size the provider did not declare is not guessed; the staging and the core check the real bytes. The message has the limit of an
         * item (1 MiB in all), which the core enforces, as for the person's own devices.
         */
        fun precheck(streams: List<SharedStream>): ContactFailure? {
            if (streams.size > MAX_FILES) return ContactFailure.TooLarge
            var total = 0L
            for (stream in streams) {
                val size = stream.size ?: continue
                if (size > StreamPolicy.MAX_OFFER_FILE_BYTES) return ContactFailure.TooLarge
                total += size
                if (total > StreamPolicy.MAX_ITEM_BYTES) return ContactFailure.TooLarge
            }
            return null
        }
    }
}
