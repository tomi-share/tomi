package eu.shaffe.tomi.update

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private class FakeBackend : UpdateBackend {
    override val installed = installedApp
    var latest: UpdateManifest? = manifest()
    var fetchFails = false
    var downloadFails = false
    var allowed = true
    var installFails = false

    /** What the system reads from the file it is given. */
    var apk: ApkInfo? = ApkInfo("eu.shaffe.tomi", 2, setOf(CERT))
    var downloadedSha: String? = null

    var fetches = 0
    var downloads = 0
    var installs = mutableListOf<DownloadedUpdate>()
    var discarded = mutableListOf<DownloadedUpdate?>()
    var settingsOpened = 0
    val results = MutableSharedFlow<InstallResult>(extraBufferCapacity = 8)

    override suspend fun fetchManifest(): UpdateManifest {
        fetches++
        if (fetchFails) throw UpdateFailure(UpdateError.Check)
        return latest!!
    }

    override suspend fun download(manifest: UpdateManifest, onProgress: (Long) -> Unit): DownloadedUpdate {
        downloads++
        if (downloadFails) throw UpdateFailure(UpdateError.Download)
        onProgress(manifest.size / 2)
        return DownloadedUpdate("/cache/update/tomi-update.apk", downloadedSha ?: manifest.sha256, manifest.size)
    }

    override fun inspect(file: DownloadedUpdate) = apk
    override fun canInstall() = allowed
    override fun openInstallPermissionSettings() {
        settingsOpened++
    }

    override suspend fun install(file: DownloadedUpdate) {
        if (installFails) throw UpdateFailure(UpdateError.Install)
        installs += file
    }

    override val installResults: Flow<InstallResult> get() = results
    var resumed = 0
    override fun resumeInstall() {
        resumed++
    }
    override fun discard(file: DownloadedUpdate?) {
        discarded += file
    }
}

private class MemoryUpdatePrefs : UpdatePrefs {
    override var enabled = true
    override var lastAttemptMs = 0L
    override var lastAttemptOk = false
}

@OptIn(ExperimentalCoroutinesApi::class)
class UpdateControllerTest {
    private class Rig(scope: TestScope) {
        val backend = FakeBackend()
        val prefs = MemoryUpdatePrefs()
        var now = 10 * UpdatePolicy.CHECK_INTERVAL_MS
        val controller = UpdateController(backend, prefs, scope.backgroundScope, nowMs = { now })
    }

    private fun TestScope.rig() = Rig(this)

    @Test
    fun foregroundLooksOnceADayAndOffersANewerVersion() = runTest {
        val rig = rig()
        rig.controller.onForeground()
        runCurrent()
        assertEquals(1, rig.backend.fetches)
        assertEquals(UpdateState.Available(manifest()), rig.controller.state.value)
        assertEquals(CheckStatus.UpdateAvailable, rig.controller.check.value)
        assertEquals(rig.now, rig.prefs.lastAttemptMs)
        assertTrue(rig.prefs.lastAttemptOk)

        // Back to the foreground within the day: no new request.
        rig.now += UpdatePolicy.CHECK_INTERVAL_MS - 1
        rig.controller.onForeground()
        runCurrent()
        assertEquals(1, rig.backend.fetches)
        rig.now += 1
        rig.controller.onForeground()
        runCurrent()
        assertEquals(2, rig.backend.fetches)
    }

    @Test
    fun nothingHappensWhileTheSwitchIsOff() = runTest {
        val rig = rig()
        rig.controller.setEnabled(false)
        rig.controller.onForeground()
        runCurrent()
        assertEquals(0, rig.backend.fetches)
        assertFalse(rig.prefs.enabled)
        assertEquals(UpdateState.Idle, rig.controller.state.value)
        // "Check now" is the person asking: it works whatever the switch says.
        rig.controller.checkNow()
        runCurrent()
        assertEquals(1, rig.backend.fetches)
    }

    @Test
    fun theSameOrAnOlderVersionIsNotAnUpdate() = runTest {
        val rig = rig()
        rig.backend.latest = manifest(versionCode = 1, versionName = "0.1.0")
        rig.controller.checkNow()
        runCurrent()
        assertEquals(UpdateState.Idle, rig.controller.state.value)
        assertEquals(CheckStatus.UpToDate, rig.controller.check.value)
    }

    @Test
    fun aFailedLookIsQuietAndRepeatedAfterAnHour() = runTest {
        val rig = rig()
        rig.backend.fetchFails = true
        rig.controller.onForeground()
        runCurrent()
        assertEquals(UpdateState.Idle, rig.controller.state.value)
        assertEquals(CheckStatus.Failed, rig.controller.check.value)
        assertFalse(rig.prefs.lastAttemptOk)

        rig.now += UpdatePolicy.RETRY_INTERVAL_MS - 1
        rig.controller.onForeground()
        runCurrent()
        assertEquals(1, rig.backend.fetches)

        rig.now += 1
        rig.backend.fetchFails = false
        rig.controller.onForeground()
        runCurrent()
        assertEquals(2, rig.backend.fetches)
        assertTrue(rig.controller.state.value is UpdateState.Available)
    }

    @Test
    fun nothingIsDownloadedOrInstalledUntilThePersonTapsInstall() = runTest {
        val rig = rig()
        rig.controller.onForeground()
        runCurrent()
        assertEquals(0, rig.backend.downloads)
        assertTrue(rig.backend.installs.isEmpty())

        rig.controller.install()
        runCurrent()
        assertEquals(1, rig.backend.downloads)
        assertEquals(1, rig.backend.installs.size)
        assertTrue(rig.controller.state.value is UpdateState.Installing)
    }

    @Test
    fun withoutThePermissionTheSettingsAreOfferedAndNothingIsDownloaded() = runTest {
        val rig = rig()
        rig.backend.allowed = false
        rig.controller.checkNow()
        runCurrent()
        rig.controller.install()
        runCurrent()
        assertEquals(UpdateState.NeedsPermission(manifest()), rig.controller.state.value)
        assertEquals(0, rig.backend.downloads)

        rig.controller.openInstallPermissionSettings()
        assertEquals(1, rig.backend.settingsOpened)

        // Back from the settings with the permission given: "Install" is offered again, and works.
        rig.backend.allowed = true
        rig.controller.onForeground()
        assertEquals(UpdateState.Available(manifest()), rig.controller.state.value)
        rig.controller.install()
        runCurrent()
        assertTrue(rig.controller.state.value is UpdateState.Installing)
    }

    @Test
    fun aFileThatDoesNotCheckOutIsDeletedAndNeverInstalled() = runTest {
        val rig = rig()
        rig.backend.downloadedSha = "f".repeat(64)
        rig.controller.checkNow()
        runCurrent()
        rig.controller.install()
        runCurrent()
        assertEquals(UpdateState.Failed(manifest(), UpdateError.Verification), rig.controller.state.value)
        assertTrue(rig.backend.installs.isEmpty())
        assertEquals("/cache/update/tomi-update.apk", rig.backend.discarded.last()?.path)
    }

    @Test
    fun anApkSignedByAnotherKeyIsNeverInstalled() = runTest {
        val rig = rig()
        rig.backend.apk = ApkInfo("eu.shaffe.tomi", 2, setOf("dd".repeat(32)))
        rig.controller.checkNow()
        runCurrent()
        rig.controller.install()
        runCurrent()
        assertEquals(UpdateState.Failed(manifest(), UpdateError.Verification), rig.controller.state.value)
        assertTrue(rig.backend.installs.isEmpty())
    }

    @Test
    fun aFailedDownloadIsSaidAndCanBeTriedAgain() = runTest {
        val rig = rig()
        rig.backend.downloadFails = true
        rig.controller.checkNow()
        runCurrent()
        rig.controller.install()
        runCurrent()
        assertEquals(UpdateState.Failed(manifest(), UpdateError.Download), rig.controller.state.value)

        rig.backend.downloadFails = false
        rig.controller.install()
        runCurrent()
        assertTrue(rig.controller.state.value is UpdateState.Installing)
        assertEquals(2, rig.backend.downloads)
    }

    @Test
    fun declineInTheSystemInstallerKeepsTheCheckedFileForAnotherTry() = runTest {
        val rig = rig()
        rig.controller.checkNow()
        runCurrent()
        rig.controller.install()
        runCurrent()
        rig.backend.results.tryEmit(InstallResult.Declined)
        runCurrent()
        assertEquals(UpdateState.ReadyToInstall(manifest()), rig.controller.state.value)

        rig.controller.install()
        runCurrent()
        // Same file, checked again, handed over again: no second download.
        assertEquals(1, rig.backend.downloads)
        assertEquals(2, rig.backend.installs.size)
        assertTrue(rig.controller.state.value is UpdateState.Installing)
    }

    @Test
    fun aFailureOfTheSystemInstallerIsSaid() = runTest {
        val rig = rig()
        rig.controller.checkNow()
        runCurrent()
        rig.controller.install()
        runCurrent()
        rig.backend.results.tryEmit(InstallResult.Failed)
        runCurrent()
        assertEquals(UpdateState.Failed(manifest(), UpdateError.Install), rig.controller.state.value)
        assertEquals(UpdateState.Failed(manifest(), UpdateError.Install), rig.controller.banner.value)

        rig.controller.later()
        runCurrent()
        // The failure leaves the feed; the Updates screen can still install.
        assertEquals(UpdateState.Idle, rig.controller.banner.value)
        assertEquals(UpdateState.Available(manifest()), rig.controller.state.value)
    }

    @Test
    fun anAnswerOfTheInstallerWithNoInstallUnderwayIsIgnored() = runTest {
        val rig = rig()
        rig.controller.checkNow()
        runCurrent()
        rig.backend.results.tryEmit(InstallResult.Failed)
        runCurrent()
        assertEquals(UpdateState.Available(manifest()), rig.controller.state.value)
    }

    @Test
    fun installingAnOfferPutAwayBringsItBackToTheFeed() = runTest {
        val rig = rig()
        rig.controller.checkNow()
        runCurrent()
        rig.controller.later()
        runCurrent()

        rig.controller.install()
        runCurrent()
        rig.backend.results.tryEmit(InstallResult.Declined)
        runCurrent()
        assertEquals(UpdateState.ReadyToInstall(manifest()), rig.controller.banner.value)
    }

    @Test
    fun laterPutsTheOfferAwayUntilTheNextLook() = runTest {
        val rig = rig()
        rig.controller.checkNow()
        runCurrent()
        assertEquals(UpdateState.Available(manifest()), rig.controller.banner.value)

        rig.controller.later()
        runCurrent()
        assertEquals(UpdateState.Idle, rig.controller.banner.value)
        // The state itself is unchanged: the Updates screen still knows.
        assertTrue(rig.controller.state.value is UpdateState.Available)

        rig.controller.checkNow()
        runCurrent()
        assertEquals(UpdateState.Available(manifest()), rig.controller.banner.value)
    }

    @Test
    fun aNewerReleaseReplacesAnOfferAndDropsTheOldDownload() = runTest {
        val rig = rig()
        rig.controller.checkNow()
        runCurrent()
        rig.controller.install()
        runCurrent()
        rig.backend.results.tryEmit(InstallResult.Declined)
        runCurrent()
        assertTrue(rig.controller.state.value is UpdateState.ReadyToInstall)

        val newer = manifest(versionCode = 3, versionName = "0.3.0")
        rig.backend.latest = newer
        rig.controller.checkNow()
        runCurrent()
        assertEquals(UpdateState.Available(newer), rig.controller.state.value)
        assertEquals("/cache/update/tomi-update.apk", rig.backend.discarded.last()?.path)
    }

    @Test
    fun comingBackWhileTheInstallerWaitsShowsItsConfirmation() = runTest {
        val rig = rig()
        rig.controller.checkNow()
        runCurrent()
        rig.controller.onForeground()
        assertEquals(0, rig.backend.resumed)
        rig.controller.install()
        runCurrent()
        rig.controller.onForeground()
        assertEquals(1, rig.backend.resumed)
    }

    @Test
    fun startingUpClearsWhatAnEarlierProcessLeft() = runTest {
        val rig = rig()
        assertNull(rig.backend.discarded.firstOrNull())
        assertEquals(1, rig.backend.discarded.size)
    }
}
