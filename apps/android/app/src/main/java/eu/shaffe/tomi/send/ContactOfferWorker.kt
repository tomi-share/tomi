package eu.shaffe.tomi.send

import android.content.Context
import android.os.SystemClock
import androidx.work.CoroutineWorker
import androidx.work.Constraints
import androidx.work.Data
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.OutOfQuotaPolicy
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import eu.shaffe.tomi.TomiApplication
import kotlinx.coroutines.delay

/**
 * The whole input of the background job of an offer: its draft id and the end of the undo window. NOTHING ELSE goes into it: WorkManager keeps
 * the input of a job in a plain SQLite database, and who the offer is for, how long to keep it and the names of the files are in the manifest
 * of the staging ([OfferManifest]).
 */
class OfferWorkInput(val draftId: String, val deadline: UndoDeadline?) {
    /** The input as the plain values WorkManager stores. */
    fun toMap(): Map<String, Any> = buildMap {
        put(KEY_DRAFT_ID, draftId)
        if (deadline != null) {
            put(KEY_DEADLINE_ELAPSED_MS, deadline.atElapsedMs)
            put(KEY_WINDOW_MS, deadline.windowMs)
        }
    }

    companion object {
        const val KEY_DRAFT_ID = "draft_id"
        const val KEY_DEADLINE_ELAPSED_MS = "deadline_elapsed_ms"
        const val KEY_WINDOW_MS = "window_ms"

        /** Every key a job input may have. */
        val KEYS: Set<String> = setOf(KEY_DRAFT_ID, KEY_DEADLINE_ELAPSED_MS, KEY_WINDOW_MS)

        fun fromMap(values: Map<String, Any?>): OfferWorkInput? {
            val draftId = values[KEY_DRAFT_ID] as? String ?: return null
            val at = values[KEY_DEADLINE_ELAPSED_MS] as? Long
            val window = values[KEY_WINDOW_MS] as? Long
            return OfferWorkInput(draftId, if (at != null && window != null) UndoDeadline(at, window) else null)
        }
    }
}

/** Durable queue of the offers to hand to the core: runs when the network is available, after the undo window. */
class WorkManagerOfferScheduler(context: Context) : OfferScheduling {
    private val workManager = WorkManager.getInstance(context)

    override fun schedule(draftId: String, deadline: UndoDeadline) {
        val data = Data.Builder().putAll(OfferWorkInput(draftId, deadline).toMap()).build()
        val request = OneTimeWorkRequestBuilder<ContactOfferWorker>()
            .setInputData(data)
            // Expedited, as a send to the person's own devices (WorkManagerSendScheduler): no initial delay, the worker waits out the window.
            .setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST)
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
            .addTag(TAG)
            .build()
        workManager.enqueueUniqueWork(uniqueName(draftId), ExistingWorkPolicy.REPLACE, request)
    }

    override fun cancel(draftId: String) {
        workManager.cancelUniqueWork(uniqueName(draftId))
    }

    companion object {
        /** Every offer job. */
        private const val TAG = "offer"

        fun uniqueName(draftId: String) = "offer-$draftId"

        /** The device left its space: no offer can be sent any more. */
        fun cancelAll(context: Context) {
            WorkManager.getInstance(context).cancelAllWorkByTag(TAG)
        }
    }
}

/**
 * Hands one staged offer to the core, once the undo window is over ([ContactOfferCoordinator.dispatch]). It does not retry: the core runs the
 * upload to its end and, when the network fails, resumes it at the next sync; a failure that leaves nothing behind is told to the person by the
 * feed ([ContactSendOutcomes]) and the person sends again.
 */
class ContactOfferWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val input = OfferWorkInput.fromMap(inputData.keyValueMap) ?: return Result.failure()
        // The job starts at once: wait out the undo window here, on the same real-time deadline
        // as the banner. Ignored when absent or stale (a reboot).
        val wait = input.deadline?.waitBeforeDispatchMs(SystemClock.elapsedRealtime()) ?: 0L
        if (wait > 0L) delay(wait)
        // The core opens off the main thread, and a job can be the first thing that runs in a new process. Unreadable data: nothing can be sent;
        // the staging stays until the next purge.
        val container = (applicationContext as TomiApplication).awaitContainer() ?: return Result.failure()
        if (!container.core.isPaired.value) {
            // Left the space meanwhile: the staged files are not sent, and not kept.
            container.contactOffers.discard(input.draftId)
            return Result.success()
        }
        container.contactOffers.dispatch(input.draftId)
        return Result.success()
    }
}
