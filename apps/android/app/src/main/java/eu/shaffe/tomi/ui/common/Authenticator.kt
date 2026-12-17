package eu.shaffe.tomi.ui.common

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import eu.shaffe.tomi.TomiApplication
import eu.shaffe.tomi.R
import eu.shaffe.tomi.security.AuthOutcome
import androidx.fragment.app.FragmentActivity

/** Binds [eu.shaffe.tomi.security.BiometricGate] to the current activity and the prompt texts. */
class Authenticator(private val activity: FragmentActivity) {
    private val gate = (activity.application as TomiApplication).container.biometricGate

    private suspend fun authenticate(
        @StringRes titleRes: Int,
        @StringRes subtitleRes: Int,
        fresh: Boolean = false,
    ): AuthOutcome = gate.authenticate(
        activity = activity,
        title = activity.getString(titleRes),
        subtitle = activity.getString(subtitleRes),
        cancelLabel = activity.getString(R.string.action_cancel),
        fresh = fresh,
    )

    /** Reveal / copy a secret: biometrics or screen lock, remembered for two minutes. */
    suspend fun forSecret(): AuthOutcome = authenticate(R.string.biometric_title_secret, R.string.biometric_subtitle_secret)

    /** Share a hidden item to another app: the same gate (and 2-minute window) as [forSecret], with its own prompt text. */
    suspend fun forShare(): AuthOutcome = authenticate(R.string.biometric_title_share, R.string.biometric_subtitle_share)

    /** Open the image of a hidden item in the viewer: same gate (and 2-minute window) as [forSecret], with its own prompt text. */
    suspend fun forImageView(): AuthOutcome = authenticate(R.string.biometric_title_image, R.string.biometric_subtitle_image)

    /** Open the code file of a hidden item in the code screen: same gate (and 2-minute window) as [forSecret], with its own prompt text. */
    suspend fun forFileView(): AuthOutcome = authenticate(R.string.biometric_title_file, R.string.biometric_subtitle_file)

    /** Write the image of a hidden item to the gallery: same gate (and 2-minute window) as [forSecret], with its own prompt text. */
    suspend fun forImageSave(): AuthOutcome = authenticate(R.string.biometric_title_save_image, R.string.biometric_subtitle_save_image)

    /** Destructive action (revoke a device): strong biometrics or the screen lock, never remembered, always asked. */
    suspend fun forRevocation(): AuthOutcome = authenticate(R.string.biometric_title_revoke, R.string.biometric_subtitle_revoke, fresh = true)

    /**
     * "Ajouter un appareil" (opening the invitation, and the final "codes identiques"): the new device receives the whole history,
     * secrets and files included. Same gate as [forRevocation]: the screen lock or strong biometrics, never remembered, always asked.
     */
    suspend fun forPairing(): AuthOutcome = authenticate(R.string.biometric_title_pair, R.string.biometric_subtitle_pair, fresh = true)

    /**
     * Hidden content sent to a contact, who can then read and keep it: same gate as [forRevocation] (fresh, never remembered). A phone with no
     * screen lock is [AuthOutcome.Unavailable]: nothing is sent.
     */
    suspend fun forContactSend(): AuthOutcome =
        authenticate(R.string.biometric_title_contact_send, R.string.biometric_subtitle_revoke, fresh = true)

    /** "Supprimer l'espace" (the only device): same gate as [forRevocation] (fresh, never remembered). */
    suspend fun forSpaceDeletion(): AuthOutcome =
        authenticate(R.string.biometric_title_delete_space, R.string.biometric_subtitle_delete_space, fresh = true)

    /** "Effacer quand même" (erase without a proof of the relay): same gate as [forRevocation] (fresh, never remembered). */
    suspend fun forErasure(): AuthOutcome = authenticate(R.string.biometric_title_erase, R.string.biometric_subtitle_erase, fresh = true)
}

@Composable
fun rememberAuthenticator(): Authenticator? {
    val context = LocalContext.current
    return remember(context) { context.findFragmentActivity()?.let { Authenticator(it) } }
}
