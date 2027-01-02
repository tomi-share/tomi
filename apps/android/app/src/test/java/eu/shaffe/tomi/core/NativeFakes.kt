package eu.shaffe.tomi.core

import uniffi.tomi_core.AttachmentRemovalKind
import uniffi.tomi_core.ContactStateKind
import uniffi.tomi_core.CoreListener
import uniffi.tomi_core.DemoConfig
import uniffi.tomi_core.DemoDepartureMode
import uniffi.tomi_core.DemoIncomingKind
import uniffi.tomi_core.DispatchKind
import uniffi.tomi_core.ExchangePhaseKind
import uniffi.tomi_core.FfiAwaitedHistory
import uniffi.tomi_core.FfiBackupResult
import uniffi.tomi_core.FfiContact
import uniffi.tomi_core.FfiContactConfirm
import uniffi.tomi_core.FfiContactDevice
import uniffi.tomi_core.FfiContactExchange
import uniffi.tomi_core.FfiContactPrompt
import uniffi.tomi_core.FfiDeparture
import uniffi.tomi_core.FfiDepartureOutcome
import uniffi.tomi_core.FfiDevice
import uniffi.tomi_core.FfiDraft
import uniffi.tomi_core.FfiHistoryAnnouncement
import uniffi.tomi_core.FfiInboxReport
import uniffi.tomi_core.FfiInviteOutcome
import uniffi.tomi_core.FfiInviteSession
import uniffi.tomi_core.FfiItem
import uniffi.tomi_core.FfiJoinOutcome
import uniffi.tomi_core.FfiJoinPrompt
import uniffi.tomi_core.FfiJoinSession
import uniffi.tomi_core.ContactThumbnailer
import uniffi.tomi_core.FfiOfferDraft
import uniffi.tomi_core.FfiOutgoingOffer
import uniffi.tomi_core.FfiPairingPeer
import uniffi.tomi_core.FfiProvenance
import uniffi.tomi_core.FfiRelayRevocation
import uniffi.tomi_core.FfiRequest
import uniffi.tomi_core.FfiRequestContact
import uniffi.tomi_core.FfiRequestPreview
import uniffi.tomi_core.FfiSyncReport
import uniffi.tomi_core.FfiTransfer
import uniffi.tomi_core.FfiVerifyPrompt
import uniffi.tomi_core.InvitePhaseKind
import uniffi.tomi_core.NoHandle
import uniffi.tomi_core.OfferStateKind
import uniffi.tomi_core.FfiCleanupPeriod
import uniffi.tomi_core.FfiPendingCleanup
import uniffi.tomi_core.FfiPendingMigration
import uniffi.tomi_core.PairingOutcome
import uniffi.tomi_core.ProvisionData
import uniffi.tomi_core.RequestStatusKind
import uniffi.tomi_core.ResumeKind
import uniffi.tomi_core.RustTomiCoreInterface
import uniffi.tomi_core.SpaceStateKind
import uniffi.tomi_core.TomiException
import uniffi.tomi_core.VerificationLevelKind
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/*
 * Stand-ins for the UniFFI objects of the Rust core, to test RealTomiCore on the JVM without libtomi_core.so. The generated records
 * (FfiJoinPrompt...) are plain Kotlin data classes; the generated sessions are open classes that have a "no handle" constructor for
 * exactly this use.
 */

internal fun relayError(status: Int, code: String) = TomiException.Relay(status.toUShort(), code)

internal fun pairingError(code: String) = TomiException.Crypto(code)

/** The whole native API; what a test does not set up fails loudly. */
internal open class NativeFake : RustTomiCoreInterface {
    val calls = CopyOnWriteArrayList<String>()

    @Volatile
    var paired = false

    @Volatile
    var spaceState = SpaceStateKind.ACTIVE
    var registeredListener: CoreListener? = null

    /** The relay each call was given (null: none), to check what the app passes to the core. */
    @Volatile
    var lastJoinRelay: String? = null

    @Volatile
    var lastCreateRelay: String? = null

    /** What `relay_url()` answers: the relay of the device. */
    @Volatile
    var deviceRelay: String? = null
    var joinSpaceImpl: (String, String) -> FfiJoinSession = { _, _ -> throw AssertionError("joinSpace was not expected") }
    var startInvitationImpl: () -> FfiInviteSession = { throw AssertionError("startInvitation was not expected") }
    var createSpaceImpl: (String, String) -> Unit = { _, _ -> throw AssertionError("createSpace was not expected") }
    var hasPendingImpl: () -> Boolean = { false }
    var resumeImpl: () -> ResumeKind = { ResumeKind.NOTHING }
    var itemsImpl: () -> List<FfiItem> = { emptyList() }
    var devicesImpl: () -> List<FfiDevice> = { emptyList() }
    var syncImpl: () -> FfiSyncReport = { throw AssertionError("sync was not expected") }
    var leaveImpl: () -> FfiDepartureOutcome = { throw AssertionError("leaveSpace was not expected") }
    var deleteSpaceImpl: () -> FfiDepartureOutcome = { throw AssertionError("deleteSpace was not expected") }
    var retryImpl: () -> FfiDepartureOutcome = { throw AssertionError("retryDeparture was not expected") }
    var continueImpl: () -> FfiDepartureOutcome = { FfiDepartureOutcome.NothingPending }
    var cancelImpl: () -> Boolean = { false }

    @Volatile
    var departure: FfiDeparture? = null
    var canEraseImpl: () -> Boolean = { false }
    var eraseImpl: () -> Unit = { throw AssertionError("eraseWithoutProof was not expected") }
    var enqueued: FfiDraft? = null

    /** The undo window handed over with the last draft. */
    var heldMs: UInt? = null
    var attachmentPathImpl: (String, UInt) -> String? = { _, _ -> throw AssertionError("attachmentPath was not expected") }
    var deleteAttachmentImpl: (String, UInt, Boolean) -> AttachmentRemovalKind =
        { _, _, _ -> throw AssertionError("deleteAttachment was not expected") }
    var supportsAttachmentRemovalImpl: () -> Boolean = { false }
    var itemByIdImpl: (String) -> FfiItem? = { throw AssertionError("getItem was not expected") }

    private fun record(name: String) {
        calls += name
    }

    override fun isPaired(): Boolean {
        record("isPaired")
        return paired
    }

    override fun spaceState(): SpaceStateKind = spaceState

    override fun setListener(listener: CoreListener?) {
        registeredListener = listener
    }

    override fun joinSpace(codeOrLink: String, deviceName: String, relayUrl: String?): FfiJoinSession {
        record("joinSpace")
        lastJoinRelay = relayUrl
        return joinSpaceImpl(codeOrLink, deviceName)
    }

    override fun startInvitation(): FfiInviteSession {
        record("startInvitation")
        return startInvitationImpl()
    }

    override fun createSpace(installToken: String, deviceName: String, relayUrl: String?) {
        record("createSpace")
        lastCreateRelay = relayUrl
        createSpaceImpl(installToken, deviceName)
    }

    override fun hasPendingPairing(): Boolean {
        record("hasPendingPairing")
        return hasPendingImpl()
    }

    override fun resumePairing(): ResumeKind {
        record("resumePairing")
        return resumeImpl()
    }

    override fun leaveSpace(): FfiDepartureOutcome {
        record("leaveSpace")
        return leaveImpl()
    }

    override fun deleteSpace(): FfiDepartureOutcome {
        record("deleteSpace")
        return deleteSpaceImpl()
    }

    override fun retryDeparture(): FfiDepartureOutcome {
        record("retryDeparture")
        return retryImpl()
    }

    override fun continueDeparture(): FfiDepartureOutcome {
        record("continueDeparture")
        return continueImpl()
    }

    override fun cancelDeparture(): Boolean {
        record("cancelDeparture")
        return cancelImpl()
    }

    override fun departure(): FfiDeparture? = departure

    override fun canEraseWithoutProof(): Boolean {
        record("canEraseWithoutProof")
        return canEraseImpl()
    }

    override fun eraseWithoutProof() {
        record("eraseWithoutProof")
        eraseImpl()
    }

    override fun items(): List<FfiItem> = itemsImpl()

    override fun devices(): List<FfiDevice> = devicesImpl()

    override fun sync(pushToken: String?): FfiSyncReport = syncImpl()

    override fun registerPush(provider: String, token: String) = unexpected()

    override fun unregisterPush() = unexpected()

    override fun relayPushServices(): List<String>? = unexpected()

    override fun enqueue(draft: FfiDraft): String = enqueueHeld(draft, 0u)

    override fun enqueueHeld(draft: FfiDraft, holdMs: UInt): String {
        enqueued = draft
        heldMs = holdMs
        return draft.id.orEmpty()
    }

    override fun maybeRotate(): Boolean {
        record("maybeRotate")
        return false
    }

    override fun dispatch(id: String): DispatchKind = DispatchKind.SENT

    override fun localDevice(): FfiDevice = FfiDevice("me", "Pixel 8", "android", uniffi.tomi_core.DeviceStateKind.VERIFIED, null, true)

    // Not used by the tests.
    override fun acceptImport(transferId: String) = unexpected()

    override fun attachmentPath(itemId: String, index: UInt): String? {
        record("attachmentPath:$itemId:$index")
        return attachmentPathImpl(itemId, index)
    }

    override fun deleteAttachment(id: String, slot: UInt, everywhere: Boolean): AttachmentRemovalKind {
        record("deleteAttachment:$id:$slot:$everywhere")
        return deleteAttachmentImpl(id, slot, everywhere)
    }

    override fun supportsAttachmentRemoval(): Boolean = supportsAttachmentRemovalImpl()

    override fun awaitedHistory(): FfiAwaitedHistory? = unexpected()

    override fun cancelIfQueued(id: String): Boolean = unexpected()

    override fun cancelTransfer(transferId: String) = unexpected()

    override fun declineImport(transferId: String) = unexpected()

    override fun setTransferLanPeers(transferId: String, addrs: List<String>) = unexpected()

    override fun startTransferLanServer(transferId: String): List<String> = unexpected()

    override fun stopTransferLanServer(transferId: String) = unexpected()

    override fun deleteEverywhere(id: String) = unexpected()

    override fun deleteLocal(id: String) = unexpected()

    override fun getItem(id: String): FfiItem? = itemByIdImpl(id)

    override fun markRead(id: String) = unexpected()

    override fun markSeen(ids: List<String>) = unexpected()

    override fun markUnread(id: String) = unexpected()

    override fun markReadMany(ids: List<String>) = unexpected()

    override fun consume(id: String) = unexpected()

    override fun pin(id: String) = unexpected()

    override fun archive(id: String) = unexpected()

    override fun startRelayMigration(newRelayUrl: String, installToken: String) = unexpected()

    override fun pendingRelayMigration(): FfiPendingMigration? = unexpected()

    override fun confirmRelayMigration(newRelayUrl: String, migrationEpoch: UInt) = unexpected()

    override fun dismissRelayMigration() = unexpected()

    override fun switchRelayEmergency(newRelayUrl: String, installToken: String?) = unexpected()

    override fun cleanupPeriod(): FfiCleanupPeriod = unexpected()

    override fun setCleanupPeriod(period: FfiCleanupPeriod) = unexpected()

    override fun pendingCleanup(): List<FfiPendingCleanup> = unexpected()

    override fun previewCleanup(period: FfiCleanupPeriod): UInt = unexpected()

    override fun keepPendingCleanup(): UInt = unexpected()

    override fun markCleanupShown(itemIds: List<String>) = unexpected()

    override fun unarchive(id: String) = unexpected()

    override fun provision(data: ProvisionData) = unexpected()

    override fun purgePlaintextCache() = unexpected()

    override fun renameDevice(id: String, name: String) = unexpected()

    override fun revokeDevice(id: String) = unexpected()

    override fun runDoorbell() = unexpected()

    override fun exportBackup(destDir: String): FfiBackupResult = unexpected()

    override fun startHistoryExport(deviceId: String): String = unexpected()

    override fun stopDoorbell() = unexpected()

    override fun takeResyncNotice(): Boolean = unexpected()

    /** What [diagnosticReport] returns. */
    @Volatile
    var diagnosticText = "tomi diagnostic report\ncore: 0.0.0"

    override fun diagnosticReport(): String = diagnosticText

    // The notices about the removal of a device: harmless defaults (RealTomiCore reads them after every change), settable by a test.
    @Volatile
    var rotationStalledNow = false
    val pendingRelayRevocations = CopyOnWriteArrayList<FfiRelayRevocation>()

    override fun rotationStalled(): Boolean = rotationStalledNow

    override fun maxItemFileBytes(): ULong = 31_457_280uL

    /** Handed over once, like the core: what was returned is gone. */
    override fun takeRelayRevocations(): List<FfiRelayRevocation> =
        synchronized(pendingRelayRevocations) { pendingRelayRevocations.toList().also { pendingRelayRevocations.clear() } }

    /** The history transfers the core lists. */
    @Volatile
    var transfersNow: List<FfiTransfer> = emptyList()

    /** What the core was last told about the network, and its setting for the transfers. */
    @Volatile
    var networkMeteredNow = false

    @Volatile
    var deferOnMeteredNow = false

    /** The transfers `allowTransferOnMetered` was called for. */
    val allowedOnMetered = CopyOnWriteArrayList<String>()

    override fun transfers(): List<FfiTransfer> = transfersNow

    override fun setNetworkMetered(metered: Boolean) {
        networkMeteredNow = metered
    }

    override fun isNetworkMetered(): Boolean = networkMeteredNow

    override fun deferTransfersOnMetered(): Boolean = deferOnMeteredNow

    override fun setDeferTransfersOnMetered(defer: Boolean) {
        deferOnMeteredNow = defer
    }

    override fun allowTransferOnMetered(transferId: String) {
        allowedOnMetered += transferId
    }

    override fun unpin(id: String) = unexpected()

    // The demo space of the core, entered from the pairing screen.
    @Volatile
    var demo = false
    var demoSupported = false
    var enterDemoImpl: (DemoConfig) -> Unit = { throw AssertionError("enterDemo was not expected") }
    var leaveDemoImpl: () -> Boolean = { false }

    override fun isDemo(): Boolean = demo

    override fun supportsDemoEntry(): Boolean {
        record("supportsDemoEntry")
        return demoSupported
    }

    override fun enterDemo(config: DemoConfig) {
        record("enterDemo")
        enterDemoImpl(config)
    }

    override fun leaveDemo(): Boolean {
        record("leaveDemo")
        return leaveDemoImpl()
    }

    override fun pairWithQr(payload: String): PairingOutcome = unexpected()

    override fun pairWithCode(code: String, relayUrl: String?): PairingOutcome = unexpected()

    override fun relayUrl(): String? = deviceRelay

    override fun setRelay(url: String) = unexpected()

    override fun confirmPairing(importHistory: Boolean) = unexpected()

    override fun cancelPairing() = unexpected()

    override fun simulateIncoming(kind: DemoIncomingKind) = unexpected()

    override fun simulateDeparture(mode: DemoDepartureMode) = unexpected()

    override fun updateUrl(): String? = unexpected()

    // --- Contacts (crates/core/src/ffi/contacts.rs): nothing is available unless a test says so, and nothing is expected unless it is set up.
    @Volatile
    var contactsAvailableNow = false
    var presentedNameImpl: () -> String = { throw AssertionError("presentedName was not expected") }
    var setPresentedNameImpl: (String) -> Unit = { throw AssertionError("setPresentedName was not expected") }
    var startContactInviteImpl: (VerificationLevelKind) -> FfiContactExchange =
        { throw AssertionError("startContactInvite was not expected") }
    var joinContactImpl: (String, VerificationLevelKind) -> FfiContactExchange = { _, _ -> throw AssertionError("joinContact was not expected") }
    var publishDeviceSetImpl: () -> ULong = { throw AssertionError("publishDeviceSet was not expected") }
    var refreshContactsImpl: () -> Unit = { throw AssertionError("refreshContacts was not expected") }
    var refreshContactDevicesImpl: (String) -> FfiContact = { throw AssertionError("refreshContactDevices was not expected") }
    var listContactsImpl: () -> List<FfiContact> = { throw AssertionError("listContacts was not expected") }
    var contactImpl: (String) -> FfiContact = { throw AssertionError("contact was not expected") }
    var recentContactsImpl: (UInt) -> List<FfiContact> = { throw AssertionError("recentContacts was not expected") }
    var touchContactImpl: (String) -> Unit = { throw AssertionError("touchContact was not expected") }
    var renameContactImpl: (String, String) -> FfiContact = { _, _ -> throw AssertionError("renameContact was not expected") }
    var setFavouriteImpl: (String, Boolean) -> FfiContact = { _, _ -> throw AssertionError("setFavourite was not expected") }
    var confirmContactDeviceImpl: (String, ByteArray) -> FfiContact = { _, _ -> throw AssertionError("confirmContactDevice was not expected") }
    var removeContactImpl: (String) -> Unit = { throw AssertionError("removeContact was not expected") }
    var blockContactImpl: (String) -> Unit = { throw AssertionError("blockContact was not expected") }
    var unblockContactImpl: (String) -> Unit = { throw AssertionError("unblockContact was not expected") }
    var sendOfferImpl: (String, FfiOfferDraft) -> String = { _, _ -> throw AssertionError("sendOffer was not expected") }
    var sendItemToContactImpl: (String, String) -> String = { _, _ -> throw AssertionError("sendItemToContact was not expected") }
    var sendHiddenOfferImpl: (String, FfiOfferDraft) -> String = { _, _ -> throw AssertionError("sendHiddenOffer was not expected") }
    var sendHiddenItemToContactImpl: (String, String) -> String = { _, _ -> throw AssertionError("sendHiddenItemToContact was not expected") }
    var withdrawOfferImpl: (String) -> Unit = { throw AssertionError("withdrawOffer was not expected") }
    var dismissOutgoingOfferImpl: (String) -> Unit = { throw AssertionError("dismissOutgoingOffer was not expected") }
    var listOutgoingOffersImpl: (String?) -> List<FfiOutgoingOffer> = { throw AssertionError("listOutgoingOffers was not expected") }
    var outgoingOfferImpl: (String) -> FfiOutgoingOffer = { throw AssertionError("outgoingOffer was not expected") }
    var syncInboxImpl: () -> FfiInboxReport = { throw AssertionError("syncInbox was not expected") }
    var listRequestsImpl: () -> List<FfiRequest> = { throw AssertionError("listRequests was not expected") }
    var requestImpl: (String) -> FfiRequest = { throw AssertionError("request was not expected") }
    var acceptOfferImpl: (String, Boolean) -> String = { _, _ -> throw AssertionError("acceptOffer was not expected") }

    /** The thumbnailer handed to the last [acceptOfferWithThumbnails]: a test calls it as the core would. */
    @Volatile
    var lastThumbnailer: ContactThumbnailer? = null
    var refuseOfferImpl: (String) -> Unit = { throw AssertionError("refuseOffer was not expected") }
    var dismissRequestImpl: (String) -> Unit = { throw AssertionError("dismissRequest was not expected") }
    var itemProvenanceImpl: (String) -> FfiProvenance? = { throw AssertionError("itemProvenance was not expected") }

    // Not recorded in [calls]: RealTomiCore asks it at every state read, and the tests of the pairing compare the calls they see.
    override fun contactsAvailable(): Boolean = contactsAvailableNow

    override fun presentedName(): String {
        record("presentedName")
        return presentedNameImpl()
    }

    override fun setPresentedName(name: String) {
        record("setPresentedName")
        setPresentedNameImpl(name)
    }

    override fun startContactInvite(mode: VerificationLevelKind): FfiContactExchange {
        record("startContactInvite:$mode")
        return startContactInviteImpl(mode)
    }

    override fun joinContact(codeOrLink: String, mode: VerificationLevelKind): FfiContactExchange {
        record("joinContact:$mode")
        return joinContactImpl(codeOrLink, mode)
    }

    override fun publishDeviceSet(): ULong {
        record("publishDeviceSet")
        return publishDeviceSetImpl()
    }

    override fun refreshContacts() {
        record("refreshContacts")
        refreshContactsImpl()
    }

    override fun refreshContactDevices(peer: String): FfiContact {
        record("refreshContactDevices:$peer")
        return refreshContactDevicesImpl(peer)
    }

    override fun listContacts(): List<FfiContact> {
        record("listContacts")
        return listContactsImpl()
    }

    override fun contact(peer: String): FfiContact {
        record("contact:$peer")
        return contactImpl(peer)
    }

    override fun recentContacts(limit: UInt): List<FfiContact> {
        record("recentContacts:$limit")
        return recentContactsImpl(limit)
    }

    override fun touchContact(peer: String) {
        record("touchContact:$peer")
        touchContactImpl(peer)
    }

    override fun renameContact(peer: String, petname: String): FfiContact {
        record("renameContact:$peer")
        return renameContactImpl(peer, petname)
    }

    override fun setFavourite(peer: String, favourite: Boolean): FfiContact {
        record("setFavourite:$peer:$favourite")
        return setFavouriteImpl(peer, favourite)
    }

    override fun confirmContactDevice(peer: String, ed25519: ByteArray): FfiContact {
        record("confirmContactDevice:$peer")
        return confirmContactDeviceImpl(peer, ed25519)
    }

    override fun removeContact(peer: String) {
        record("removeContact:$peer")
        removeContactImpl(peer)
    }

    override fun blockContact(peer: String) {
        record("blockContact:$peer")
        blockContactImpl(peer)
    }

    override fun unblockContact(peer: String) {
        record("unblockContact:$peer")
        unblockContactImpl(peer)
    }

    override fun sendOffer(peer: String, draft: FfiOfferDraft): String {
        record("sendOffer:$peer")
        return sendOfferImpl(peer, draft)
    }

    override fun sendItemToContact(peer: String, itemId: String): String {
        record("sendItemToContact:$peer:$itemId")
        return sendItemToContactImpl(peer, itemId)
    }

    override fun sendHiddenOffer(peer: String, draft: FfiOfferDraft): String {
        record("sendHiddenOffer:$peer")
        return sendHiddenOfferImpl(peer, draft)
    }

    override fun sendHiddenItemToContact(peer: String, itemId: String): String {
        record("sendHiddenItemToContact:$peer:$itemId")
        return sendHiddenItemToContactImpl(peer, itemId)
    }

    override fun withdrawOffer(offerId: String) {
        record("withdrawOffer:$offerId")
        withdrawOfferImpl(offerId)
    }

    override fun dismissOutgoingOffer(offerId: String) {
        record("dismissOutgoingOffer:$offerId")
        dismissOutgoingOfferImpl(offerId)
    }

    override fun listOutgoingOffers(peer: String?): List<FfiOutgoingOffer> {
        record("listOutgoingOffers:$peer")
        return listOutgoingOffersImpl(peer)
    }

    override fun outgoingOffer(offerId: String): FfiOutgoingOffer {
        record("outgoingOffer:$offerId")
        return outgoingOfferImpl(offerId)
    }

    override fun syncInbox(): FfiInboxReport {
        record("syncInbox")
        return syncInboxImpl()
    }

    override fun listRequests(): List<FfiRequest> {
        record("listRequests")
        return listRequestsImpl()
    }

    override fun request(offerId: String): FfiRequest {
        record("request:$offerId")
        return requestImpl(offerId)
    }

    override fun acceptOffer(offerId: String, keep: Boolean): String {
        record("acceptOffer:$offerId:$keep")
        return acceptOfferImpl(offerId, keep)
    }

    override fun acceptOfferWithThumbnails(offerId: String, keep: Boolean, thumbnailer: ContactThumbnailer): String {
        record("acceptOfferWithThumbnails:$offerId:$keep")
        lastThumbnailer = thumbnailer
        return acceptOfferImpl(offerId, keep)
    }

    override fun refuseOffer(offerId: String) {
        record("refuseOffer:$offerId")
        refuseOfferImpl(offerId)
    }

    override fun dismissRequest(offerId: String) {
        record("dismissRequest:$offerId")
        dismissRequestImpl(offerId)
    }

    override fun itemProvenance(itemId: String): FfiProvenance? {
        record("itemProvenance:$itemId")
        return itemProvenanceImpl(itemId)
    }

    private fun unexpected(): Nothing = throw AssertionError("not expected by the test")
}

internal fun joinPrompt(
    sas: String = "482 913",
    inviter: FfiPairingPeer = FfiPairingPeer("PC-Bureau", "windows"),
    members: Int? = 3,
    history: uniffi.tomi_core.FfiHistoryOffer? = null,
    relayAuthority: String = "relay.example.org",
) = FfiJoinPrompt(relayAuthority, sas, inviter, members?.toUShort(), history)

/** A joining that the test drives. Every call is recorded in [events]; `cancel()` also releases a blocked wait. */
internal open class JoinFake(
    private val onWaitForInviter: () -> FfiJoinPrompt = { joinPrompt() },
    private val onConfirm: (Boolean) -> Unit = {},
    private val onWaitDone: () -> FfiJoinOutcome = { FfiJoinOutcome("device-1", "space-1", null) },
) : FfiJoinSession(NoHandle) {
    val events = CopyOnWriteArrayList<String>()
    val cancelled = CountDownLatch(1)
    val closed = CountDownLatch(1)
    val enteredWait = CountDownLatch(1)

    /** When set, [waitForInviter] blocks until `cancel()` and then reports `pairing_cancelled`, like the core does. */
    @Volatile
    var blockUntilCancelled = false

    override fun waitForInviter(): FfiJoinPrompt {
        events += "waitForInviter"
        enteredWait.countDown()
        if (blockUntilCancelled) {
            cancelled.await(10, TimeUnit.SECONDS)
            throw pairingError("pairing_cancelled")
        }
        return onWaitForInviter()
    }

    override fun confirm(importHistory: Boolean) {
        events += "confirm($importHistory)"
        onConfirm(importHistory)
    }

    override fun waitDone(): FfiJoinOutcome {
        events += "waitDone"
        return onWaitDone()
    }

    override fun cancel() {
        events += "cancel"
        cancelled.countDown()
    }

    override fun expiresInMs(): Long = 90_000L

    override fun close() {
        events += "close"
        closed.countDown()
        super.close()
    }
}

/** An invitation that the test drives. */
internal open class InviteFake(
    private val onWaitForPeer: () -> FfiVerifyPrompt = { FfiVerifyPrompt("482 913", FfiPairingPeer("Pixel", "android")) },
    private val onWaitDone: () -> FfiInviteOutcome = { FfiInviteOutcome("device-2", "Pixel", "android", null) },
) : FfiInviteSession(NoHandle) {
    val events = CopyOnWriteArrayList<String>()
    val cancelled = CountDownLatch(1)
    val closed = CountDownLatch(1)
    val enteredWait = CountDownLatch(1)

    @Volatile
    var blockUntilCancelled = false

    override fun code(): String? = "4821-crayon-renard"

    override fun link(): String? = "https://relay.example.org/l/pair#4821-crayon-renard"

    override fun channelId(): String = "4821"

    override fun expiresInMs(): Long = 120_000L

    override fun phase(): InvitePhaseKind = InvitePhaseKind.AWAIT_PEER

    override fun waitForPeer(): FfiVerifyPrompt {
        events += "waitForPeer"
        enteredWait.countDown()
        if (blockUntilCancelled) {
            cancelled.await(10, TimeUnit.SECONDS)
            throw pairingError("pairing_cancelled")
        }
        return onWaitForPeer()
    }

    override fun confirm() {
        events += "confirm"
    }

    override fun waitDone(): FfiInviteOutcome {
        events += "waitDone"
        return onWaitDone()
    }

    override fun cancel() {
        events += "cancel"
        cancelled.countDown()
    }

    override fun close() {
        events += "close"
        closed.countDown()
        super.close()
    }
}

internal val announcement = FfiHistoryAnnouncement("transfer-1", 812u, 340_000_000u)

// --- Contacts: records and the exchange the test drives ----------------------------------------------------------------------------

/** The name the user gave this phone, for the tests that join a space. */
internal const val PHONE_NAME = "Pixel 8"

internal const val PEER = "11111111-2222-4333-8444-555555555555"

internal fun ffiContactDevice(
    key: Byte = 7,
    fingerprint: String = "AAAA BBBB CCCC DDDD",
    capable: Boolean = true,
    confirmed: Boolean = true,
) = FfiContactDevice(ByteArray(32) { key }, fingerprint, capable, confirmed)

internal fun ffiContact(
    peer: String = PEER,
    petname: String = "Léa-PETNAME",
    presented: String = "Léa-PRESENTED",
    state: ContactStateKind = ContactStateKind.ACTIVE,
    level: VerificationLevelKind? = VerificationLevelKind.IN_PERSON,
    devices: List<FfiContactDevice> = listOf(ffiContactDevice()),
    lastUsedMs: Long? = 1_793_836_800_000L,
) = FfiContact(
    peerSpaceId = peer,
    petname = petname,
    presentedName = presented,
    state = state,
    level = level,
    favourite = true,
    blocked = false,
    generation = 3u,
    lastUsedMs = lastUsedMs,
    safetyCode = "9257 6426 4818 1552 7200",
    devices = devices,
    needsVerification = false,
    canSend = state == ContactStateKind.ACTIVE && devices.any { it.confirmed && it.contactCapable },
)

internal fun ffiContactPrompt(
    sas: String = "482 913",
    displayName: String = "Léa-PRESENTED",
    fullCodeRequired: Boolean = false,
) = FfiContactPrompt(
    sas = sas,
    safetyCode = "9257 6426 4818 1552 7200",
    displayName = displayName,
    level = VerificationLevelKind.REMOTE,
    reverify = false,
    fullCodeRequired = fullCodeRequired,
    peerSpaceId = PEER,
    peerDeviceCount = 2u,
)

internal fun ffiProvenance(petname: String = "Léa-PETNAME") =
    FfiProvenance(PEER, petname, VerificationLevelKind.IN_PERSON, 1_793_836_800_000L)

internal fun ffiRequest(offerId: String = "offer-1", withContact: Boolean = true) = FfiRequest(
    offerId = offerId,
    contact = if (withContact) FfiRequestContact(PEER, "Léa-PETNAME", VerificationLevelKind.REMOTE, true) else null,
    status = RequestStatusKind.PENDING,
    receivedAtMs = 10L,
    expiresAtMs = 20L,
    handledElsewhere = false,
    reason = null,
    itemId = null,
    preview = FfiRequestPreview(
        names = listOf("a-SECRET.pdf", "b-SECRET.png"),
        sizes = listOf(5uL, 6uL),
        count = 2u,
        totalBytes = 11uL,
        keepSecs = 3_600uL,
    ),
)

internal fun ffiOutgoingOffer(offerId: String = "offer-2", dismissable: Boolean = true) = FfiOutgoingOffer(
    offerId = offerId,
    peerSpaceId = PEER,
    state = OfferStateKind.NOT_ACCEPTED,
    createdAtMs = 1L,
    atMs = 2L,
    expiresAtMs = 3L,
    nFiles = 2u,
    totalBytes = 99uL,
    names = listOf("x-SECRET.txt", ""),
    withdrawable = false,
    dismissable = dismissable,
)

/** A contact exchange that the test drives, like [InviteFake]. Every call is recorded in [events]; `cancel()` also releases a blocked wait. */
internal open class ContactExchangeFake(
    private val onWaitForPeer: () -> FfiContactPrompt = { ffiContactPrompt() },
    private val onConfirm: (FfiContactConfirm) -> Unit = {},
    private val onWaitDone: () -> FfiContact = { ffiContact() },
) : FfiContactExchange(NoHandle) {
    val events = CopyOnWriteArrayList<String>()
    val confirms = CopyOnWriteArrayList<FfiContactConfirm>()
    val cancelled = CountDownLatch(1)
    val closed = CountDownLatch(1)
    val enteredWait = CountDownLatch(1)

    @Volatile
    var blockUntilCancelled = false

    @Volatile
    var currentPhase = ExchangePhaseKind.AWAIT_PEER

    @Volatile
    var inRemoteMode = false

    override fun code(): String? = "4821-crayon-renard"

    override fun link(): String? = if (inRemoteMode) null else "https://relay.example.org/l/contact#4821-crayon-renard"

    override fun qr(): String? = link()

    override fun mode(): VerificationLevelKind = if (inRemoteMode) VerificationLevelKind.REMOTE else VerificationLevelKind.IN_PERSON

    override fun channelId(): String = "4821"

    override fun expiresInMs(): Long = 120_000L

    override fun phase(): ExchangePhaseKind = currentPhase

    override fun prompt(): FfiContactPrompt? = null

    override fun outcome(): FfiContact? = null

    override fun poll(waitSecs: UInt): ExchangePhaseKind = currentPhase

    override fun waitForPeer(): FfiContactPrompt {
        events += "waitForPeer"
        enteredWait.countDown()
        if (blockUntilCancelled) {
            cancelled.await(10, TimeUnit.SECONDS)
            throw pairingError("pairing_cancelled")
        }
        return onWaitForPeer().also { currentPhase = ExchangePhaseKind.VERIFY }
    }

    override fun confirm(confirm: FfiContactConfirm) {
        events += "confirm"
        confirms += confirm
        onConfirm(confirm)
        currentPhase = ExchangePhaseKind.AWAIT_CONFIRMATION
    }

    override fun waitDone(): FfiContact {
        events += "waitDone"
        enteredWait.countDown()
        if (blockUntilCancelled) {
            cancelled.await(10, TimeUnit.SECONDS)
            throw pairingError("pairing_cancelled")
        }
        return onWaitDone().also { currentPhase = ExchangePhaseKind.DONE }
    }

    override fun cancel() {
        events += "cancel"
        currentPhase = ExchangePhaseKind.CANCELLED
        cancelled.countDown()
    }

    override fun close() {
        events += "close"
        closed.countDown()
        super.close()
    }
}
