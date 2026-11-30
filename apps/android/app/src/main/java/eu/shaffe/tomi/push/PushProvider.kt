package eu.shaffe.tomi.push

/**
 * The push services a phone can be woken through. [wire] is the `provider` of `PUT /v1/me/push` (spec/api-v1.md 4.5), in the order the
 * app prefers them: a UnifiedPush distributor first (no Google service in the path), then Firebase Cloud Messaging.
 */
enum class PushService(val wire: String) {
    UnifiedPush("unifiedpush"),
    Fcm("fcm"),
}

/**
 * Where the relay can wake this device: the service and its address (the endpoint URL of UnifiedPush, the registration token of FCM).
 * The address is a secret, whoever has it can ring the phone: it has no readable form, so it cannot end up in a log.
 */
class PushAddress(val service: PushService, val token: String) {
    override fun equals(other: Any?): Boolean = other is PushAddress && other.service == service && other.token == token

    override fun hashCode(): Int = 31 * service.hashCode() + token.hashCode()

    override fun toString(): String = "PushAddress(${service.wire})"
}

/**
 * One way of being woken. The rest of the app does not know which one is in use: [PushManager] picks the first usable one, asks it for
 * an address and hands that address to the relay; the receivers of the provider call [PushManager.onAddress] and the wake-up path
 * ([PushWake]) is the same for all.
 */
interface PushProvider {
    val service: PushService

    /** Whether this provider can work on this phone now (UnifiedPush: a distributor is installed; FCM: configured and Play services usable). */
    fun isUsable(): Boolean

    /**
     * Asks the service for an address, or for the same one again. The answer arrives later, through [PushManager.onAddress], possibly in
     * another process start. Safe to call more than once.
     */
    fun start()

    /** The service forgets this device: no more wake-ups and the address is dead. Safe to call more than once, and when never started. */
    fun stop()

    /** What the person recognises it by (the name of the distributor app), when there is one. */
    fun label(): String? = null

    /** More than one choice is open and none was made, so nothing can start until the person chooses. */
    fun needsChoice(): Boolean = false

    /** What the person can pick among (the installed distributors), when there is a choice to make. */
    fun choices(): List<PushChoice> = emptyList()

    /** Remembers the person's pick from [choices]. The service then has to start over ([PushManager.choose]). */
    fun choose(id: String) {}
}

/** One distributor the person can use: [id] is how the service knows it (its package), [label] what the person reads. */
data class PushChoice(val id: String, val label: String, val selected: Boolean)
