package eu.shaffe.tomi.update

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

/** What the person chose and what the last look found out; kept by [eu.shaffe.tomi.UserPrefs]. */
interface UpdatePrefs {
    var enabled: Boolean
    var lastAttemptMs: Long
    var lastAttemptOk: Boolean
}

/** Where the update stands. Everything but [Idle] is about [manifest]; nothing happens without the person tapping "Install". */
sealed interface UpdateState {
    data object Idle : UpdateState

    sealed interface WithManifest : UpdateState {
        val manifest: UpdateManifest
    }

    /** A newer version exists. */
    data class Available(override val manifest: UpdateManifest) : WithManifest

    /** The person wants it, but Android does not yet let Tomi install packages: the settings screen is offered, then "Install" again. */
    data class NeedsPermission(override val manifest: UpdateManifest) : WithManifest

    data class Downloading(override val manifest: UpdateManifest, val bytes: Long) : WithManifest {
        /** 0..1, the size being the one the manifest announced (and the download refuses to exceed). */
        val fraction: Float get() = (bytes.toFloat() / manifest.size).coerceIn(0f, 1f)
    }

    data class Verifying(override val manifest: UpdateManifest) : WithManifest

    /** Downloaded and checked, the system installer was shown and the person declined: "Install" asks it again, without downloading. */
    data class ReadyToInstall(override val manifest: UpdateManifest) : WithManifest

    /** Handed to the system installer, which waits for the person's confirmation. */
    data class Installing(override val manifest: UpdateManifest) : WithManifest

    data class Failed(override val manifest: UpdateManifest, val error: UpdateError) : WithManifest
}

/** The outcome of the last look for an update (the Updates screen); independent of [UpdateState], which is about one version. */
enum class CheckStatus { Idle, Checking, UpToDate, UpdateAvailable, Failed }

/**
 * The state machine of the update. It looks for a newer release at most once a day (and when asked), and goes on only when the
 * person taps "Install": download, verification ([UpdateVerifier]), then the system installer, which asks for its own confirmation.
 * A failed look is quiet (the next one is an hour later, see [UpdatePolicy]); a failed install is said once, in the banner.
 * No notification, no background job: it only works while the app runs. Nothing is logged.
 */
class UpdateController(
    private val backend: UpdateBackend,
    private val prefs: UpdatePrefs,
    private val scope: CoroutineScope,
    private val nowMs: () -> Long,
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state: StateFlow<UpdateState> = mutableState.asStateFlow()

    private val mutableCheck = MutableStateFlow(CheckStatus.Idle)
    val check: StateFlow<CheckStatus> = mutableCheck.asStateFlow()

    private val mutableEnabled = MutableStateFlow(prefs.enabled)
    val enabled: StateFlow<Boolean> = mutableEnabled.asStateFlow()

    private val mutableLastAttempt = MutableStateFlow(prefs.lastAttemptMs)

    /** Time of the last look (0 = never), whatever its outcome. */
    val lastAttemptMs: StateFlow<Long> = mutableLastAttempt.asStateFlow()

    /** "Later": the version whose offer was put away. Not stored: it is back at the next look (or the next start). */
    private val dismissedCode = MutableStateFlow<Long?>(null)

    /** What the feed shows: [state] without an offer that was put away. */
    val banner: StateFlow<UpdateState> = combine(mutableState, dismissedCode) { state, dismissed ->
        if (state is UpdateState.Available || state is UpdateState.NeedsPermission || state is UpdateState.ReadyToInstall) {
            if ((state as UpdateState.WithManifest).manifest.versionCode == dismissed) UpdateState.Idle else state
        } else {
            state
        }
    }.stateIn(scope, SharingStarted.Eagerly, UpdateState.Idle)

    val installed: InstalledApp get() = backend.installed

    @Volatile
    private var downloaded: DownloadedUpdate? = null
    @Volatile
    private var job: Job? = null

    init {
        // A file left by a process that died, an install that was never confirmed: nothing keeps it.
        backend.discard(null)
        scope.launch { backend.installResults.collect(::onInstallResult) }
    }

    fun setEnabled(value: Boolean) {
        prefs.enabled = value
        mutableEnabled.value = value
    }

    /** The app came to the foreground. */
    fun onForeground() {
        val state = mutableState.value
        // Back from the system screen where the installation was allowed: "Install" is offered again.
        if (state is UpdateState.NeedsPermission && backend.canInstall()) mutableState.value = UpdateState.Available(state.manifest)
        if (state is UpdateState.Installing) backend.resumeInstall()
        if (UpdatePolicy.isDue(prefs.enabled, nowMs(), prefs.lastAttemptMs, prefs.lastAttemptOk)) checkNow()
    }

    /** Looks for a newer release now, whatever the switch says (it is the person asking) and the time of the last look. */
    fun checkNow() {
        // An offer that was put away comes back with the next look.
        dismissedCode.value = null
        synchronized(lock) {
            if (mutableCheck.value == CheckStatus.Checking || isBusy(mutableState.value)) return
            mutableCheck.value = CheckStatus.Checking
        }
        scope.launch {
            try {
                val manifest = backend.fetchManifest()
                recordAttempt(ok = true)
                onManifest(manifest)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                recordAttempt(ok = false)
                mutableCheck.value = CheckStatus.Failed
            }
        }
    }

    /** "Install" (also "Try again"): downloads, checks, and shows the system installer. */
    fun install() {
        val manifest = synchronized(lock) {
            val state = mutableState.value as? UpdateState.WithManifest ?: return
            if (isBusy(state) || job?.isActive == true) return
            state.manifest
        }
        // Asked from the Updates screen after "Later": the feed follows this install again.
        dismissedCode.value = null
        job = scope.launch { perform(manifest) }
    }

    /** "Later": hides the offer of this version until the next look or start; the Updates screen keeps it, a failure included. */
    fun later() {
        when (val state = mutableState.value) {
            is UpdateState.Failed -> {
                discardDownload()
                dismissedCode.value = state.manifest.versionCode
                mutableState.value = UpdateState.Available(state.manifest)
            }
            is UpdateState.WithManifest -> if (!isBusy(state)) dismissedCode.value = state.manifest.versionCode
            else -> Unit
        }
    }

    fun openInstallPermissionSettings() = backend.openInstallPermissionSettings()

    private fun isBusy(state: UpdateState): Boolean =
        state is UpdateState.Downloading || state is UpdateState.Verifying || state is UpdateState.Installing

    private fun recordAttempt(ok: Boolean) {
        val now = nowMs()
        prefs.lastAttemptMs = now
        prefs.lastAttemptOk = ok
        mutableLastAttempt.value = now
    }

    private fun onManifest(manifest: UpdateManifest) {
        synchronized(lock) {
            val state = mutableState.value
            if (!UpdatePolicy.isNewer(manifest, backend.installed)) {
                if (!isBusy(state)) {
                    discardDownload()
                    mutableState.value = UpdateState.Idle
                }
                mutableCheck.value = CheckStatus.UpToDate
                return
            }
            mutableCheck.value = CheckStatus.UpdateAvailable
            if (isBusy(state)) return
            val sameVersion = state is UpdateState.WithManifest && state.manifest == manifest
            if (state is UpdateState.ReadyToInstall && sameVersion) return
            discardDownload()
            mutableState.value = UpdateState.Available(manifest)
        }
    }

    private suspend fun perform(manifest: UpdateManifest) {
        try {
            var file = downloaded?.takeIf { mutableState.value is UpdateState.ReadyToInstall }
            if (!backend.canInstall()) {
                mutableState.value = UpdateState.NeedsPermission(manifest)
                return
            }
            if (file == null) {
                mutableState.value = UpdateState.Downloading(manifest, 0)
                file = backend.download(manifest) { bytes ->
                    if (mutableState.value is UpdateState.Downloading) mutableState.value = UpdateState.Downloading(manifest, bytes)
                }
                downloaded = file
            }
            mutableState.value = UpdateState.Verifying(manifest)
            if (UpdateVerifier.verify(manifest, backend.installed, file, backend.inspect(file)) != null) {
                discardDownload()
                mutableState.value = UpdateState.Failed(manifest, UpdateError.Verification)
                return
            }
            mutableState.value = UpdateState.Installing(manifest)
            backend.install(file)
        } catch (e: CancellationException) {
            throw e
        } catch (e: UpdateFailure) {
            discardDownload()
            mutableState.value = UpdateState.Failed(manifest, e.error)
        } catch (_: Exception) {
            discardDownload()
            mutableState.value = UpdateState.Failed(manifest, UpdateError.Install)
        }
    }

    private fun onInstallResult(result: InstallResult) {
        val state = mutableState.value as? UpdateState.Installing ?: return
        when (result) {
            // Usually not seen: the system replaces the app, and this process with it.
            InstallResult.Success -> {
                discardDownload()
                mutableState.value = UpdateState.Idle
            }
            InstallResult.Declined -> mutableState.value = UpdateState.ReadyToInstall(state.manifest)
            InstallResult.Failed -> {
                discardDownload()
                mutableState.value = UpdateState.Failed(state.manifest, UpdateError.Install)
            }
        }
    }

    private fun discardDownload() {
        backend.discard(downloaded)
        downloaded = null
    }
}
