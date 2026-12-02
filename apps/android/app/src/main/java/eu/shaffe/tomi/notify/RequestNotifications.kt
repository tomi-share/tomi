package eu.shaffe.tomi.notify

import android.Manifest
import android.app.Notification
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import eu.shaffe.tomi.MainActivity
import eu.shaffe.tomi.R

/**
 * The generic "New request" notification ([RequestNotificationContent]): a title and a line from string resources, the same on the lock screen,
 * and a tap that opens the Requests screen. It takes nothing from the request, and it has no button (a test reads this file to keep it so).
 */
class RequestNotifications(private val context: Context) : RequestNotificationSink {
    private val manager = NotificationManagerCompat.from(context)

    override fun show() {
        if (!canPost()) return
        // Checked again here, next to the call: the permission can be revoked at any time, and lint wants the check at the call.
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        manager.notify(RequestNotificationContent.NOTIFICATION_ID, build())
    }

    override fun cancel() {
        manager.cancel(RequestNotificationContent.NOTIFICATION_ID)
    }

    internal fun build(): Notification {
        val title = context.getString(RequestNotificationContent.TITLE)
        val text = context.getString(RequestNotificationContent.TEXT)
        val publicVersion = NotificationCompat.Builder(context, NotificationChannels.REQUESTS)
            .setSmallIcon(R.drawable.ic_stat_tomi)
            .setColor(ContextCompat.getColor(context, R.color.notification_accent))
            .setContentTitle(context.getString(RequestNotificationContent.PUBLIC_TITLE))
            .setContentText(context.getString(RequestNotificationContent.PUBLIC_TEXT))
            .build()
        return NotificationCompat.Builder(context, NotificationChannels.REQUESTS)
            .setSmallIcon(R.drawable.ic_stat_tomi)
            .setColor(ContextCompat.getColor(context, R.color.notification_accent))
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(publicVersion)
            .setContentTitle(title)
            .setContentText(text)
            // The system adds no button of its own either: it would read what the notification does not say.
            .setAllowSystemGeneratedContextualActions(false)
            .setContentIntent(openRequestsIntent())
            .build()
    }

    private fun canPost(): Boolean =
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED &&
            manager.areNotificationsEnabled()

    /** Explicit: it can only reach the main activity of this app. The action is a command to navigate, nothing more (see MainViewModel). */
    private fun openRequestsIntent(): PendingIntent {
        val intent = Intent(context, MainActivity::class.java)
            .setAction(RequestNotificationContent.ACTION_OPEN_REQUESTS)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(
            context,
            RequestNotificationContent.NOTIFICATION_ID,
            intent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }
}
