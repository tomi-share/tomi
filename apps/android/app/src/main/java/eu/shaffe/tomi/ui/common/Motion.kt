package eu.shaffe.tomi.ui.common

import android.content.Context
import android.provider.Settings

/** True when the system animation scale is 0 (Settings > Accessibility > Remove animations). */
fun isReducedMotion(context: Context): Boolean =
    Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
