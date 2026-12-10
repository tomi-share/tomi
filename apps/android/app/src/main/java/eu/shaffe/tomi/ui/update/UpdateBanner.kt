package eu.shaffe.tomi.ui.update

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import eu.shaffe.tomi.R
import eu.shaffe.tomi.ui.feed.BannerButton
import eu.shaffe.tomi.ui.feed.BannerCard
import eu.shaffe.tomi.update.UpdateController
import eu.shaffe.tomi.update.UpdateState

/**
 * At the top of the feed when a newer version of Tomi exists (or while it is being installed). A calm card like the others, no
 * notification: nothing happens until "Install" is tapped, and "Later" puts the offer away until the next start.
 * The Updates screen shows the same card without "Later" ([offerLater]): there is nothing to put away there.
 */
@Composable
fun UpdateBanner(state: UpdateState, controller: UpdateController, modifier: Modifier = Modifier, offerLater: Boolean = true) {
    when (state) {
        UpdateState.Idle -> Unit
        is UpdateState.Available -> BannerCard(
            title = stringResource(R.string.update_banner_title, state.manifest.versionName),
            text = stringResource(R.string.update_banner_text),
            progress = false,
            modifier = modifier,
        ) {
            BannerButton(stringResource(R.string.update_action_install), enabled = true, onClick = controller::install)
            if (offerLater) BannerButton(stringResource(R.string.action_later), enabled = true, onClick = controller::later)
        }
        is UpdateState.NeedsPermission -> BannerCard(
            title = stringResource(R.string.update_permission_title),
            text = stringResource(R.string.update_permission_text),
            progress = false,
            modifier = modifier,
        ) {
            BannerButton(stringResource(R.string.update_action_open_settings), enabled = true, onClick = controller::openInstallPermissionSettings)
            if (offerLater) BannerButton(stringResource(R.string.action_later), enabled = true, onClick = controller::later)
        }
        is UpdateState.Downloading -> BannerCard(
            title = stringResource(R.string.update_banner_title, state.manifest.versionName),
            text = stringResource(R.string.update_downloading),
            progress = true,
            progressFraction = state.fraction,
            modifier = modifier,
        )
        is UpdateState.Verifying -> BannerCard(
            title = stringResource(R.string.update_banner_title, state.manifest.versionName),
            text = stringResource(R.string.update_verifying),
            progress = true,
            modifier = modifier,
        )
        is UpdateState.Installing -> BannerCard(
            title = stringResource(R.string.update_banner_title, state.manifest.versionName),
            text = stringResource(R.string.update_installing),
            progress = true,
            modifier = modifier,
        )
        is UpdateState.ReadyToInstall -> BannerCard(
            title = stringResource(R.string.update_ready_title, state.manifest.versionName),
            text = stringResource(R.string.update_ready_text),
            progress = false,
            modifier = modifier,
        ) {
            BannerButton(stringResource(R.string.update_action_install), enabled = true, onClick = controller::install)
            if (offerLater) BannerButton(stringResource(R.string.action_later), enabled = true, onClick = controller::later)
        }
        is UpdateState.Failed -> BannerCard(
            title = stringResource(R.string.update_error_title),
            text = stringResource(R.string.update_error_text),
            progress = false,
            modifier = modifier,
        ) {
            BannerButton(stringResource(R.string.update_action_retry), enabled = true, onClick = controller::install)
            if (offerLater) BannerButton(stringResource(R.string.action_later), enabled = true, onClick = controller::later)
        }
    }
}
