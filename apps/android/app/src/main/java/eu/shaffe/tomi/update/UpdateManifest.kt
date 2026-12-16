package eu.shaffe.tomi.update

import org.json.JSONObject
import java.net.URI

/**
 * What an app release says about its APK (`latest-android.json` for `foss`, `latest-android-play.json` for `play`: assets of the GitHub
 * release built by CI). `versionCode` and `versionName`
 * are those of the APK FILE: a partial release may carry an older APK over.
 *
 * The manifest is only a pointer. What makes an update acceptable is checked on the downloaded file ([UpdateVerifier]): the signing
 * certificate of the APK must be the one of the installed app, which no manifest can fake.
 */
data class UpdateManifest(
    val versionName: String,
    val versionCode: Long,
    val url: String,
    /** Lower-case hex SHA-256 of the APK. */
    val sha256: String,
    val size: Long,
    /** Lower-case hex SHA-256 of the release signing certificate, when the manifest says it. */
    val certSha256: String?,
)

object UpdateManifestParser {
    /** An APK of Tomi weighs a few tens of MB; anything far beyond is not ours and is never downloaded. */
    const val MAX_APK_BYTES = 150L * 1024 * 1024

    private val VERSION_NAME = Regex("^[0-9A-Za-z][0-9A-Za-z.+_-]{0,31}$")
    private val HEX_SHA256 = Regex("^[0-9a-f]{64}$")

    /** The manifest, or null when anything is missing, mistyped or out of bounds. Never throws. */
    fun parse(text: String): UpdateManifest? = try {
        val json = JSONObject(text)
        val versionName = json.opt("version_name") as? String
        // `opt` on a number gives a Number, never a string: a manifest that quotes its numbers is refused.
        val versionCode = (json.opt("version_code") as? Number)?.toLong()
        val url = json.opt("url") as? String
        val sha256 = (json.opt("sha256") as? String)?.let(::normalizeHex)
        val size = (json.opt("size") as? Number)?.toLong()
        val certRaw = json.opt("cert_sha256")
        val cert = if (certRaw == null || certRaw == JSONObject.NULL) null else (certRaw as? String)?.let(::normalizeHex)
        when {
            versionName == null || !VERSION_NAME.matches(versionName) -> null
            versionCode == null || versionCode < 1 || versionCode > Int.MAX_VALUE -> null
            url == null || !isHttpsUrl(url) -> null
            sha256 == null || !HEX_SHA256.matches(sha256) -> null
            size == null || size < 1 || size > MAX_APK_BYTES -> null
            certRaw != null && certRaw != JSONObject.NULL && (cert == null || !HEX_SHA256.matches(cert)) -> null
            else -> UpdateManifest(versionName, versionCode, url, sha256, size, cert)
        }
    } catch (_: Exception) {
        null
    }

    /** Hex with or without colons, in any case, as lower-case hex without colons. */
    fun normalizeHex(value: String): String = value.replace(":", "").trim().lowercase()

    internal fun isHttpsUrl(value: String): Boolean = try {
        val uri = URI(value)
        value.length <= 512 && uri.scheme == "https" && !uri.host.isNullOrEmpty() && uri.userInfo == null
    } catch (_: Exception) {
        false
    }
}
