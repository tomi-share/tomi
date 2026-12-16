package eu.shaffe.tomi.update

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.flow.MutableSharedFlow

/** Carries the answer of the system installer from [UpdateInstallReceiver] (instantiated by the system) to the backend. */
internal object InstallStatusBus {
    val results = MutableSharedFlow<InstallResult>(extraBufferCapacity = 8)

    /** The confirmation screen of the system installer, when it came while Tomi was not on screen (Android refuses to open it then). */
    @Volatile
    var pendingConfirmation: Intent? = null

    fun appIsVisible(): Boolean = ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)

    /** Shows the confirmation of the installer. Failing to is an install that failed. */
    fun showConfirmation(context: Context, confirm: Intent) {
        try {
            context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: Exception) {
            results.tryEmit(InstallResult.Failed)
        }
    }
}

/**
 * Receives the status of the install session of [GitHubUpdateBackend]. Not exported: only the PendingIntent of that session reaches it.
 * The system first asks for the person's confirmation (it hands over the intent of its own confirmation screen), then reports.
 */
class UpdateInstallReceiver : BroadcastReceiver() {
    // The intent in EXTRA_INTENT is the system installer's own, sent to this non-exported receiver through the PendingIntent that this
    // app created for its own session: it is not data from another app.
    @SuppressLint("UnsafeIntentLaunch")
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                when {
                    confirm == null -> InstallStatusBus.results.tryEmit(InstallResult.Failed)
                    InstallStatusBus.appIsVisible() -> InstallStatusBus.showConfirmation(context, confirm)
                    // Shown when the person comes back (GitHubUpdateBackend.resumeInstall).
                    else -> InstallStatusBus.pendingConfirmation = confirm
                }
            }
            PackageInstaller.STATUS_SUCCESS -> InstallStatusBus.results.tryEmit(InstallResult.Success)
            PackageInstaller.STATUS_FAILURE_ABORTED -> InstallStatusBus.results.tryEmit(InstallResult.Declined)
            else -> InstallStatusBus.results.tryEmit(InstallResult.Failed)
        }
    }
}
