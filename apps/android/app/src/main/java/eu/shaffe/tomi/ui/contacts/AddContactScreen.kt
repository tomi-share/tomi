package eu.shaffe.tomi.ui.contacts

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Call
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.Button
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.CoreLinkReader
import eu.shaffe.tomi.core.SafetyCode
import eu.shaffe.tomi.core.SensitiveText
import eu.shaffe.tomi.core.VerificationLevel
import eu.shaffe.tomi.ui.common.FlagSecureEffect
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.tomiContentInsets
import eu.shaffe.tomi.ui.pairing.BottomActions
import eu.shaffe.tomi.ui.pairing.PairingCodeFeedback
import eu.shaffe.tomi.ui.pairing.QrCodeView
import eu.shaffe.tomi.ui.pairing.QrScanner
import eu.shaffe.tomi.ui.pairing.ValidityCountdown
import eu.shaffe.tomi.ui.pairing.VerificationCodeBoxes
import eu.shaffe.tomi.ui.theme.TomiFonts
import eu.shaffe.tomi.ui.theme.TomiTheme

/**
 * "Add a contact", and "Verify again" when the view model was given a contact: the person picks how they meet the other one (in person or on
 * a live call), shows a code or enters theirs, compares the 6 digits (and, to verify a link again remotely, all 20 digits of the safety code)
 * and decides. A secure window from the first step to the last: the codes never reach a screenshot, a recording or the recents.
 *
 * Nothing here copies or shares a code, and no text of it can be selected: a code is read aloud or scanned, never sent. In a remote exchange
 * there is no QR code at all and no scan. Nothing typed is kept in a saved state (`remember`, never `rememberSaveable`).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AddContactScreen(viewModel: AddContactViewModel, onBack: () -> Unit, onFinished: (peer: String) -> Unit) {
    FlagSecureEffect(enabled = true, hideOverlays = true)
    val state by viewModel.state.collectAsStateWithLifecycle()
    val target by viewModel.targetName.collectAsStateWithLifecycle()

    fun leave() {
        viewModel.abort()
        onBack()
    }
    // Back goes one step back (closing an open exchange); from the first step, or once the person confirmed, it leaves.
    BackHandler { if (!viewModel.back()) leave() }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        contentWindowInsets = tomiContentInsets,
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        when {
                            viewModel.reverifyPeer == null -> stringResource(R.string.contact_add_title)
                            target != null -> stringResource(R.string.contact_add_reverify_title, target.orEmpty())
                            else -> stringResource(R.string.contact_verify_again)
                        },
                        maxLines = 1,
                    )
                },
                navigationIcon = {
                    IconButton(onClick = ::leave) {
                        Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.action_cancel))
                    }
                },
                actions = {
                    state.step?.let {
                        Text(
                            stringResource(R.string.contact_add_step, it, AddContactState.TOTAL_STEPS),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(end = 16.dp),
                        )
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
            )
        },
    ) { padding ->
        Column(Modifier.screenContentPadding(padding).fillMaxSize()) {
            when (val s = state) {
                is AddContactState.ChooseMode -> ChooseModeContent(s, viewModel::selectMode, viewModel::continueFromMode)
                is AddContactState.PresentedName -> PresentedNameContent(s, viewModel::savePresentedName)
                is AddContactState.LiveCall -> LiveCallContent(viewModel::confirmLiveCall)
                is AddContactState.ChooseRole -> ChooseRoleContent(s, viewModel::showMyCode, viewModel::enterCode)
                is AddContactState.EnterCode -> EnterCodeContent(s, viewModel::submitCode, viewModel::submitScanned)
                is AddContactState.Starting -> WorkingContent(R.string.contact_add_starting, onCancel = { viewModel.back() })
                is AddContactState.ShowCode -> ShowCodeContent(s, onCancel = { viewModel.back() })
                is AddContactState.Connecting -> WorkingContent(R.string.contact_add_connecting, onCancel = { viewModel.back() })
                is AddContactState.Verify -> VerifyContent(s, viewModel::confirm, viewModel::different)
                is AddContactState.Confirming -> WorkingContent(R.string.contact_add_confirming, onCancel = ::leave, title = R.string.contact_add_confirming_title)
                is AddContactState.Done -> DoneContent(s, onFinished = { onFinished(s.contact.peerSpaceId) })
                is AddContactState.Failed -> FailedContent(s, onRetry = viewModel::retry, onClose = ::leave)
            }
        }
    }
}

/** A step: what scrolls, then the buttons at the bottom. */
@Composable
private fun StepLayout(actions: @Composable () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize()) {
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
            content = content,
        )
        BottomActions { actions() }
    }
}

@Composable
private fun StepTitle(text: String) {
    Text(text, style = MaterialTheme.typography.titleLarge)
}

@Composable
private fun Hint(text: String, modifier: Modifier = Modifier) {
    Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = modifier)
}

@Composable
private fun ErrorText(text: String) {
    Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
}

/** A note in a tinted box with an icon. */
@Composable
private fun Note(text: String, icon: ImageVector = Icons.Outlined.Info, emphasised: Boolean = false) {
    Surface(
        shape = MaterialTheme.shapes.small,
        color = if (emphasised) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceVariant,
        contentColor = if (emphasised) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(24.dp))
            Text(
                text,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = if (emphasised) FontWeight.Medium else FontWeight.Normal,
            )
        }
    }
}

@Composable
private fun PrimaryButton(text: String, enabled: Boolean = true, modifier: Modifier = Modifier.fillMaxWidth(), onClick: () -> Unit) {
    Button(onClick = onClick, enabled = enabled, shape = TomiTheme.shapes.button, modifier = modifier.height(48.dp)) { Text(text) }
}

@Composable
private fun SecondaryButton(text: String, enabled: Boolean = true, modifier: Modifier = Modifier.fillMaxWidth(), onClick: () -> Unit) {
    OutlinedButton(onClick = onClick, enabled = enabled, shape = TomiTheme.shapes.button, modifier = modifier.height(48.dp)) { Text(text) }
}

@Composable
private fun QuietButton(text: String, onClick: () -> Unit) {
    TextButton(onClick = onClick, shape = TomiTheme.shapes.button, modifier = Modifier.fillMaxWidth().height(48.dp)) { Text(text) }
}

// ---------------------------------------------------------------------------------------------------------------------------------------
// Step 1: how do you meet this person
// ---------------------------------------------------------------------------------------------------------------------------------------

@Composable
private fun ChooseModeContent(state: AddContactState.ChooseMode, onSelect: (VerificationLevel) -> Unit, onContinue: () -> Unit) {
    StepLayout(
        actions = {
            if (state.checking) LinearProgressIndicator(Modifier.fillMaxWidth())
            PrimaryButton(stringResource(R.string.action_continue), enabled = !state.checking, onClick = onContinue)
        },
    ) {
        StepTitle(stringResource(R.string.contact_add_mode_question))
        ModeCard(
            selected = state.selected == VerificationLevel.InPerson,
            icon = Icons.Outlined.Groups,
            title = stringResource(R.string.contact_add_mode_in_person),
            body = stringResource(R.string.contact_add_mode_in_person_body),
            level = stringResource(R.string.contact_add_mode_in_person_level),
            onClick = { onSelect(VerificationLevel.InPerson) },
        )
        ModeCard(
            selected = state.selected == VerificationLevel.Remote,
            icon = Icons.Outlined.Call,
            title = stringResource(R.string.contact_add_mode_remote),
            body = stringResource(R.string.contact_add_mode_remote_body),
            level = stringResource(R.string.contact_add_mode_remote_level),
            onClick = { onSelect(VerificationLevel.Remote) },
        )
        Note(stringResource(R.string.contact_add_mode_note))
    }
}

@Composable
private fun ModeCard(selected: Boolean, icon: ImageVector, title: String, body: String, level: String, onClick: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    OutlinedCard(
        border = BorderStroke(if (selected) 2.dp else 1.dp, if (selected) scheme.primary else scheme.outlineVariant),
        colors = CardDefaults.outlinedCardColors(containerColor = if (selected) scheme.primaryContainer else scheme.surface),
        modifier = Modifier.fillMaxWidth().selectable(selected = selected, role = Role.RadioButton, onClick = onClick),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Icon(icon, contentDescription = null)
                Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                RadioButton(selected = selected, onClick = null)
            }
            Text(body, style = MaterialTheme.typography.bodyMedium)
            Text(level, style = MaterialTheme.typography.labelMedium, color = if (selected) scheme.primary else scheme.onSurfaceVariant)
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------
// The name this person presents, the live call
// ---------------------------------------------------------------------------------------------------------------------------------------

@Composable
private fun PresentedNameContent(state: AddContactState.PresentedName, onSave: (String) -> Unit) {
    // Typed here, kept nowhere else: `remember`, not `rememberSaveable`.
    var name by remember { mutableStateOf("") }
    StepLayout(
        actions = {
            if (state.saving) LinearProgressIndicator(Modifier.fillMaxWidth())
            PrimaryButton(
                stringResource(R.string.action_continue),
                enabled = !state.saving && PresentedNameInput.submitted(name) != null,
                onClick = { onSave(name) },
            )
        },
    ) {
        StepTitle(stringResource(R.string.contact_add_name_title))
        Hint(stringResource(R.string.contact_add_name_body))
        OutlinedTextField(
            value = name,
            onValueChange = { name = PresentedNameInput.clamp(it) },
            label = { Text(stringResource(R.string.contact_add_name_label)) },
            supportingText = { Text(stringResource(R.string.contact_add_name_hint)) },
            singleLine = true,
            shape = TomiTheme.shapes.field,
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { if (PresentedNameInput.submitted(name) != null && !state.saving) onSave(name) }),
            modifier = Modifier.fillMaxWidth(),
        )
        if (state.invalid) ErrorText(stringResource(R.string.contact_add_name_invalid))
        state.failure?.let { ErrorText(stringResource(ContactMessages.of(it))) }
    }
}

/** Remote only, before any code is shown or typed: the two people must be on a live call, and the code is never sent by message. */
@Composable
private fun LiveCallContent(onConfirm: () -> Unit) {
    StepLayout(actions = { PrimaryButton(stringResource(R.string.contact_add_call_confirm), onClick = onConfirm) }) {
        Note(stringResource(R.string.contact_add_call_banner), icon = Icons.Outlined.Call, emphasised = true)
        StepTitle(stringResource(R.string.contact_add_call_title))
        Hint(stringResource(R.string.contact_add_call_body))
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------
// Step 2: show a code, or enter theirs
// ---------------------------------------------------------------------------------------------------------------------------------------

@Composable
private fun ChooseRoleContent(state: AddContactState.ChooseRole, onShow: () -> Unit, onEnter: () -> Unit) {
    val inPerson = state.mode == VerificationLevel.InPerson
    StepLayout(
        actions = {
            PrimaryButton(stringResource(R.string.contact_add_show_code), onClick = onShow)
            SecondaryButton(
                stringResource(if (inPerson) R.string.contact_add_enter_or_scan else R.string.contact_add_enter_code),
                onClick = onEnter,
            )
        },
    ) {
        if (!inPerson) Note(stringResource(R.string.contact_add_call_banner), icon = Icons.Outlined.Call, emphasised = true)
        StepTitle(stringResource(R.string.contact_add_role_title))
        Hint(stringResource(R.string.contact_add_role_body))
    }
}

@Composable
private fun WorkingContent(message: Int, onCancel: () -> Unit, title: Int? = null) {
    StepLayout(actions = { QuietButton(stringResource(R.string.action_cancel), onCancel) }) {
        if (title != null) StepTitle(stringResource(title))
        Text(stringResource(message), style = MaterialTheme.typography.bodyLarge)
        // Charter 6.3: progress is linear, never a spinner.
        LinearProgressIndicator(Modifier.fillMaxWidth())
    }
}

/** The code, and in person its QR code. There is no copy and no share here, on purpose, and nothing of it can be selected. */
@Composable
private fun ShowCodeContent(state: AddContactState.ShowCode, onCancel: () -> Unit) {
    val remote = state.mode == VerificationLevel.Remote
    StepLayout(actions = { QuietButton(stringResource(R.string.action_cancel), onCancel) }) {
        if (remote) Note(stringResource(R.string.contact_add_call_banner), icon = Icons.Outlined.Call, emphasised = true)
        StepTitle(stringResource(R.string.contact_add_show_title))
        Hint(stringResource(if (remote) R.string.contact_add_show_body_remote else R.string.contact_add_show_body_in_person))
        // `qr` is null in a remote exchange: the drawing below only exists in person.
        state.qr?.let {
            QrCodeView(
                content = it.reveal(),
                description = stringResource(R.string.contact_add_qr_description),
                modifier = Modifier.align(Alignment.CenterHorizontally).widthIn(max = 280.dp).fillMaxWidth(),
            )
        }
        ContactCodeText(state.code)
        ValidityCountdown(state.deadlineElapsedMs, Modifier.fillMaxWidth())
        Text(
            stringResource(R.string.contact_add_code_single_use),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth(),
        )
        Text(stringResource(R.string.contact_add_waiting_peer), style = MaterialTheme.typography.bodyMedium)
        LinearProgressIndicator(Modifier.fillMaxWidth())
    }
}

/** `4821-crayon-renard`, large, monospace. Never selectable, never copied: it is read aloud or scanned. */
@Composable
private fun ContactCodeText(code: SensitiveText) {
    val words = code.reveal()
    DisableSelection {
        Text(
            words,
            style = MaterialTheme.typography.titleLarge.copy(
                fontFamily = TomiFonts.mono,
                fontSize = 24.sp,
                fontFeatureSettings = TomiFonts.MONO_EXACT_FEATURES,
                fontWeight = FontWeight.SemiBold,
            ),
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().semantics { contentDescription = words.replace('-', ' ') },
        )
    }
}

/** The code of the other person: scanned (in person only) or typed. */
@Composable
private fun EnterCodeContent(state: AddContactState.EnterCode, onSubmit: (SensitiveText) -> Unit, onScanned: (SensitiveText) -> Unit) {
    val context = LocalContext.current
    // Typed here, kept nowhere else: `remember`, not `rememberSaveable`.
    var code by remember { mutableStateOf("") }
    var scanning by remember { mutableStateOf(false) }
    var cameraDenied by remember { mutableStateOf(false) }
    // The camera permission is asked from the tap on the scan button, never before.
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        cameraDenied = !granted
        scanning = granted
    }
    val startScan: () -> Unit = {
        val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
        if (granted) scanning = true else launcher.launch(Manifest.permission.CAMERA)
    }
    // Back closes the scanner before it goes one step back.
    BackHandler(enabled = scanning) { scanning = false }
    val remote = state.mode == VerificationLevel.Remote
    val canConnect = !state.joining && code.isNotBlank()

    StepLayout(
        actions = {
            if (state.joining) LinearProgressIndicator(Modifier.fillMaxWidth())
            PrimaryButton(stringResource(R.string.contact_add_join), enabled = canConnect, onClick = { onSubmit(SensitiveText(code.trim())) })
            if (state.canScan && !scanning) {
                QuietButton(stringResource(R.string.pair_scan_button), onClick = startScan)
            }
        },
    ) {
        if (remote) Note(stringResource(R.string.contact_add_call_banner), icon = Icons.Outlined.Call, emphasised = true)
        StepTitle(stringResource(R.string.contact_add_enter_title))
        Hint(stringResource(if (remote) R.string.contact_add_enter_body_remote else R.string.contact_add_enter_body_in_person))
        if (state.canScan && scanning && !state.joining) {
            val previewDescription = stringResource(R.string.pair_scan_preview_description)
            QrScanner(
                onScanned = {
                    scanning = false
                    onScanned(SensitiveText(it))
                },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(320.dp)
                    .clip(TomiTheme.shapes.menu)
                    .semantics { contentDescription = previewDescription },
            )
            Hint(stringResource(R.string.pair_scan_hint))
        }
        if (cameraDenied) ErrorText(stringResource(R.string.contact_add_camera_denied))
        OutlinedTextField(
            value = code,
            onValueChange = { code = it },
            label = { Text(stringResource(R.string.contact_add_code_label)) },
            supportingText = { Text(stringResource(R.string.pair_code_hint)) },
            singleLine = true,
            enabled = !state.joining,
            shape = TomiTheme.shapes.field,
            textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = TomiFonts.mono, fontFeatureSettings = TomiFonts.MONO_EXACT_FEATURES),
            // The code is a number and two words of a fixed list: no correction, no capital, no suggestion that a keyboard would keep.
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = KeyboardType.Ascii,
                imeAction = ImeAction.Done,
            ),
            keyboardActions = KeyboardActions(onDone = { if (canConnect) onSubmit(SensitiveText(code.trim())) }),
            modifier = Modifier.fillMaxWidth(),
        )
        // The core's reading of the code and the words that fit. A contact link is read elsewhere: not judged here.
        PairingCodeFeedback(code = code, onCodeChange = { code = it }, links = CoreLinkReader, skipLinks = true, enabled = !state.joining)
        if (state.invalid) ErrorText(stringResource(ContactMessages.of(ContactFailure.InvalidCode)))
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------
// Step 3: compare
// ---------------------------------------------------------------------------------------------------------------------------------------

@Composable
private fun VerifyContent(state: AddContactState.Verify, onConfirm: (petname: String, fullCodeCompared: Boolean) -> Unit, onDifferent: () -> Unit) {
    // Typed or ticked here, kept nowhere else: `remember`, not `rememberSaveable`.
    var petname by remember { mutableStateOf(state.petname) }
    var compared by remember { mutableStateOf(false) }
    val remote = state.mode == VerificationLevel.Remote || state.level == VerificationLevel.Remote
    val canConfirm = PetnameInput.submitted(petname) != null && (!state.fullCodeRequired || compared)

    StepLayout(
        actions = {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                SecondaryButton(stringResource(R.string.contact_add_different), modifier = Modifier.weight(1f), onClick = onDifferent)
                PrimaryButton(
                    stringResource(R.string.contact_add_identical),
                    enabled = canConfirm,
                    modifier = Modifier.weight(1f),
                    onClick = { onConfirm(petname, compared) },
                )
            }
        },
    ) {
        if (remote) Note(stringResource(R.string.contact_add_call_banner_compare), icon = Icons.Outlined.Call, emphasised = true)
        StepTitle(stringResource(R.string.contact_add_verify_title))
        if (state.reverify) Hint(stringResource(R.string.contact_add_reverify_note))
        // The level is the weaker of the two declarations: say so when the other person chose the live call.
        if (state.level != state.mode && state.level == VerificationLevel.Remote) Hint(stringResource(R.string.contact_add_level_lowered))

        OutlinedCard(modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.contact_add_code_card), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                DisableSelection { VerificationCodeBoxes(state.verificationCode) }
                Hint(stringResource(if (remote) R.string.contact_add_verify_body_remote else R.string.contact_add_verify_body_in_person))
            }
        }

        if (state.fullCodeRequired) {
            OutlinedCard(modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(stringResource(R.string.contact_add_full_title), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    DisableSelection { FullSafetyCode(state.safetyCode) }
                    Text(stringResource(R.string.contact_add_full_help), style = MaterialTheme.typography.bodyMedium)
                    Row(
                        Modifier.fillMaxWidth().toggleable(value = compared, role = Role.Checkbox, onValueChange = { compared = it }),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Checkbox(checked = compared, onCheckedChange = null)
                        Text(stringResource(R.string.contact_add_full_compared), style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        }

        OutlinedTextField(
            value = petname,
            onValueChange = { petname = PetnameInput.clamp(it) },
            label = { Text(stringResource(R.string.contact_add_petname_label)) },
            supportingText = { Text(stringResource(R.string.contact_add_petname_help, state.displayName)) },
            singleLine = true,
            shape = TomiTheme.shapes.field,
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
            modifier = Modifier.fillMaxWidth(),
        )
        state.relayAuthority?.let { Hint(stringResource(R.string.contact_add_same_relay, it)) }
        Note(stringResource(R.string.contact_add_relay_note))
        if (state.reverify && remote) Hint(stringResource(R.string.contact_add_reverify_hint))
        state.notice?.let { ErrorText(stringResource(ContactMessages.of(it))) }
    }
}

/** The 20 digits of the safety code, two groups of four per line, as they are read aloud. */
@Composable
private fun FullSafetyCode(code: SafetyCode) {
    val groups = code.groups()
    Text(
        groups.chunked(SAFETY_GROUPS_PER_LINE).joinToString("\n") { it.joinToString(" ") },
        style = MaterialTheme.typography.titleLarge.copy(fontFamily = TomiFonts.mono, fontFeatureSettings = TomiFonts.MONO_EXACT_FEATURES),
        textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().semantics { contentDescription = groups.joinToString(", ") },
    )
}

// ---------------------------------------------------------------------------------------------------------------------------------------
// The end
// ---------------------------------------------------------------------------------------------------------------------------------------

@Composable
private fun DoneContent(state: AddContactState.Done, onFinished: () -> Unit) {
    Column(Modifier.fillMaxSize().padding(24.dp)) {
        Column(
            Modifier.weight(1f).fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Icon(Icons.Outlined.Check, contentDescription = null, modifier = Modifier.size(72.dp), tint = TomiTheme.colors.success)
            Text(
                stringResource(if (state.reverified) R.string.contact_add_done_title_again else R.string.contact_add_done_title),
                style = MaterialTheme.typography.titleLarge,
            )
            Text(
                stringResource(if (state.reverified) R.string.contact_add_done_body_again else R.string.contact_add_done_body, state.contact.petname),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            state.contact.level?.let { LevelBadge(it) }
        }
        BottomActions { PrimaryButton(stringResource(R.string.action_done), onClick = onFinished) }
    }
}

@Composable
private fun FailedContent(state: AddContactState.Failed, onRetry: () -> Unit, onClose: () -> Unit) {
    StepLayout(
        actions = {
            PrimaryButton(stringResource(R.string.contact_add_try_again), onClick = onRetry)
            QuietButton(stringResource(R.string.action_close), onClose)
        },
    ) {
        StepTitle(stringResource(R.string.contact_add_failed_title))
        Text(
            stringResource(AddContactMessages.of(state)),
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** The 20 digits are five groups of four: two on a line, as the mock-up draws them. */
private const val SAFETY_GROUPS_PER_LINE = 2
