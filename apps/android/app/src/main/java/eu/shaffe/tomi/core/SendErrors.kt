package eu.shaffe.tomi.core

import uniffi.tomi_core.TomiException

/** What a failed send says about itself, beyond "failed". */
object SendErrors {
    /** Start of the reason of the core's `invalid_input` when the files do not fit the limits the relay announced (`TOO_LARGE_FOR_RELAY`). */
    const val TOO_LARGE_FOR_RELAY = "too_large_for_relay"

    /**
     * The core refused the files before queuing anything: too many, one too large, or too much in all for the relay, which may be set lower than
     * what the app offers. Sending them again would be refused again; fewer or smaller files would not.
     */
    fun isTooLargeForRelay(e: Throwable): Boolean = e is TomiException.InvalidInput && e.reason.startsWith(TOO_LARGE_FOR_RELAY)
}
