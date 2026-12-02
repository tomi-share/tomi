package eu.shaffe.tomi.notify

/**
 * Where [RequestNotifier] posts the "New request" notification. It takes NO argument, on purpose: the notification is generic, so there is
 * nothing to pass and no way to leak a contact, a file name, a size or a count into it (golden rule 3). Two calls, nothing else.
 */
interface RequestNotificationSink {
    /** Posts (or refreshes) the one generic notification. Never alerts twice for the same one. */
    fun show()

    /** Takes it down: nothing waits for an answer any more. */
    fun cancel()
}
