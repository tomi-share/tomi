package eu.shaffe.tomi.push

import android.content.Context
import androidx.work.CoroutineWorker
import androidx.work.Constraints
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.OutOfQuotaPolicy
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import eu.shaffe.tomi.TomiApplication
import kotlinx.coroutines.CancellationException

/**
 * What a wake-up does, whichever service brought it. It carries nothing: not an identifier, not a type, not a counter, and its content
 * (UnifiedPush bytes, FCM data) is never read, so there is nothing to log or to trust. The app synchronizes, and the notifications that
 * the new items deserve are the app's own ([eu.shaffe.tomi.notify.IncomingNotifier]): a hidden item never shows anything of itself.
 *
 * The sync runs in an expedited job rather than in the receiver: a receiver has a few seconds, the job its own process priority and time,
 * and a wake-up that comes while a sync runs is queued behind it, not lost.
 */
object PushWake {
    private const val WORK_NAME = "push_wake_sync"

    fun enqueue(context: Context) {
        val request = OneTimeWorkRequestBuilder<PushSyncWorker>()
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
            // Out of quota (many wake-ups in a row): it still runs, as an ordinary job.
            .setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST)
            .build()
        WorkManager.getInstance(context.applicationContext)
            .enqueueUniqueWork(WORK_NAME, ExistingWorkPolicy.APPEND_OR_REPLACE, request)
    }
}

/** Syncs once, with no screen. Never fails the job: the next wake-up, the doorbell or the cursor catch-up covers what this one missed. */
class PushSyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val container = (applicationContext as TomiApplication).awaitContainer() ?: return Result.success()
        try {
            container.syncAfterWake()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Offline, or the core refused: nothing to say, and nothing here is worth logging.
        }
        return Result.success()
    }
}
