package eu.shaffe.tomi.ui.contacts

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material.icons.outlined.PersonAdd
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Star
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.tomiContentInsets
import kotlinx.coroutines.launch

/**
 * The contacts: a search field, three chips (All, Favourites, To verify again), a row that leads to the pending requests, then the people
 * by letter with sticky headers and, on a long list, an index rail. [onAddContact] opens the exchange that adds one; it is null (no button)
 * while the relay does not offer contacts. [onOpenRequests] opens the Requests screen (the row "N pending requests").
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ContactsScreen(
    viewModel: ContactsViewModel,
    onBack: () -> Unit,
    onOpenContact: (peer: String) -> Unit,
    onOpenRequests: () -> Unit,
    onAddContact: (() -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                title = { Text(stringResource(R.string.contacts_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                },
                actions = {
                    if (onAddContact != null) {
                        IconButton(onClick = onAddContact) {
                            Icon(Icons.Outlined.PersonAdd, contentDescription = stringResource(R.string.contacts_add))
                        }
                    }
                },
            )
        },
        contentWindowInsets = tomiContentInsets,
    ) { padding ->
        Column(Modifier.screenContentPadding(padding).fillMaxSize()) {
            when {
                !state.loaded -> Unit
                state.noContacts -> {
                    // A request can wait for someone who is not a contact yet (or any more): the row stays reachable with an empty list.
                    if (state.pendingRequests > 0) {
                        RequestsRow(state.pendingRequests, onOpenRequests, Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp))
                    }
                    EmptyContacts(onAddContact)
                }
                else -> {
                    SearchField(state.query, viewModel::setQuery)
                    FilterChips(state, viewModel::setFilter)
                    ContactList(state, onOpenContact, onOpenRequests)
                }
            }
        }
    }
}

@Composable
private fun EmptyContacts(onAddContact: (() -> Unit)?) {
    Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
        Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text(
                stringResource(R.string.contacts_empty),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            if (onAddContact != null) {
                Button(onClick = onAddContact) { Text(stringResource(R.string.contacts_add)) }
            }
        }
    }
}

@Composable
private fun SearchField(query: String, onQuery: (String) -> Unit) {
    val keyboard = LocalSoftwareKeyboardController.current
    OutlinedTextField(
        value = query,
        onValueChange = onQuery,
        singleLine = true,
        placeholder = { Text(stringResource(R.string.contacts_search_placeholder)) },
        leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
        trailingIcon = if (query.isNotEmpty()) {
            {
                IconButton(onClick = { onQuery("") }) {
                    Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.action_clear_filter))
                }
            }
        } else {
            null
        },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        // The results are already live: "Search" only closes the keyboard, the query stays.
        keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
    )
}

@Composable
private fun FilterChips(state: ContactsUiState, onSelect: (ContactFilter) -> Unit) {
    LazyRow(
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(ContactFilter.entries) { filter ->
            val selected = filter == state.filter
            val count = state.model.counts.of(filter)
            val name = stringResource(
                when (filter) {
                    ContactFilter.All -> R.string.filter_all
                    ContactFilter.Favourites -> R.string.contacts_filter_favourites
                    ContactFilter.ToVerify -> R.string.contacts_filter_to_verify
                },
            )
            // A link to verify again is a warning: its chip reads as one as soon as there is something behind it.
            val warn = filter == ContactFilter.ToVerify && count > 0
            FilterChip(
                selected = selected,
                onClick = { onSelect(filter) },
                label = { Text(stringResource(R.string.contacts_chip_count, name, count)) },
                leadingIcon = if (selected) {
                    { Icon(Icons.Outlined.Check, contentDescription = null, modifier = Modifier.size(18.dp)) }
                } else {
                    null
                },
                colors = if (warn) {
                    FilterChipDefaults.filterChipColors(labelColor = MaterialTheme.colorScheme.error)
                } else {
                    FilterChipDefaults.filterChipColors()
                },
                shape = CircleShape,
            )
        }
    }
}

@Composable
private fun ContactList(state: ContactsUiState, onOpenContact: (String) -> Unit, onOpenRequests: () -> Unit) {
    val model = state.model
    val entries = model.entries
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    // The row of the requests comes first in the list when there is one, which moves every letter down by one.
    val lead = if (state.pendingRequests > 0) 1 else 0

    Box(Modifier.fillMaxSize()) {
        if (entries.isEmpty()) {
            Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.TopCenter) {
                Text(
                    stringResource(R.string.contacts_empty_filtered),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
        }
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(
                start = 16.dp,
                // Room for the rail, so that the rows do not run under it.
                end = if (model.showsIndex) 36.dp else 16.dp,
                top = 8.dp,
                bottom = 24.dp,
            ),
        ) {
            if (state.pendingRequests > 0) {
                item(key = "requests") { RequestsRow(state.pendingRequests, onOpenRequests, Modifier.padding(bottom = 8.dp)) }
            }
            for (entry in entries) {
                when (entry) {
                    is ContactListEntry.Letter -> stickyHeader(key = entry.key) { SectionHeader(entry.letter) }
                    ContactListEntry.RecentHeader -> stickyHeader(key = entry.key) { SectionHeader(stringResource(R.string.contacts_recent)) }
                    is ContactListEntry.Row -> item(key = entry.key) { ContactRow(entry.contact) { onOpenContact(entry.contact.peerSpaceId) } }
                }
            }
        }
        if (model.showsIndex) {
            IndexRail(
                letters = model.letters,
                onLetter = { letter ->
                    val index = model.indexOfLetter(letter) ?: return@IndexRail
                    scope.launch { listState.scrollToItem(index + lead) }
                },
                modifier = Modifier.align(Alignment.CenterEnd).padding(end = 4.dp),
            )
        }
    }
}

@Composable
private fun RequestsRow(count: Int, onClick: () -> Unit, modifier: Modifier = Modifier) {
    Surface(
        onClick = onClick,
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.secondaryContainer,
        contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            Modifier.heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(Icons.Outlined.Inbox, contentDescription = null)
            Text(
                pluralStringResource(R.plurals.contacts_requests_pending, count, count),
                style = MaterialTheme.typography.titleSmall,
                modifier = Modifier.weight(1f),
            )
            Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, contentDescription = null)
        }
    }
}

/** The header of a letter. It sticks to the top while its rows scroll, so it carries the colour of the screen. */
@Composable
private fun SectionHeader(title: String) {
    Text(
        title,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.background)
            .padding(top = 8.dp, bottom = 4.dp),
    )
}

@Composable
private fun ContactRow(contact: Contact, onClick: () -> Unit) {
    val status = ContactListLogic.statusOf(contact)
    val caption = status.captionRes()
    ListItem(
        modifier = Modifier.clickable(onClick = onClick),
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        leadingContent = { Avatar(contact.petname) },
        headlineContent = { Text(contact.petname, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        supportingContent = if (caption != null) {
            {
                Text(
                    stringResource(caption),
                    color = when (status) {
                        ContactStatus.Suspended -> MaterialTheme.colorScheme.error
                        ContactStatus.NeedsVerification, ContactStatus.NewDevice -> MaterialTheme.colorScheme.primary
                        else -> MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        } else {
            null
        },
        trailingContent = if (contact.favourite) {
            { Icon(Icons.Outlined.Star, contentDescription = stringResource(R.string.contacts_favourite_mark), modifier = Modifier.size(20.dp)) }
        } else {
            null
        },
    )
}

private fun ContactStatus.captionRes(): Int? = when (this) {
    ContactStatus.Suspended -> R.string.contacts_status_suspended
    ContactStatus.NeedsVerification -> R.string.contacts_status_needs_verification
    ContactStatus.NewDevice -> R.string.contacts_status_new_device
    ContactStatus.InPerson -> R.string.contact_level_in_person
    ContactStatus.Remote -> R.string.contact_level_remote
    ContactStatus.None -> null
}

/** The round initial of a contact. */
@Composable
internal fun Avatar(name: String, modifier: Modifier = Modifier, size: androidx.compose.ui.unit.Dp = 40.dp) {
    Box(
        modifier
            // The name is read next to it: the initial adds nothing for a screen reader.
            .clearAndSetSemantics { }
            .size(size)
            .background(MaterialTheme.colorScheme.primaryContainer, CircleShape),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            ContactListLogic.initialOf(name),
            style = if (size > 48.dp) MaterialTheme.typography.headlineSmall else MaterialTheme.typography.titleMedium,
            color = MaterialTheme.colorScheme.onPrimaryContainer,
        )
    }
}

/**
 * The letters, down the right edge: a tap or a drag jumps to that letter. A shortcut for the eye and the thumb only, so it is out of the
 * accessibility tree (the list itself is fully reachable).
 */
@Composable
internal fun IndexRail(letters: List<String>, onLetter: (String) -> Unit, modifier: Modifier = Modifier) {
    var height by remember { mutableIntStateOf(0) }
    fun pick(y: Float) {
        if (height <= 0 || letters.isEmpty()) return
        onLetter(letters[(y / height * letters.size).toInt().coerceIn(0, letters.lastIndex)])
    }
    Column(
        modifier
            .clearAndSetSemantics { }
            .fillMaxHeight(0.9f)
            .width(28.dp)
            .onSizeChanged { height = it.height }
            .pointerInput(letters) { detectTapGestures { pick(it.y) } }
            .pointerInput(letters) { detectVerticalDragGestures { change, _ -> pick(change.position.y) } },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.SpaceEvenly,
    ) {
        for (letter in letters) {
            Text(letter, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary)
        }
    }
}
