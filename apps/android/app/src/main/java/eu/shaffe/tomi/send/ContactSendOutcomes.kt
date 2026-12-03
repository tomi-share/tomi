package eu.shaffe.tomi.send

import eu.shaffe.tomi.core.ContactFailure
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow

/**
 * How a send to a contact ended when the background job could not hand it to the core. Success is not published: the offer is then in the list of
 * the sent offers. The job has no screen, so the failure is told by the feed ([failures]): as a snackbar that never names the contact, a file or a
 * path (only the [ContactFailure] is carried).
 *
 * The last failure is kept until a screen has shown it ([shown]), so that one that happens while the feed is not on screen is not lost.
 */
class ContactSendOutcomes {
    private val flow = MutableSharedFlow<ContactFailure>(replay = 1, extraBufferCapacity = 8, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    val failures: SharedFlow<ContactFailure> = flow

    fun publish(failure: ContactFailure) {
        flow.tryEmit(failure)
    }

    /**
     * Files that were queued for a contact and never handed to the core are gone (the start-up purge deleted [drafts] drafts after 24 h): says so
     * once, as an interrupted upload. Nothing when there were none.
     */
    fun publishInterrupted(drafts: Int) {
        if (drafts > 0) publish(ContactFailure.SendInterrupted)
    }

    /** The failure that was just collected has been shown: it is not replayed to the next collector. */
    fun shown() {
        flow.resetReplayCache()
    }
}
