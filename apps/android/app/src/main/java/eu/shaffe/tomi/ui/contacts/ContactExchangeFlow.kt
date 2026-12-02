package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactExchangeSession
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.SafetyCode
import eu.shaffe.tomi.core.SensitiveText
import eu.shaffe.tomi.core.VerificationCode
import eu.shaffe.tomi.core.VerificationLevel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * What the "Add a contact" screen shows (docs/contacts-direct-sharing.md 9, spec/contacts-v1.md 4.6). The steps, in order:
 *
 * ```
 * ChooseMode -> [PresentedName] -> [LiveCall, remote only] -> ChooseRole -> Starting -> ShowCode ----+
 *                                                              |                                   |
 *                                                              +-> EnterCode -> Connecting ---------+-> Verify -> Confirming -> Done
 * ```
 *
 * Every code, the safety code and every name is wrapped or redacted: no state prints one, so a log line or a `"$state"` cannot leak it. In a
 * remote exchange no state carries a QR code or a link, and nothing on the screen copies or shares a code: it is read aloud, nothing more.
 */
sealed interface AddContactState {
    /** The number of the step among [TOTAL_STEPS] ("Step 2 of 3"), or null for the screens that are not one of them. */
    val step: Int? get() = null

    /** Step 1: in person or on a live call. [checking]: the name this person presents is being looked up. */
    data class ChooseMode(val selected: VerificationLevel = VerificationLevel.InPerson, val checking: Boolean = false) : AddContactState {
        override val step: Int get() = 1
    }

    /** The name this person presents is not set yet: an exchange does not start without it. It is not the name of a device. */
    data class PresentedName(
        val mode: VerificationLevel,
        /** What was typed cannot be used (nothing left once trimmed). */
        val invalid: Boolean = false,
        val saving: Boolean = false,
        /** The core refused the name or could not store it. */
        val failure: ContactFailure? = null,
    ) : AddContactState

    /** Remote only: nothing is shown or typed before the person says they are on a live call with the other one. */
    data class LiveCall(val mode: VerificationLevel) : AddContactState {
        override val step: Int get() = 2
    }

    /** Step 2: show a code, or enter the code of the other person. */
    data class ChooseRole(val mode: VerificationLevel) : AddContactState {
        override val step: Int get() = 2
    }

    /** Step 2, joiner: the code is typed or scanned. A scan is offered in person only ([canScan]). */
    data class EnterCode(val mode: VerificationLevel, val invalid: Boolean = false, val joining: Boolean = false) : AddContactState {
        override val step: Int get() = 2
        val canScan: Boolean get() = mode == VerificationLevel.InPerson
    }

    /** Step 2, inviter: the channel is being opened at the relay. */
    data class Starting(val mode: VerificationLevel) : AddContactState {
        override val step: Int get() = 2
    }

    /**
     * Step 2, inviter: the code (and, in person, its QR code) is on screen until [deadlineElapsedMs] (`SystemClock.elapsedRealtime()` time base).
     * [qr] is null in a remote exchange, whatever the session says.
     */
    data class ShowCode(
        val mode: VerificationLevel,
        val code: SensitiveText,
        val qr: SensitiveText?,
        val deadlineElapsedMs: Long,
    ) : AddContactState {
        override val step: Int get() = 2
    }

    /** Step 2, joiner: the code was accepted, the other person has not said hello yet. */
    data class Connecting(val mode: VerificationLevel) : AddContactState {
        override val step: Int get() = 2
    }

    /**
     * Step 3: the two people compare. [displayName] is what the other person CLAIMS to be called. [petname] is what the name of the contact starts as
     * (the name of an existing contact, else the one they present, sanitised like any contact name). [fullCodeRequired]: all 20 digits of [safetyCode]
     * are read aloud and compared, and nothing can be confirmed before. [notice] is a refusal the exchange survived (it is still open).
     */
    data class Verify(
        val mode: VerificationLevel,
        /** The level the link will have if confirmed: the weaker of the two declared modes. */
        val level: VerificationLevel,
        val verificationCode: VerificationCode,
        val safetyCode: SafetyCode,
        val displayName: String,
        val petname: String,
        val reverify: Boolean,
        val fullCodeRequired: Boolean,
        /** The relay both sides use, `host[:port]`, when this device knows it. */
        val relayAuthority: String?,
        val notice: ContactFailure? = null,
    ) : AddContactState {
        override val step: Int get() = 3

        override fun toString(): String = "Verify(mode=$mode, level=$level, reverify=$reverify, fullCodeRequired=$fullCodeRequired, <redacted>)"
    }

    /** Step 3: this side confirmed; the link exists once the other side did too. */
    data class Confirming(val mode: VerificationLevel) : AddContactState {
        override val step: Int get() = 3
    }

    /** The link is stored. [reverified]: an existing link was verified again. */
    data class Done(val contact: Contact, val reverified: Boolean) : AddContactState

    /** The exchange is over without a link. [otherPerson]: the code was the one of somebody else than the contact being verified again. */
    data class Failed(val reason: ContactFailure, val otherPerson: Boolean = false) : AddContactState

    companion object {
        const val TOTAL_STEPS = 3
    }
}

/** The words of a failed exchange: one per [ContactFailure] ([ContactMessages]), and one for a code that belongs to somebody else. */
object AddContactMessages {
    @StringRes
    fun of(failed: AddContactState.Failed): Int =
        if (failed.otherPerson) R.string.contact_add_error_other_person else ContactMessages.of(failed.reason)
}

/** What a person may type as the name they present: 1 to 64 characters and 256 bytes (UTF-8), no control character (the core refuses anything else). */
object PresentedNameInput {
    const val MAX_CHARACTERS = 64
    const val MAX_BYTES = 256

    /** [raw] as it can be kept while typing: control characters removed, then cut so that it fits, never inside a character. */
    fun clamp(raw: String): String {
        val out = StringBuilder()
        var bytes = 0
        var characters = 0
        var i = 0
        while (i < raw.length) {
            val cp = raw.codePointAt(i)
            i += Character.charCount(cp)
            if (Character.isISOControl(cp)) continue
            val size = String(Character.toChars(cp)).toByteArray(Charsets.UTF_8).size
            if (characters + 1 > MAX_CHARACTERS || bytes + size > MAX_BYTES) break
            characters++
            bytes += size
            out.appendCodePoint(cp)
        }
        return out.toString()
    }

    /** The name to hand to the core, or null when there is nothing left once trimmed. */
    fun submitted(raw: String): String? = clamp(raw).trim().takeIf { it.isNotEmpty() }
}

/**
 * The course of "Add a contact", free of Android so that it can be tested ([AddContactViewModel] runs it on the screen).
 *
 * Failures follow what the adapter does with the exchange ([eu.shaffe.tomi.core.RealContactExchange]):
 * - [ContactFailure.FullCodeRequired] at the confirmation leaves the exchange open: the comparison stays on screen;
 * - a network failure at the confirmation does NOT undo it: the core already stored this side's confirmation and sends it later, so the flow stays
 *   on "waiting for the other person" and waits for the link ([ContactExchangeSession.awaitDone] retries transient errors itself);
 * - any failure of the wait for the other person, and any other failure of the confirmation, ends it. The session is then closed again here
 *   ([discard], idempotent: closing an exchange that is over does nothing), so that no path leaves a channel open at the relay.
 *
 * Leaving ([abort]) or going back closes the session. Starting an exchange is never cancelled half way: the core runs it to its end, so
 * the session that comes back after the user left is closed at once instead of being lost.
 *
 * @param scope the work of the screen: cancelled when the screen goes.
 * @param now `SystemClock.elapsedRealtime()`: the countdown of the code does not follow the clock of the device.
 * @param discard closes a session at the relay without waiting, on a scope that outlives the screen.
 * @param relayAuthority the relay of this device, `host[:port]`, for the line that says both sides use the same one.
 * @param reverifyPeer the contact being verified again: the screen says so, and a code of anybody else is refused (the core compares the anchors
 * itself and answers `full_code_required` for a remote re-verification).
 */
internal class ContactExchangeFlow(
    private val core: ContactsCore,
    private val scope: CoroutineScope,
    private val now: () -> Long,
    private val discard: (ContactExchangeSession) -> Unit,
    private val relayAuthority: suspend () -> String? = { null },
    val reverifyPeer: String? = null,
) {
    private val mutableState = MutableStateFlow<AddContactState>(AddContactState.ChooseMode())
    val state: StateFlow<AddContactState> = mutableState.asStateFlow()

    private val mutableTarget = MutableStateFlow<String?>(null)

    /** What this person calls the contact being verified again, once the core told. Null for a new contact. Not printed anywhere. */
    val targetName: StateFlow<String?> = mutableTarget.asStateFlow()

    /** Bumped by every action that starts or abandons a piece of work: a late answer of an earlier one is dropped. */
    private var generation = 0
    private var aborted = false
    private var session: ContactExchangeSession? = null
    private var job: Job? = null

    /** The mode of the exchange being prepared. */
    private var chosen = VerificationLevel.InPerson

    /** Looks up the contact being verified again. Once, when the screen appears. */
    fun start() {
        val peer = reverifyPeer ?: return
        scope.launch {
            try {
                mutableTarget.value = core.contact(peer).petname
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // The title stays generic.
            }
        }
    }

    fun selectMode(level: VerificationLevel) {
        val current = state.value as? AddContactState.ChooseMode ?: return
        if (!current.checking) mutableState.value = current.copy(selected = level)
    }

    /** "Continue" of step 1: the name this person presents is needed before anything else. */
    fun continueFromMode() {
        val current = state.value as? AddContactState.ChooseMode ?: return
        if (current.checking) return
        chosen = current.selected
        val mode = chosen
        val gen = ++generation
        mutableState.value = current.copy(checking = true)
        launchWork {
            val name = try {
                core.presentedName()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                fail(gen, null, reasonOf(e))
                return@launchWork
            }
            publish(gen, if (name == null) AddContactState.PresentedName(mode) else afterName(mode))
        }
    }

    /** Saves the name this person presents ([PresentedNameInput]); the exchange goes on once the core stored it. */
    fun savePresentedName(raw: String) {
        val current = state.value as? AddContactState.PresentedName ?: return
        if (current.saving) return
        val name = PresentedNameInput.submitted(raw)
        if (name == null) {
            mutableState.value = current.copy(invalid = true)
            return
        }
        val mode = current.mode
        val gen = ++generation
        mutableState.value = current.copy(invalid = false, saving = true, failure = null)
        launchWork {
            try {
                core.setPresentedName(name)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                publish(gen, AddContactState.PresentedName(mode, failure = reasonOf(e)))
                return@launchWork
            }
            publish(gen, afterName(mode))
        }
    }

    /** "I'm on a call": only now can a code be shown or typed in a remote exchange. */
    fun confirmLiveCall() {
        val current = state.value as? AddContactState.LiveCall ?: return
        generation++
        mutableState.value = AddContactState.ChooseRole(current.mode)
    }

    /** "Show my code": this device invites, the other person types or scans. */
    fun showMyCode() {
        val current = state.value as? AddContactState.ChooseRole ?: return
        val mode = current.mode
        val gen = ++generation
        mutableState.value = AddContactState.Starting(mode)
        launchWork {
            val made = try {
                create(gen) { core.startInvite(mode) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                failToStart(gen, mode, reasonOf(e))
                return@launchWork
            } ?: return@launchWork
            session = made
            val code = made.code()
            if (code == null) {
                fail(gen, made, ContactFailure.Unexpected)
                return@launchWork
            }
            // A remote exchange has no QR code and no link: nothing of the kind reaches the screen, whatever the session answers.
            val qr = if (mode == VerificationLevel.InPerson) made.qr() else null
            publish(gen, AddContactState.ShowCode(mode, code, qr, now() + made.expiresInMs()))
            drive(made, gen, mode)
        }
    }

    /** "Enter their code": the code is typed (or scanned, in person). */
    fun enterCode() {
        val current = state.value as? AddContactState.ChooseRole ?: return
        generation++
        mutableState.value = AddContactState.EnterCode(current.mode)
    }

    /** The code was typed. Nothing is joined unless the person pressed "Connect". */
    fun submitCode(text: SensitiveText) = join(text)

    /** The code was read from a QR code. Scanning exists in person only: in a remote exchange this does nothing. */
    fun submitScanned(text: SensitiveText) {
        if ((state.value as? AddContactState.EnterCode)?.canScan != true) return
        join(text)
    }

    private fun join(text: SensitiveText) {
        val current = state.value as? AddContactState.EnterCode ?: return
        if (current.joining) return
        if (text.isBlank) {
            mutableState.value = current.copy(invalid = true)
            return
        }
        val mode = current.mode
        val gen = ++generation
        mutableState.value = current.copy(invalid = false, joining = true)
        launchWork {
            val made = try {
                create(gen) { core.join(text, mode) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                val reason = reasonOf(e)
                // A code or a link that cannot be read (a pairing code, a link of another relay...) consumed nothing: the person can fix it.
                if (reason == ContactFailure.InvalidCode) {
                    publish(gen, AddContactState.EnterCode(mode, invalid = true))
                } else {
                    failToStart(gen, mode, reason)
                }
                return@launchWork
            } ?: return@launchWork
            session = made
            publish(gen, AddContactState.Connecting(mode))
            drive(made, gen, mode)
        }
    }

    /**
     * "Identical". [petname] is what the person calls the contact, [fullCodeCompared] their tick on "I compared all 20 digits". Nothing is sent
     * to the core when the full code is required and not ticked (the screen does not even enable the button).
     */
    fun confirm(petname: String, fullCodeCompared: Boolean) {
        val current = state.value as? AddContactState.Verify ?: return
        val open = session ?: return
        val name = PetnameInput.submitted(petname) ?: return
        if (current.fullCodeRequired && !fullCodeCompared) {
            mutableState.value = current.copy(notice = ContactFailure.FullCodeRequired)
            return
        }
        val gen = ++generation
        mutableState.value = AddContactState.Confirming(current.mode)
        launchWork {
            try {
                open.confirm(name, fullCodeCompared)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                val reason = reasonOf(e)
                when (reason) {
                    // The exchange survives this (the adapter keeps it): the comparison stays, with the reason.
                    ContactFailure.FullCodeRequired -> {
                        publish(gen, current.copy(notice = reason))
                        return@launchWork
                    }
                    // The core stored the confirmation before the network failed and sends it later: this side HAS confirmed, so it waits for the link.
                    ContactFailure.Network -> Unit
                    else -> {
                        fail(gen, open, reason)
                        return@launchWork
                    }
                }
            }
            val contact = try {
                open.awaitDone()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                fail(gen, open, reasonOf(e))
                return@launchWork
            }
            // The adapter released the session when the link was stored.
            if (gen == generation) session = null
            publish(gen, AddContactState.Done(contact, current.reverify || reverifyPeer != null))
        }
    }

    /** "Different": the codes do not match. Nothing was given to anybody; the exchange is closed. */
    fun different() {
        if (state.value !is AddContactState.Verify) return
        fail(++generation, session, ContactFailure.WrongCode)
    }

    /**
     * The system back or a "Cancel": one step back, with any open session closed. False when there is nowhere to go back to (the screen leaves).
     * True and nothing done while this side's confirmation is out ([AddContactState.Confirming]).
     */
    fun back(): Boolean {
        val target: AddContactState = when (state.value) {
            is AddContactState.ChooseMode, is AddContactState.Done -> return false
            // This side's confirmation went out: back is ignored for the short wait, the "Cancel" button and the close button still leave.
            is AddContactState.Confirming -> return true
            is AddContactState.PresentedName, is AddContactState.LiveCall, is AddContactState.ChooseRole, is AddContactState.Failed ->
                AddContactState.ChooseMode(chosen)
            is AddContactState.EnterCode, is AddContactState.Starting, is AddContactState.ShowCode, is AddContactState.Connecting,
            is AddContactState.Verify,
            -> AddContactState.ChooseRole(chosen)
        }
        generation++
        job?.cancel()
        closeSession()
        mutableState.value = target
        return true
    }

    /** "Try again" after a failure: from the start, so that the name and the live-call checks are made again. */
    fun retry() {
        if (state.value !is AddContactState.Failed) return
        generation++
        mutableState.value = AddContactState.ChooseMode(chosen)
    }

    /** The screen is left: nothing is waited for any more and the open session is closed at the relay. */
    fun abort() {
        aborted = true
        generation++
        job?.cancel()
        job = null
        closeSession()
    }

    private fun afterName(mode: VerificationLevel): AddContactState =
        if (mode == VerificationLevel.Remote) AddContactState.LiveCall(mode) else AddContactState.ChooseRole(mode)

    private fun launchWork(block: suspend () -> Unit) {
        job = scope.launch { block() }
    }

    private fun publish(gen: Int, next: AddContactState) {
        if (gen == generation && !aborted) mutableState.value = next
    }

    /**
     * Opens a session with [make]. It is never cancelled half way: if the screen went away or the person went back meanwhile, the session that
     * comes back is closed here and null is returned. A failure of [make] is thrown.
     */
    private suspend fun create(gen: Int, make: suspend () -> ContactExchangeSession): ContactExchangeSession? {
        var made: ContactExchangeSession? = null
        try {
            withContext(NonCancellable) { made = make() }
        } catch (e: CancellationException) {
            made?.let(discard)
            throw e
        }
        val opened = made ?: return null
        if (gen != generation || aborted) {
            discard(opened)
            return null
        }
        return opened
    }

    /** Waits for the other person to say hello, then puts the comparison on screen. */
    private suspend fun drive(open: ContactExchangeSession, gen: Int, mode: VerificationLevel) {
        val prompt = try {
            open.awaitPeer()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            fail(gen, open, reasonOf(e))
            return
        }
        if (gen != generation || aborted) {
            discard(open)
            return
        }
        if (reverifyPeer != null && prompt.peerSpaceId != reverifyPeer) {
            // Somebody else's code: the link being verified again is not touched, and nothing is confirmed.
            fail(gen, open, ContactFailure.WrongCode, otherPerson = true)
            return
        }
        // An existing contact keeps its name, whether or not this was opened for it (confirming with the name they present would rename it).
        val known = try {
            core.contact(prompt.peerSpaceId).petname
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Not a contact (yet): the name they present is the start.
            null
        }
        val relay = try {
            relayAuthority()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
        publish(
            gen,
            AddContactState.Verify(
                mode = mode,
                level = prompt.level,
                verificationCode = prompt.verificationCode,
                safetyCode = prompt.safetyCode,
                displayName = prompt.displayName,
                petname = PetnameInput.clamp(known ?: prompt.displayName).trim(),
                reverify = prompt.reverify,
                fullCodeRequired = prompt.fullCodeRequired,
                relayAuthority = relay,
            ),
        )
    }

    /** A failure before any session exists. Without a name the person is asked for one; anything else ends the attempt. */
    private fun failToStart(gen: Int, mode: VerificationLevel, reason: ContactFailure) {
        if (reason == ContactFailure.PresentedNameRequired) publish(gen, AddContactState.PresentedName(mode)) else fail(gen, null, reason)
    }

    /** The attempt is over without a link: [open] (when there is one) is closed again, and the reason is shown unless a newer action took over. */
    private fun fail(gen: Int, open: ContactExchangeSession?, reason: ContactFailure, otherPerson: Boolean = false) {
        if (open != null) {
            if (session === open) session = null
            discard(open)
        }
        publish(gen, AddContactState.Failed(reason, otherPerson))
    }

    private fun closeSession() {
        val open = session
        session = null
        if (open != null) discard(open)
    }

    private fun reasonOf(e: Exception): ContactFailure = (e as? ContactException)?.reason ?: ContactFailure.Unexpected
}
