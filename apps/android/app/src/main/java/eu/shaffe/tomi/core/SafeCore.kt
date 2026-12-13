package eu.shaffe.tomi.core

import kotlinx.coroutines.CancellationException

/**
 * Runs a call on the core without ever letting its failure reach the process: a network error, a storage error, a Keystore error or a
 * panic of the Rust side must be a message for the user, not a crash (the UI calls the core from `viewModelScope`, where an uncaught
 * exception ends the app).
 *
 * Returns true when [block] ended normally. Any [Exception] other than a cancellation runs [onFailure] (to tell the user) and returns
 * false; a cancellation is always rethrown, so structured concurrency keeps working. Nothing is logged: the message of a failure may
 * carry a path or an identifier, and the core handles secrets.
 */
suspend fun safeCore(onFailure: suspend () -> Unit = {}, block: suspend () -> Unit): Boolean = try {
    block()
    true
} catch (e: CancellationException) {
    throw e
} catch (_: Exception) {
    onFailure()
    false
}

/** Same as [safeCore], returning the result of [block] or null on any non-cancellation failure. */
suspend fun <T> safeCoreOrNull(block: suspend () -> T): T? = try {
    block()
} catch (e: CancellationException) {
    throw e
} catch (_: Exception) {
    null
}

/** The `content://` URI of the decrypted file of [slot] (decrypted on demand), or null when unavailable or on error. */
suspend fun TomiCore.attachmentUriOrNull(itemId: String, slot: Int): String? =
    safeCoreOrNull { attachmentUri(itemId, slot) }
