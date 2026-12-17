package eu.shaffe.tomi.ui.send

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AssistChip
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.ui.contacts.Avatar
import eu.shaffe.tomi.ui.contacts.IndexRail
import eu.shaffe.tomi.ui.theme.TomiTheme
import kotlinx.coroutines.launch

/** What the "Recipient" section of a send screen needs: who is chosen, who can be, and what the form says about it. */
data class RecipientSectionModel(
    val recipient: Recipient,
    val contacts: List<Contact>,
    /** The other devices of the space: the caption of "My devices" in the picker. */
    val deviceNames: List<String>,
    val rules: RecipientRules,
    /** What is sent is hidden: a contact whose Tomi cannot read it is shown disabled. */
    val hidden: Boolean,
    val onSelect: (Recipient) -> Unit,
) {
    override fun toString(): String = "RecipientSectionModel(<redacted>)"
}

/**
 * The "Recipient" section of the send screen and of the options sheet: a label, "My devices" (the default), up to three contacts, "All · N" for
 * everybody else, and the line that says what the choice means. It is not there when there is nobody to choose (no contact, or contacts not
 * offered): the screen is then exactly as it always was. A contact that cannot be chosen (suspended, no confirmed device, blocked, a Tomi too old
 * for hidden content) is shown disabled, with the reason in the picker.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun RecipientSection(model: RecipientSectionModel, modifier: Modifier = Modifier) {
    if (!RecipientLogic.showsSection(model.contacts)) return
    var picking by remember { mutableStateOf(false) }
    val selectedPeer = (model.recipient as? Recipient.Contact)?.peer
    val row = remember(model.contacts, selectedPeer) { RecipientLogic.chipRow(model.contacts, selectedPeer) }
    Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(stringResource(R.string.recipient_label), style = MaterialTheme.typography.labelLarge)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FilterChip(
                selected = model.recipient == Recipient.MyDevices,
                onClick = { model.onSelect(Recipient.MyDevices) },
                label = { Text(stringResource(R.string.recipient_my_devices)) },
                leadingIcon = {
                    Icon(
                        if (model.recipient == Recipient.MyDevices) Icons.Outlined.Check else Icons.Outlined.Devices,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                },
                shape = CircleShape,
            )
            for (contact in row) {
                val chosen = contact.peerSpaceId == selectedPeer
                FilterChip(
                    selected = chosen,
                    // A contact is chosen only when it can receive this content; the chosen one stays enabled so that it can be left.
                    enabled = chosen || RecipientLogic.availability(contact, model.hidden) == ContactAvailability.Ready,
                    onClick = { model.onSelect(Recipient.Contact(contact.peerSpaceId, contact.petname)) },
                    label = { Text(contact.petname, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    leadingIcon = if (chosen) {
                        { Icon(Icons.Outlined.Check, contentDescription = null, modifier = Modifier.size(18.dp)) }
                    } else {
                        null
                    },
                    shape = CircleShape,
                )
            }
            if (RecipientLogic.showsAllChip(model.contacts, row)) {
                AssistChip(
                    onClick = { picking = true },
                    label = {
                        Text(stringResource(R.string.contacts_chip_count, stringResource(R.string.filter_all), model.contacts.size))
                    },
                    leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null, modifier = Modifier.size(18.dp)) },
                    shape = CircleShape,
                )
            }
        }
        val name = (model.recipient as? Recipient.Contact)?.petname.orEmpty()
        when (model.rules.hint) {
            RecipientHint.Approval -> HintLine(stringResource(R.string.recipient_hint_approval, name))
            RecipientHint.HiddenNotSupported -> HintLine(stringResource(R.string.contacts_error_hidden_not_supported))
            RecipientHint.FilesIncomplete -> HintLine(stringResource(R.string.recipient_hint_files_incomplete))
            RecipientHint.None -> Unit
        }
    }
    if (picking) {
        RecipientPicker(
            contacts = model.contacts,
            selected = model.recipient,
            deviceNames = model.deviceNames,
            includeMyDevices = true,
            hidden = model.hidden,
            onPick = model.onSelect,
            onDismiss = { picking = false },
        )
    }
}

@Composable
private fun HintLine(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/**
 * The full-height sheet that picks one of many contacts: a search (accent and case insensitive), "My devices" when [includeMyDevices], the contacts
 * last sent to, the favourites, and everybody by letter with an index rail on a long list. A tap on a row picks it and closes the sheet: there is
 * no confirm button. A contact that cannot receive is shown disabled with the reason ([hidden]: what is sent is hidden, so one whose Tomi cannot
 * read it is too). The names are content: shown here, never logged.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RecipientPicker(
    contacts: List<Contact>,
    selected: Recipient?,
    deviceNames: List<String>,
    includeMyDevices: Boolean,
    hidden: Boolean,
    onPick: (Recipient) -> Unit,
    onDismiss: () -> Unit,
) {
    var query by remember { mutableStateOf("") }
    val model = remember(contacts, query, includeMyDevices) { RecipientLogic.pickerModel(contacts, query, includeMyDevices) }
    val keyboard = LocalSoftwareKeyboardController.current
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val selectedPeer = (selected as? Recipient.Contact)?.peer

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = TomiTheme.shapes.sheet,
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(Modifier.fillMaxHeight().navigationBarsPadding()) {
            PickerTitle(title = stringResource(R.string.recipient_picker_title), onClose = onDismiss)
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                placeholder = { Text(pluralStringResource(R.plurals.recipient_picker_search, contacts.size, contacts.size)) },
                leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
                trailingIcon = if (query.isNotEmpty()) {
                    {
                        IconButton(onClick = { query = "" }) {
                            Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.action_clear_filter))
                        }
                    }
                } else {
                    null
                },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                // The results are already live: "Search" only closes the keyboard, the query stays.
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                shape = TomiTheme.shapes.field,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp),
            )
            Box(Modifier.fillMaxSize()) {
                if (model.entries.isEmpty()) {
                    Text(
                        stringResource(R.string.contacts_empty_filtered),
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(24.dp),
                    )
                }
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(start = 24.dp, end = if (model.showsIndex) 40.dp else 24.dp, bottom = 24.dp),
                ) {
                    for (entry in model.entries) {
                        when (entry) {
                            PickerEntry.MyDevices -> item(key = entry.key) {
                                MyDevicesRow(
                                    deviceNames = deviceNames,
                                    selected = selected == Recipient.MyDevices,
                                    onClick = {
                                        onPick(Recipient.MyDevices)
                                        onDismiss()
                                    },
                                )
                            }
                            PickerEntry.RecentHeader -> stickyHeader(key = entry.key) { PickerHeader(stringResource(R.string.contacts_recent)) }
                            PickerEntry.FavouritesHeader -> stickyHeader(key = entry.key) {
                                PickerHeader(stringResource(R.string.contacts_filter_favourites))
                            }
                            is PickerEntry.AllHeader -> stickyHeader(key = entry.key) {
                                PickerHeader(stringResource(R.string.recipient_picker_all, entry.count))
                            }
                            is PickerEntry.Letter -> stickyHeader(key = entry.key) { PickerHeader(entry.letter) }
                            is PickerEntry.Row -> item(key = entry.key) {
                                PickerContactRow(
                                    contact = entry.contact,
                                    selected = entry.contact.peerSpaceId == selectedPeer,
                                    availability = RecipientLogic.availability(entry.contact, hidden),
                                    onClick = {
                                        onPick(Recipient.Contact(entry.contact.peerSpaceId, entry.contact.petname))
                                        onDismiss()
                                    },
                                )
                            }
                        }
                    }
                }
                if (model.showsIndex) {
                    IndexRail(
                        letters = model.letters,
                        onLetter = { letter ->
                            val index = model.indexOfLetter(letter) ?: return@IndexRail
                            scope.launch { listState.scrollToItem(index) }
                        },
                        modifier = Modifier.align(Alignment.CenterEnd).padding(end = 12.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun PickerTitle(title: String, onClose: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(start = 24.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
        IconButton(onClick = onClose) { Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.action_close)) }
    }
}

/** The header of a part. It sticks to the top while its rows scroll, so it carries the colour of the sheet. */
@Composable
private fun PickerHeader(title: String) {
    Text(
        title,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surface)
            .padding(top = 12.dp, bottom = 4.dp),
    )
}

@Composable
private fun MyDevicesRow(deviceNames: List<String>, selected: Boolean, onClick: () -> Unit) {
    ListItem(
        modifier = Modifier.clickable(onClick = onClick),
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        leadingContent = {
            Box(
                Modifier.size(40.dp).background(MaterialTheme.colorScheme.surfaceVariant, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Outlined.Devices, contentDescription = null)
            }
        },
        headlineContent = { Text(stringResource(R.string.recipient_my_devices)) },
        supportingContent = {
            Text(
                if (deviceNames.isEmpty()) {
                    stringResource(R.string.recipient_picker_default)
                } else {
                    stringResource(R.string.recipient_picker_devices_default, deviceNames.joinToString(", "))
                },
                style = MaterialTheme.typography.bodySmall,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        },
        trailingContent = { RadioButton(selected = selected, onClick = null) },
    )
}

@Composable
private fun PickerContactRow(contact: Contact, selected: Boolean, availability: ContactAvailability, onClick: () -> Unit) {
    val enabled = availability == ContactAvailability.Ready
    val reason = when (availability) {
        ContactAvailability.Ready -> null
        ContactAvailability.Blocked -> R.string.recipient_contact_blocked
        ContactAvailability.Suspended -> R.string.contacts_status_suspended
        ContactAvailability.NotReady -> R.string.recipient_contact_not_ready
        ContactAvailability.NoHidden -> R.string.recipient_contact_no_hidden
    }
    ListItem(
        modifier = (if (enabled || selected) Modifier.clickable(onClick = onClick) else Modifier),
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        leadingContent = { Avatar(contact.petname) },
        headlineContent = {
            Text(
                contact.petname,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                color = if (enabled || selected) Color.Unspecified else MaterialTheme.colorScheme.onSurface.copy(alpha = DISABLED_ALPHA),
            )
        },
        supportingContent = if (reason != null) {
            { Text(stringResource(reason), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
        } else {
            null
        },
        trailingContent = { RadioButton(selected = selected, onClick = null, enabled = enabled || selected) },
    )
}

private const val DISABLED_ALPHA = 0.55f
