package eu.shaffe.tomi.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private const val SHA = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
internal const val CERT = "968d4b1fb3536f34b411f553242bb38162fd64f9fa5aeeb88b080ad2b46ed577"

internal fun manifest(versionCode: Long = 2, versionName: String = "0.2.0", cert: String? = CERT, size: Long = 1000) =
    UpdateManifest(versionName, versionCode, "https://github.com/tomi-share/tomi/releases/download/v$versionName/tomi-android-$versionName.apk", SHA, size, cert)

internal val installedApp = InstalledApp("eu.shaffe.tomi", versionCode = 1, versionName = "0.1.0", signers = setOf(CERT))

class UpdateManifestParserTest {
    private fun json(
        versionName: String = "\"0.2.0\"",
        versionCode: String = "2",
        url: String = "\"https://github.com/tomi-share/tomi/releases/download/v0.2.0/tomi-android-0.2.0.apk\"",
        sha256: String = "\"$SHA\"",
        size: String = "1000",
        cert: String? = "\"$CERT\"",
    ) = buildString {
        append("{\"version_name\":$versionName,\"version_code\":$versionCode,\"url\":$url,\"sha256\":$sha256,\"size\":$size")
        if (cert != null) append(",\"cert_sha256\":$cert")
        append(",\"notes_url\":\"https://github.com/tomi-share/tomi/releases/tag/v0.2.0\"}")
    }

    @Test
    fun readsTheManifestOfARelease() {
        val m = UpdateManifestParser.parse(json())
        assertEquals(manifest(), m)
    }

    @Test
    fun certificateIsOptionalAndMayHaveColonsAndUpperCase() {
        assertNull(UpdateManifestParser.parse(json(cert = null))!!.certSha256)
        val colons = CERT.uppercase().chunked(2).joinToString(":")
        assertEquals(CERT, UpdateManifestParser.parse(json(cert = "\"$colons\""))!!.certSha256)
    }

    @Test
    fun refusesWhatIsNotHttps() {
        assertNull(UpdateManifestParser.parse(json(url = "\"http://github.com/x.apk\"")))
        assertNull(UpdateManifestParser.parse(json(url = "\"file:///sdcard/x.apk\"")))
        assertNull(UpdateManifestParser.parse(json(url = "\"https://user:pw@github.com/x.apk\"")))
        assertNull(UpdateManifestParser.parse(json(url = "\"\"")))
    }

    @Test
    fun refusesBadDigestsSizesAndVersions() {
        assertNull(UpdateManifestParser.parse(json(sha256 = "\"abc\"")))
        assertNull(UpdateManifestParser.parse(json(sha256 = "\"${SHA.replace('0', 'g')}\"")))
        assertNull(UpdateManifestParser.parse(json(cert = "\"zz\"")))
        assertNull(UpdateManifestParser.parse(json(size = "0")))
        assertNull(UpdateManifestParser.parse(json(size = "${UpdateManifestParser.MAX_APK_BYTES + 1}")))
        assertNotNull(UpdateManifestParser.parse(json(size = "${UpdateManifestParser.MAX_APK_BYTES}")))
        assertNull(UpdateManifestParser.parse(json(versionCode = "0")))
        assertNull(UpdateManifestParser.parse(json(versionCode = "\"2\"")))
        assertNull(UpdateManifestParser.parse(json(versionName = "\"../../x\"")))
        assertNull(UpdateManifestParser.parse(json(versionName = "2")))
    }

    @Test
    fun refusesWhatIsNotAManifest() {
        assertNull(UpdateManifestParser.parse(""))
        assertNull(UpdateManifestParser.parse("<html>rate limited</html>"))
        assertNull(UpdateManifestParser.parse("{}"))
        assertNull(UpdateManifestParser.parse("[]"))
    }
}

class UpdatePolicyTest {
    private val day = UpdatePolicy.CHECK_INTERVAL_MS
    private val hour = UpdatePolicy.RETRY_INTERVAL_MS

    @Test
    fun neverLookedMeansDue() {
        assertTrue(UpdatePolicy.isDue(enabled = true, nowMs = 5 * day, lastAttemptMs = 0, lastAttemptOk = false))
    }

    @Test
    fun switchedOffIsNeverDue() {
        assertFalse(UpdatePolicy.isDue(enabled = false, nowMs = 5 * day, lastAttemptMs = 0, lastAttemptOk = true))
        assertFalse(UpdatePolicy.isDue(enabled = false, nowMs = 5 * day, lastAttemptMs = day, lastAttemptOk = true))
    }

    @Test
    fun aGoodLookIsRepeatedAfterADay() {
        val last = 10 * day
        assertFalse(UpdatePolicy.isDue(true, last + day - 1, last, lastAttemptOk = true))
        assertTrue(UpdatePolicy.isDue(true, last + day, last, lastAttemptOk = true))
    }

    @Test
    fun aFailedLookIsRepeatedAfterAnHour() {
        val last = 10 * day
        assertFalse(UpdatePolicy.isDue(true, last + hour - 1, last, lastAttemptOk = false))
        assertTrue(UpdatePolicy.isDue(true, last + hour, last, lastAttemptOk = false))
    }

    @Test
    fun aClockSetBackIsDue() {
        assertTrue(UpdatePolicy.isDue(true, nowMs = 5 * day, lastAttemptMs = 9 * day, lastAttemptOk = true))
    }

    @Test
    fun onlyAStrictlyHigherVersionCodeIsNewer() {
        assertTrue(UpdatePolicy.isNewer(manifest(versionCode = 2), installedApp))
        assertFalse(UpdatePolicy.isNewer(manifest(versionCode = 1), installedApp))
        assertFalse(UpdatePolicy.isNewer(manifest(versionCode = 0), installedApp))
    }
}

class UpdateVerifierTest {
    private val file = DownloadedUpdate("/cache/update/tomi-update.apk", SHA, 1000)
    private val apk = ApkInfo("eu.shaffe.tomi", 2, setOf(CERT))

    private fun check(
        manifest: UpdateManifest = manifest(),
        file: DownloadedUpdate = this.file,
        apk: ApkInfo? = this.apk,
        installed: InstalledApp = installedApp,
    ) = UpdateVerifier.verify(manifest, installed, file, apk)

    @Test
    fun acceptsTheFileTheManifestDescribesWhenSignedLikeTheInstalledApp() {
        assertNull(check())
        assertNull(check(manifest = manifest(cert = null)))
    }

    @Test
    fun refusesAnotherSizeOrDigest() {
        assertEquals(Rejection.Size, check(file = file.copy(size = 999)))
        assertEquals(Rejection.Digest, check(file = file.copy(sha256 = SHA.reversed())))
    }

    @Test
    fun refusesAFileTheSystemCannotRead() {
        assertEquals(Rejection.Unreadable, check(apk = null))
    }

    @Test
    fun refusesAnotherPackage() {
        assertEquals(Rejection.Package, check(apk = apk.copy(packageName = "com.example.evil")))
    }

    @Test
    fun refusesAnApkThatIsNotTheAnnouncedNewerVersion() {
        // The manifest says 2, the APK says 3 (or 1): the file is not what was announced.
        assertEquals(Rejection.Version, check(apk = apk.copy(versionCode = 3)))
        assertEquals(Rejection.Version, check(apk = apk.copy(versionCode = 1), manifest = manifest(versionCode = 1)))
    }

    @Test
    fun refusesAnotherSigningCertificate() {
        assertEquals(Rejection.Signer, check(apk = apk.copy(signers = setOf("aa".repeat(32)))))
        assertEquals(Rejection.Signer, check(apk = apk.copy(signers = emptySet())))
        // A second signer added next to the right one is not the same identity either.
        assertEquals(Rejection.Signer, check(apk = apk.copy(signers = setOf(CERT, "bb".repeat(32)))))
    }

    @Test
    fun refusesACertificateThatTheManifestDoesNotName() {
        // Installed app and APK agree, the manifest names another one: a build from somewhere else.
        val other = "cc".repeat(32)
        val installed = installedApp.copy(signers = setOf(other))
        assertEquals(Rejection.ManifestSigner, check(installed = installed, apk = apk.copy(signers = setOf(other))))
    }
}
