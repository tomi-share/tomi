package eu.shaffe.tomi.core

import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import uniffi.tomi_core.FfiContactConfirm
import uniffi.tomi_core.FfiContactExchange
import uniffi.tomi_core.FfiContactPrompt
import uniffi.tomi_core.TomiException
import java.util.concurrent.atomic.AtomicBoolean

/**
 * [ContactExchangeSession] over the UniFFI object of the Rust core (`FfiContactExchange`, crates/core/src/ffi/contacts.rs), written like
 * [RealInviteSession].
 *
 * The raw record of the core (`FfiContactPrompt`) carries the verification code and the safety code in a `toString()`: it is read here and
 * nowhere else, converted on the line that receives it, and goes out of scope there. The handle is released (`close()`) when the exchange is
 * over, as the core asks: dropping it closes nothing at the relay, and the device only starts another exchange once this one is cancelled,
 * over or released.
 */
internal class RealContactExchange(
    private val exchange: FfiContactExchange,
    private val bridge: BlockingBridge,
    private val retryDelaysMs: List<Long> = PairingErrors.DEFAULT_RETRY_DELAYS_MS,
) : ContactExchangeSession {
    private val released = AtomicBoolean(false)

    /** The channel is closed at the relay once, whoever asks first (a cancelled wait and the user's "Cancel" may come together). */
    private val cancelSent = AtomicBoolean(false)

    /** The phase the exchange was in when it was released: a released handle answers nothing. */
    @Volatile
    private var lastPhase: ExchangePhase = ExchangePhase.AwaitPeer

    override val mode: VerificationLevel = exchange.mode().toDomain()

    override val channelId: String = exchange.channelId()

    override fun code(): SensitiveText? = readWhileAlive { exchange.code() }?.let(::SensitiveText)

    override fun qr(): SensitiveText? = readWhileAlive { exchange.qr() }?.let(::SensitiveText)

    override fun expiresInMs(): Long = readWhileAlive { exchange.expiresInMs() } ?: 0L

    override fun phase(): ExchangePhase = readWhileAlive { exchange.phase().toDomain() } ?: lastPhase

    override suspend fun awaitPeer(): ContactExchangePrompt {
        val prompt = try {
            bridge.call(onCancel = ::abort) { PairingErrors.retryingTransient(retryDelaysMs) { exchange.waitForPeer() } }
        } catch (e: TomiException) {
            release()
            throw ContactErrors.exception(e)
        }
        return prompt.toDomain()
    }

    override suspend fun confirm(petname: String?, fullCodeCompared: Boolean) {
        try {
            bridge.quick { exchange.confirm(FfiContactConfirm(petname = petname, fullCodeCompared = fullCodeCompared)) }
        } catch (e: TomiException) {
            // "Not the moment" (InvalidInput), a remote re-verification whose full code was not compared and the transient errors leave
            // the exchange alive: the caller may try again.
            if (!survives(e)) release()
            throw ContactErrors.exception(e)
        }
    }

    override suspend fun awaitDone(): Contact {
        val contact = try {
            bridge.call(onCancel = ::abort) { PairingErrors.retryingTransient(retryDelaysMs) { exchange.waitDone() } }
        } catch (e: TomiException) {
            release()
            throw ContactErrors.exception(e)
        }
        val domain = contact.toDomain()
        release()
        return domain
    }

    override suspend fun cancel() {
        withContext(NonCancellable) { bridge.quick { abort() } }
    }

    /** Closes the channel at the relay (a network call) and releases the handle. Idempotent. Blocks: background thread. */
    internal fun abort() {
        if (released.get()) return
        if (cancelSent.compareAndSet(false, true)) {
            try {
                exchange.cancel()
            } catch (_: Exception) {
                // The exchange is being dropped anyway.
            }
        }
        release()
    }

    private fun release() {
        if (!released.compareAndSet(false, true)) return
        try {
            lastPhase = exchange.phase().toDomain()
        } catch (_: Exception) {
            // Keeps the last one that was seen.
        }
        try {
            exchange.close()
        } catch (_: Exception) {
            // Already destroyed.
        }
    }

    private fun survives(e: TomiException): Boolean =
        PairingErrors.isTransient(e) || e is TomiException.InvalidInput || (e is TomiException.Crypto && e.code == CODE_FULL_CODE_REQUIRED)

    /** The snapshots answer at once, but a destroyed handle throws: an exchange that is over has nothing to show. */
    private fun <T> readWhileAlive(read: () -> T): T? {
        if (released.get()) return null
        return try {
            read()
        } catch (_: IllegalStateException) {
            null
        }
    }

    private companion object {
        const val CODE_FULL_CODE_REQUIRED = "full_code_required"
    }
}

/** The prompt of the core as the app's model. The record carries the codes in a `toString()`: it ends here. */
private fun FfiContactPrompt.toDomain(): ContactExchangePrompt = ContactExchangePrompt(
    verificationCode = VerificationCode(sas),
    safetyCode = SafetyCode(safetyCode),
    displayName = displayName,
    level = level.toDomain(),
    reverify = reverify,
    fullCodeRequired = fullCodeRequired,
    peerSpaceId = peerSpaceId,
    peerDeviceCount = peerDeviceCount.toIntClamped(),
)
