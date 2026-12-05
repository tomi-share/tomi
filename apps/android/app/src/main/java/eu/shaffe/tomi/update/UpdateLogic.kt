package eu.shaffe.tomi.update

/** The app that is running: what an update must be newer than, and signed like. */
data class InstalledApp(
    val packageName: String,
    val versionCode: Long,
    val versionName: String,
    /** Lower-case hex SHA-256 of each signing certificate. */
    val signers: Set<String>,
)

/** What the system reads out of a downloaded APK without installing it (package, version, signing certificates). */
data class ApkInfo(val packageName: String, val versionCode: Long, val signers: Set<String>)

/** A downloaded file, with the size and the SHA-256 that were measured while it was written. */
data class DownloadedUpdate(val path: String, val sha256: String, val size: Long)

/** When to look for an update, and whether what was found is one. Pure: no clock, no network. */
object UpdatePolicy {
    const val CHECK_INTERVAL_MS = 24L * 60 * 60 * 1000

    /** After a failed look (offline, GitHub unreachable): sooner than a day, so that a bad moment does not cost a day. */
    const val RETRY_INTERVAL_MS = 60L * 60 * 1000

    fun isDue(enabled: Boolean, nowMs: Long, lastAttemptMs: Long, lastAttemptOk: Boolean): Boolean {
        if (!enabled) return false
        if (lastAttemptMs <= 0 || nowMs < lastAttemptMs) return true
        return nowMs - lastAttemptMs >= if (lastAttemptOk) CHECK_INTERVAL_MS else RETRY_INTERVAL_MS
    }

    /** Strictly newer: a release carrying the same or an older APK over (partial release) is not an update. */
    fun isNewer(manifest: UpdateManifest, installed: InstalledApp): Boolean = manifest.versionCode > installed.versionCode
}

enum class UpdateError { Check, Download, Verification, Install }

/** Why a file is not trusted. Never shown as such (the person gets [UpdateError.Verification]); it makes the tests precise. */
enum class Rejection { Size, Digest, Unreadable, Package, Version, Signer, ManifestSigner }

/**
 * Whether a downloaded APK may be handed to the installer. Every rule must hold: the file is the one the manifest describes (size,
 * SHA-256), it is Tomi (package name), it is newer (version code, strictly, and the one the manifest announced), and it is signed
 * by the certificate that signs the installed app (and by the one the manifest names, when it names one). Android refuses a
 * different signer by itself at install time; this check stops it before the person is asked anything.
 */
object UpdateVerifier {
    fun verify(manifest: UpdateManifest, installed: InstalledApp, file: DownloadedUpdate, apk: ApkInfo?): Rejection? = when {
        file.size != manifest.size -> Rejection.Size
        !file.sha256.equals(manifest.sha256, ignoreCase = true) -> Rejection.Digest
        apk == null -> Rejection.Unreadable
        apk.packageName != installed.packageName -> Rejection.Package
        apk.versionCode != manifest.versionCode || apk.versionCode <= installed.versionCode -> Rejection.Version
        apk.signers.isEmpty() || apk.signers != installed.signers -> Rejection.Signer
        manifest.certSha256 != null && apk.signers != setOf(manifest.certSha256) -> Rejection.ManifestSigner
        else -> null
    }
}
