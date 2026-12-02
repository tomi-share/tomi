package eu.shaffe.tomi.ui.contacts

import android.os.SystemClock
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.core.ContactExchangeSession
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.SensitiveText
import eu.shaffe.tomi.core.VerificationLevel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch

/**
 * "Add a contact" (and "Verify again" when [reverifyPeer] is given): this device and another person's device exchange a code, compare it and
 * link. The course of it is [ContactExchangeFlow]; this class runs it on the screen.
 *
 * Scoped to its screen (the navigation entry), not to the activity: leaving the screen, by any way, closes the exchange at the relay
 * ([onCleared]), on [appScope] so that the channel is closed even though this view model is going away. A rotation of the device does not.
 *
 * Nothing typed or shown here is kept anywhere: the codes, the name of the other person and the name typed for them live in the state of the
 * flow and in the composition, never in a saved state, a log or a message. The state prints as redacted.
 *
 * @param relay the relay of this device, `host[:port]`: both sides of an exchange are on the same relay, and the screen says which.
 * @param appScope the scope that outlives this screen.
 */
class AddContactViewModel(
    core: ContactsCore,
    relay: suspend () -> String?,
    appScope: CoroutineScope,
    val reverifyPeer: String? = null,
    now: () -> Long = SystemClock::elapsedRealtime,
) : ViewModel() {
    private val flow = ContactExchangeFlow(
        core = core,
        scope = viewModelScope,
        now = now,
        discard = { open -> close(open, appScope) },
        relayAuthority = relay,
        reverifyPeer = reverifyPeer,
    )

    val state: StateFlow<AddContactState> = flow.state

    /** What this person calls the contact being verified again, for the title; null for a new contact or until it is read. */
    val targetName: StateFlow<String?> = flow.targetName

    init {
        flow.start()
    }

    fun selectMode(level: VerificationLevel) = flow.selectMode(level)

    fun continueFromMode() = flow.continueFromMode()

    fun savePresentedName(raw: String) = flow.savePresentedName(raw)

    fun confirmLiveCall() = flow.confirmLiveCall()

    fun showMyCode() = flow.showMyCode()

    fun enterCode() = flow.enterCode()

    /** The code was typed and "Connect" pressed. */
    fun submitCode(text: SensitiveText) = flow.submitCode(text)

    /** The code was read from a QR code (in person only). */
    fun submitScanned(text: SensitiveText) = flow.submitScanned(text)

    /** "Identical": the codes match. [petname] is what this person calls the contact. */
    fun confirm(petname: String, fullCodeCompared: Boolean) = flow.confirm(petname, fullCodeCompared)

    /** "Different": the codes do not match. */
    fun different() = flow.different()

    fun retry() = flow.retry()

    /** One step back, closing any open exchange; false when the screen has nowhere to go back to and should leave. */
    fun back(): Boolean = flow.back()

    /** The screen is left: the exchange is closed at the relay. */
    fun abort() = flow.abort()

    override fun onCleared() {
        flow.abort()
    }

    private fun close(open: ContactExchangeSession, scope: CoroutineScope) {
        scope.launch {
            try {
                open.cancel()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // The channel then expires at the relay by itself.
            }
        }
    }
}
