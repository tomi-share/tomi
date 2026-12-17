package eu.shaffe.tomi.core

import uniffi.tomi_core.ContactStateKind
import uniffi.tomi_core.ExchangePhaseKind
import uniffi.tomi_core.FfiContact
import uniffi.tomi_core.FfiContactDevice
import uniffi.tomi_core.FfiInboxReport
import uniffi.tomi_core.FfiOutgoingOffer
import uniffi.tomi_core.FfiProvenance
import uniffi.tomi_core.FfiRequest
import uniffi.tomi_core.FfiRequestContact
import uniffi.tomi_core.FfiRequestPreview
import uniffi.tomi_core.OfferStateKind
import uniffi.tomi_core.RequestStatusKind
import uniffi.tomi_core.VerificationLevelKind
import java.time.Duration
import java.time.Instant

/*
 * The UniFFI records of the contacts of the Rust core, as the app's own model. Like RealCoreMapping.kt, these conversions are the only place
 * where the generated records are read, and each one is dropped as soon as it is converted: the `toString()` of a generated data class prints
 * every field, the names of the contacts and of the files included. Nothing here logs, formats or keeps a record. The prompt of an exchange
 * (the verification code) is converted in RealContactExchange.kt only.
 */

internal fun VerificationLevelKind.toDomain(): VerificationLevel = when (this) {
    VerificationLevelKind.IN_PERSON -> VerificationLevel.InPerson
    VerificationLevelKind.REMOTE -> VerificationLevel.Remote
}

internal fun VerificationLevel.toFfi(): VerificationLevelKind = when (this) {
    VerificationLevel.InPerson -> VerificationLevelKind.IN_PERSON
    VerificationLevel.Remote -> VerificationLevelKind.REMOTE
}

internal fun ExchangePhaseKind.toDomain(): ExchangePhase = when (this) {
    ExchangePhaseKind.AWAIT_PEER -> ExchangePhase.AwaitPeer
    ExchangePhaseKind.VERIFY -> ExchangePhase.Verify
    ExchangePhaseKind.AWAIT_CONFIRMATION -> ExchangePhase.AwaitConfirmation
    ExchangePhaseKind.COMPLETING -> ExchangePhase.Completing
    ExchangePhaseKind.DONE -> ExchangePhase.Done
    ExchangePhaseKind.CANCELLED -> ExchangePhase.Cancelled
    ExchangePhaseKind.FAILED -> ExchangePhase.Failed
}

/** A removed link is never listed; if the core ever handed one over, nothing could be sent to it: it reads as suspended. */
private fun ContactStateKind.toDomain(): ContactLinkState = when (this) {
    ContactStateKind.ACTIVE -> ContactLinkState.Active
    ContactStateKind.SUSPENDED, ContactStateKind.REMOVED -> ContactLinkState.Suspended
}

private fun RequestStatusKind.toDomain(): RequestStatus = when (this) {
    RequestStatusKind.PENDING -> RequestStatus.Pending
    RequestStatusKind.ACCEPTING -> RequestStatus.Accepting
    RequestStatusKind.ACCEPTED -> RequestStatus.Accepted
    RequestStatusKind.REFUSED -> RequestStatus.Refused
    RequestStatusKind.REJECTED -> RequestStatus.Rejected
    RequestStatusKind.EXPIRED -> RequestStatus.Expired
}

private fun OfferStateKind.toDomain(): OfferState = when (this) {
    OfferStateKind.UPLOADING -> OfferState.Uploading
    OfferStateKind.PENDING -> OfferState.Pending
    OfferStateKind.ACCEPTED -> OfferState.Accepted
    OfferStateKind.NOT_ACCEPTED -> OfferState.NotAccepted
    OfferStateKind.WITHDRAWN -> OfferState.Withdrawn
    OfferStateKind.FAILED -> OfferState.Failed
}

/** A size or a count of the core, clamped: a value above `Long.MAX_VALUE` cannot exist (the offers are a few hundred MiB). */
internal fun ULong.toLongClamped(): Long = if (this > Long.MAX_VALUE.toULong()) Long.MAX_VALUE else toLong()

internal fun UInt.toIntClamped(): Int = if (this > Int.MAX_VALUE.toUInt()) Int.MAX_VALUE else toInt()

private fun FfiContactDevice.toDomain(): ContactDevice = ContactDevice(ed25519.copyOf(), fingerprint, contactCapable, confirmed)

internal fun FfiContact.toDomain(): Contact = Contact(
    peerSpaceId = peerSpaceId,
    petname = petname,
    presentedName = presentedName,
    state = state.toDomain(),
    level = level?.toDomain(),
    favourite = favourite,
    blocked = blocked,
    lastUsed = lastUsedMs?.let(Instant::ofEpochMilli),
    safetyCode = SafetyCode(safetyCode),
    devices = devices.map { it.toDomain() },
    needsVerification = needsVerification,
    canSend = canSend,
    canSendHidden = canSendHidden,
)

private fun FfiRequestContact.toDomain(): RequestSender = RequestSender(peerSpaceId, petname, level?.toDomain())

private fun FfiRequestPreview.toDomain(): RequestPreview = RequestPreview(
    // `names` and `sizes` are parallel lists; a size the core did not give reads as 0.
    files = if (hidden) emptyList() else names.mapIndexed { i, name -> RequestFile(name, sizes.getOrNull(i)?.toLongClamped() ?: 0L) },
    totalBytes = totalBytes.toLongClamped(),
    keepSuggestion = keepSecs?.let { Duration.ofSeconds(it.toLongClamped()) },
    message = OfferMessage(title = title.nonEmpty(), text = text.nonEmpty(), markdown = markdown, url = url.nonEmpty()),
    hidden = hidden,
    fileCount = count.toIntClamped(),
    hasExecutable = hasExecutable,
)

/** An empty string of the core reads as none. */
private fun String?.nonEmpty(): String? = this?.takeIf { it.isNotEmpty() }

internal fun FfiRequest.toDomain(): ContactRequest = ContactRequest(
    offerId = offerId,
    from = contact?.toDomain(),
    status = status.toDomain(),
    receivedAt = Instant.ofEpochMilli(receivedAtMs),
    expiresAt = Instant.ofEpochMilli(expiresAtMs),
    handledElsewhere = handledElsewhere,
    reason = reason,
    itemId = itemId,
    preview = preview?.toDomain(),
)

internal fun FfiOutgoingOffer.toDomain(): OutgoingOffer = OutgoingOffer(
    offerId = offerId,
    peerSpaceId = peerSpaceId,
    state = state.toDomain(),
    createdAt = Instant.ofEpochMilli(createdAtMs),
    changedAt = Instant.ofEpochMilli(atMs),
    expiresAt = Instant.ofEpochMilli(expiresAtMs),
    fileCount = nFiles.toIntClamped(),
    totalBytes = totalBytes.toLongClamped(),
    names = names,
    withdrawable = withdrawable,
    dismissable = dismissable,
    message = OfferMessage(title = title.nonEmpty(), text = text.nonEmpty(), markdown = markdown, url = url.nonEmpty()),
    hasMessage = hasMessage,
    sizes = sizes.map { it.toLongClamped() },
    hidden = hidden,
)

internal fun FfiInboxReport.toDomain(): InboxReport = InboxReport(
    newRequests = newRequests.toIntClamped(),
    rejected = rejected.toIntClamped(),
    replayed = replayed.toIntClamped(),
    closed = closed.toIntClamped(),
    offline = offline,
    failed = failed.toIntClamped(),
)

internal fun FfiProvenance.toDomain(): Provenance = Provenance(peerSpaceId, petname, level.toDomain(), Instant.ofEpochMilli(atMs))
