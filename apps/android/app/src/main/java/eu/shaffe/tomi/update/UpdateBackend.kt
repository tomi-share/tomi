package eu.shaffe.tomi.update

import kotlinx.coroutines.flow.Flow

/** How the system installer answered, once the person was shown its confirmation. */
enum class InstallResult { Success, Declined, Failed }

/** A failure of the backend; the controller turns it into the [UpdateError] the person is told about. */
class UpdateFailure(val error: UpdateError, cause: Throwable? = null) : Exception(error.name, cause)

/**
 * Everything the update touches outside the pure logic: the network (GitHub only), the files and the system installer. The `foss` build
 * has the real one (`GitHubUpdateBackend`); the `play` build has none (the Play Store updates it, and Play forbids the permission).
 */
interface UpdateBackend {
    val installed: InstalledApp

    /** Reads the manifest of the latest release. Throws [UpdateFailure]. */
    suspend fun fetchManifest(): UpdateManifest

    /** Downloads the APK of [manifest] into the app's private cache, checking the size as it goes. [onProgress] gets the bytes so far. */
    suspend fun download(manifest: UpdateManifest, onProgress: (Long) -> Unit): DownloadedUpdate

    /** Package, version and signing certificates of a downloaded file; null when the system cannot read it. */
    fun inspect(file: DownloadedUpdate): ApkInfo?

    /** Whether Android lets Tomi install packages (the "install unknown apps" switch of Tomi). */
    fun canInstall(): Boolean

    /** The system screen where the person allows it for Tomi. */
    fun openInstallPermissionSettings()

    /** Hands the file to the system installer, which shows its own confirmation. The answer comes through [installResults]. */
    suspend fun install(file: DownloadedUpdate)

    val installResults: Flow<InstallResult>

    /** The app is on screen again while an install waits: shows the confirmation of the installer if it came while the app was away. */
    fun resumeInstall()

    /** Deletes a downloaded file (or every leftover when null). */
    fun discard(file: DownloadedUpdate?)
}
