package eu.shaffe.tomi.send

import android.os.SystemClock
import eu.shaffe.tomi.core.DraftAttachment
import eu.shaffe.tomi.core.TomiCore
import eu.shaffe.tomi.share.ExpiryChoice
import eu.shaffe.tomi.share.OutgoingDraftFactory
import eu.shaffe.tomi.share.ParsedShare
import eu.shaffe.tomi.share.SharedStream
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import java.time.Clock
import java.util.UUID

/** Schedules and cancels the background dispatch of a queued item (WorkManager in production). */
interface SendScheduling {
    /**
     * Replaces any pending dispatch for [itemId]. The job must not push the item before [deadline] (it waits for the
     * remaining time itself) and runs once the network is available.
     */
    fun schedule(itemId: String, deadline: UndoDeadline)

    /** Schedules a dispatch only if none is pending (used to resume after a restart). */
    fun ensureScheduled(itemId: String)

    fun cancel(itemId: String)
}

/** [skipped] files were left out; [unreadable] of them could not be read at all (the others were over the limits). */
data class StagedAttachments(val attachments: List<DraftAttachment>, val skipped: Int, val unreadable: Int = 0)

/** The share held only files and none of them could be kept ([skipped] of them): there is nothing to send. */
class NothingLeftToSend(val skipped: Int) : java.io.IOException("every file was skipped")

/** Copies shared streams to private storage so the core can read them from a plain path. */
interface AttachmentStaging {
    suspend fun stage(draftId: String, streams: List<SharedStream>): StagedAttachments
    fun cleanup(draftId: String)
}

/** What the UI needs to keep to offer "Undo" and "Options" after a send. */
data class Submission(
    val id: String,
    val parsed: ParsedShare,
    val secret: Boolean,
    val expiry: ExpiryChoice,
    val skippedFiles: Int,
    /** End of the undo window; the banner and the background job share it. */
    val deadline: UndoDeadline,
)

/** Result of an undo. */
enum class CancelOutcome {
    /** The item had not left the device: it is gone and the draft can be edited again. */
    Cancelled,

    /** The item already left (or is leaving): nothing was deleted, the user must be told. */
    TooLate,
}

/**
 * Single entry point for sending: stage files, hand the draft to the core's outbox, then schedule the real
 * dispatch after the undo window. Used by the share target, the compose screen and the tile.
 */
class SendCoordinator(
    private val core: TomiCore,
    private val scheduler: SendScheduling,
    private val staging: AttachmentStaging,
    private val clock: Clock = Clock.systemUTC(),
    /** Monotonic real-time clock in ms; replaced in tests. */
    private val elapsedRealtimeMs: () -> Long = { SystemClock.elapsedRealtime() },
    private val newId: () -> String = { UUID.randomUUID().toString() },
) {
    suspend fun submit(
        parsed: ParsedShare,
        secret: Boolean,
        expiry: ExpiryChoice,
        undoWindowMs: Long = UNDO_WINDOW_MS,
    ): Submission {
        val id = newId()
        try {
            val staged = staging.stage(id, parsed.streams)
            // With the files the share held beyond the limit of one item, which were never staged.
            val skipped = staged.skipped + parsed.droppedStreams
            // Every file was skipped (too large, unreadable) and there is nothing else: an empty item must not be sent to every
            // device under a "Sent" banner. The send fails, and what the user prepared is kept.
            if (parsed.streams.isNotEmpty() && staged.attachments.isEmpty() && parsed.text == null && parsed.url == null) {
                throw NothingLeftToSend(skipped)
            }
            val draft = OutgoingDraftFactory.create(id, parsed, staged.attachments, secret, expiry, clock.instant())
            // In one piece: the screen may close while the core encrypts the files, and an item queued with no job would only leave at the
            // next opening of the app.
            val deadline = withContext(NonCancellable) {
                // The core keeps the item for the window as well: a sync that comes before the scheduled dispatch must not send it.
                core.enqueue(draft, undoWindowMs)
                UndoDeadline.startingAt(elapsedRealtimeMs(), undoWindowMs).also { scheduler.schedule(id, it) }
            }
            return Submission(id, parsed, secret, expiry, skipped, deadline)
        } finally {
            // The core has consumed the files when enqueue returns (or enqueue failed): drop our copies.
            staging.cleanup(id)
        }
    }

    /**
     * Undo. Only the core knows whether the item already left, so it decides, atomically ([TomiCore.cancelIfQueued]).
     * The scheduled job is stopped only once the item is really cancelled. If it is too late, nothing is deleted:
     * the item stays in the feed, where the user can delete it everywhere.
     */
    suspend fun cancel(submission: Submission): CancelOutcome {
        if (!core.cancelIfQueued(submission.id)) return CancelOutcome.TooLate
        scheduler.cancel(submission.id)
        return CancelOutcome.Cancelled
    }

    companion object {
        const val UNDO_WINDOW_MS = 3_000L
    }
}
