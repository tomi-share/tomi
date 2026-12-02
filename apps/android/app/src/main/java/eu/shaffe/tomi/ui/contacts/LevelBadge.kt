package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Call
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.VerificationLevel

/** The words of a verification level. It is always spelled out: a link verified by a live call is never shown as one verified in person. */
@StringRes
fun VerificationLevel.labelRes(): Int = when (this) {
    VerificationLevel.InPerson -> R.string.contact_level_in_person
    VerificationLevel.Remote -> R.string.contact_level_remote
}

private fun VerificationLevel.icon(): ImageVector = when (this) {
    VerificationLevel.InPerson -> Icons.Outlined.VerifiedUser
    VerificationLevel.Remote -> Icons.Outlined.Call
}

/**
 * How a link was verified: "Verified in person" or "Verified remotely" (a live call). Text and icon together, never the icon alone, and the
 * same two labels on every screen that shows a level (the list, the sheet, a request).
 */
@Composable
fun LevelBadge(level: VerificationLevel, modifier: Modifier = Modifier) {
    Surface(
        modifier = modifier,
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.secondaryContainer,
        contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
    ) {
        Row(
            Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(level.icon(), contentDescription = null, modifier = Modifier.size(18.dp))
            Text(stringResource(level.labelRes()), style = MaterialTheme.typography.labelLarge)
        }
    }
}
