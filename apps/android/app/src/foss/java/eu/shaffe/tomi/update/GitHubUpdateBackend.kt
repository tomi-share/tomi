package eu.shaffe.tomi.update

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.content.pm.PackageInfo
import android.net.Uri
import android.provider.Settings
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.withContext
import java.io.File
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection

/**
 * The real updater of the `foss` build. The ONLY network use of the app besides the Rust core (which talks to the relay): two HTTPS
 * requests to GitHub (the manifest of the latest release, then the APK it points to). They carry no cookie, no account, no identifier of
 * the device or of the space, and one generic `User-Agent`; GitHub sees the IP address, as for any download. Redirects are followed by
 * hand and only to `https`. Nothing is trusted here: [UpdateVerifier] decides, on the file.
 */
internal class GitHubUpdateBackend(private val context: Context, private val manifestUrl: String) : UpdateBackend {
    private val packageManager get() = context.packageManager
    private val updateDir get() = File(context.cacheDir, DIR)

    override val installed: InstalledApp by lazy {
        val info = packageManager.getPackageInfo(context.packageName, PackageManager.PackageInfoFlags.of(PackageManager.GET_SIGNING_CERTIFICATES.toLong()))
        InstalledApp(context.packageName, info.longVersionCode, info.versionName.orEmpty(), signersOf(info))
    }

    override suspend fun fetchManifest(): UpdateManifest = withContext(Dispatchers.IO) {
        try {
            val body = connect(manifestUrl) { readBounded(it.inputStream, MAX_MANIFEST_BYTES) }
            UpdateManifestParser.parse(String(body, Charsets.UTF_8)) ?: throw UpdateFailure(UpdateError.Check)
        } catch (e: UpdateFailure) {
            throw e
        } catch (e: Exception) {
            if (e is kotlinx.coroutines.CancellationException) throw e
            throw UpdateFailure(UpdateError.Check, e)
        }
    }

    override suspend fun download(manifest: UpdateManifest, onProgress: (Long) -> Unit): DownloadedUpdate = withContext(Dispatchers.IO) {
        val dir = updateDir
        val part = File(dir, "$APK_NAME.part")
        val target = File(dir, APK_NAME)
        try {
            dir.mkdirs()
            part.delete()
            target.delete()
            val digest = MessageDigest.getInstance("SHA-256")
            var total = 0L
            connect(manifest.url) { connection ->
                // A server that announces another size is not serving the file the manifest describes.
                if (connection.contentLengthLong >= 0 && connection.contentLengthLong != manifest.size) throw UpdateFailure(UpdateError.Download)
                connection.inputStream.use { input ->
                    part.outputStream().use { output ->
                        val buffer = ByteArray(BUFFER)
                        var reported = 0L
                        while (true) {
                            currentCoroutineContext().ensureActive()
                            val read = input.read(buffer)
                            if (read < 0) break
                            total += read
                            if (total > manifest.size) throw UpdateFailure(UpdateError.Download)
                            digest.update(buffer, 0, read)
                            output.write(buffer, 0, read)
                            if (total - reported >= PROGRESS_STEP) {
                                reported = total
                                onProgress(total)
                            }
                        }
                    }
                }
            }
            if (total != manifest.size) throw UpdateFailure(UpdateError.Download)
            if (!part.renameTo(target)) throw UpdateFailure(UpdateError.Download)
            DownloadedUpdate(target.path, digest.digest().toHex(), total)
        } catch (e: Exception) {
            part.delete()
            target.delete()
            if (e is UpdateFailure || e is kotlinx.coroutines.CancellationException) throw e
            throw UpdateFailure(UpdateError.Download, e)
        }
    }

    override fun inspect(file: DownloadedUpdate): ApkInfo? = try {
        val info = packageManager.getPackageArchiveInfo(file.path, PackageManager.PackageInfoFlags.of(PackageManager.GET_SIGNING_CERTIFICATES.toLong()))
        info?.let { ApkInfo(it.packageName.orEmpty(), it.longVersionCode, signersOf(it)) }
    } catch (_: Exception) {
        null
    }

    override fun canInstall(): Boolean = packageManager.canRequestPackageInstalls()

    override fun openInstallPermissionSettings() {
        val intent = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}"))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
            context.startActivity(intent)
        } catch (_: Exception) {
            // No such screen on this system: the install attempt will say that it is not allowed.
        }
    }

    override suspend fun install(file: DownloadedUpdate) = withContext(Dispatchers.IO) {
        val installer = packageManager.packageInstaller
        // A session left open by an earlier attempt would hold its own copy of an APK.
        installer.mySessions.forEach { runCatching { installer.abandonSession(it.sessionId) } }
        InstallStatusBus.pendingConfirmation = null
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(context.packageName)
            setSize(file.size)
            // Never silent: the person confirms in the system installer.
            setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
        }
        val sessionId = installer.createSession(params)
        try {
            installer.openSession(sessionId).use { session ->
                File(file.path).inputStream().use { input ->
                    session.openWrite(APK_NAME, 0, file.size).use { output ->
                        input.copyTo(output)
                        session.fsync(output)
                    }
                }
                // Explicit target, mutable because the system adds the status to it.
                val status = Intent(context, UpdateInstallReceiver::class.java).setPackage(context.packageName)
                val pending = PendingIntent.getBroadcast(context, sessionId, status, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE)
                session.commit(pending.intentSender)
            }
        } catch (e: Exception) {
            runCatching { installer.abandonSession(sessionId) }
            if (e is kotlinx.coroutines.CancellationException) throw e
            throw UpdateFailure(UpdateError.Install, e)
        }
    }

    override val installResults: Flow<InstallResult> get() = InstallStatusBus.results

    override fun resumeInstall() {
        val confirm = InstallStatusBus.pendingConfirmation ?: return
        InstallStatusBus.pendingConfirmation = null
        InstallStatusBus.showConfirmation(context, confirm)
    }

    override fun discard(file: DownloadedUpdate?) {
        if (file != null) File(file.path).delete() else updateDir.deleteRecursively()
    }

    /** One HTTPS GET with the redirects of GitHub (release assets are served from another host), each of them checked to be `https` too. */
    private inline fun <T> connect(start: String, read: (HttpsURLConnection) -> T): T {
        var url = URL(start)
        repeat(MAX_REDIRECTS + 1) {
            if (url.protocol != "https") throw UpdateFailure(UpdateError.Download)
            val connection = url.openConnection() as HttpsURLConnection
            try {
                connection.instanceFollowRedirects = false
                connection.connectTimeout = TIMEOUT_MS
                connection.readTimeout = TIMEOUT_MS
                connection.useCaches = false
                connection.setRequestProperty("User-Agent", USER_AGENT)
                when (val code = connection.responseCode) {
                    HttpURLConnection.HTTP_OK -> return read(connection)
                    HttpURLConnection.HTTP_MOVED_PERM, HttpURLConnection.HTTP_MOVED_TEMP, HttpURLConnection.HTTP_SEE_OTHER, 307, 308 -> {
                        val location = connection.getHeaderField("Location") ?: throw UpdateFailure(UpdateError.Download)
                        url = URL(url, location)
                    }
                    else -> throw UpdateFailure(UpdateError.Download, IllegalStateException("HTTP $code"))
                }
            } finally {
                connection.disconnect()
            }
        }
        throw UpdateFailure(UpdateError.Download)
    }

    private fun readBounded(input: InputStream, max: Int): ByteArray = input.use {
        val out = java.io.ByteArrayOutputStream()
        val buffer = ByteArray(4096)
        while (true) {
            val read = it.read(buffer)
            if (read < 0) break
            if (out.size() + read > max) throw UpdateFailure(UpdateError.Check)
            out.write(buffer, 0, read)
        }
        out.toByteArray()
    }

    private fun signersOf(info: PackageInfo): Set<String> =
        info.signingInfo?.apkContentsSigners.orEmpty().map { MessageDigest.getInstance("SHA-256").digest(it.toByteArray()).toHex() }.toSet()

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

    private companion object {
        const val DIR = "update"
        const val APK_NAME = "tomi-update.apk"
        const val USER_AGENT = "Tomi-update"
        const val MAX_MANIFEST_BYTES = 16 * 1024
        const val MAX_REDIRECTS = 5
        const val TIMEOUT_MS = 20_000
        const val BUFFER = 64 * 1024
        const val PROGRESS_STEP = 256 * 1024L
    }
}
