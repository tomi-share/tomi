package eu.shaffe.tomi.ui.feed

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.Notes
import androidx.compose.material.icons.automirrored.outlined.Send
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.CloudOff
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.automirrored.outlined.InsertDriveFile
import androidx.compose.material.icons.automirrored.outlined.Logout
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.People
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MenuDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.background
import androidx.compose.runtime.Stable
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.lazy.LazyListState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import android.os.SystemClock
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.DeliveryState
import eu.shaffe.tomi.core.DepartureKind
import eu.shaffe.tomi.core.TomiItem
import eu.shaffe.tomi.core.isOutgoing
import eu.shaffe.tomi.security.AuthOutcome
import eu.shaffe.tomi.ui.common.FeedbackTone
import eu.shaffe.tomi.ui.common.TomiSnackbarHost
import eu.shaffe.tomi.send.SendCoordinator
import eu.shaffe.tomi.send.Submission
import eu.shaffe.tomi.ui.send.SentBanner
import eu.shaffe.tomi.ui.common.showFeedback
import eu.shaffe.tomi.ui.common.TomiFloatingToolbar
import eu.shaffe.tomi.ui.common.measureAsToolbar
import eu.shaffe.tomi.ui.common.rememberToolbarClearance
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.tomiContentInsets
import eu.shaffe.tomi.ui.common.ToolbarFab
import eu.shaffe.tomi.ui.common.ToolbarIconButton
import eu.shaffe.tomi.share.FileSharing
import eu.shaffe.tomi.ui.common.launchFileShare
import eu.shaffe.tomi.ui.common.launchSystemShare
import eu.shaffe.tomi.ui.common.openAttachmentUri
import eu.shaffe.tomi.ui.common.openHttpLink
import eu.shaffe.tomi.ui.common.saveToDownloads
import eu.shaffe.tomi.ui.common.rememberAuthenticator
import eu.shaffe.tomi.ui.render.PreviewKind
import eu.shaffe.tomi.ui.render.RenderMode
import eu.shaffe.tomi.ui.render.RenderModes
import eu.shaffe.tomi.ui.theme.TomiLogo
import eu.shaffe.tomi.ui.theme.TomiTheme
import eu.shaffe.tomi.ui.update.UpdateBanner
import eu.shaffe.tomi.ui.update.UpdateOptInBanner
import eu.shaffe.tomi.ui.update.UpdateOptInViewModel
import eu.shaffe.tomi.update.UpdateController
import eu.shaffe.tomi.ui.common.containerViewModel
import eu.shaffe.tomi.ui.contacts.ContactMessages
import eu.shaffe.tomi.ui.contacts.SentOfferCard
import eu.shaffe.tomi.ui.send.Recipient
import eu.shaffe.tomi.ui.send.ConfirmHiddenSend
import eu.shaffe.tomi.ui.send.RecipientLogic
import eu.shaffe.tomi.ui.send.RecipientPicker
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** Gap between two cards in the feed (unchanged). */
private val CardSpacing = 12.dp

/** Extra space above a section title: [CardSpacing] (item spacing) + this = 24 dp. */
private val SectionTopGap = 12.dp

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FeedScreen(
    viewModel: FeedViewModel,
    onSend: () -> Unit,
    onDevices: () -> Unit,
    /** The relay offers contacts (never in the demo): only then does the toolbar have a contacts button. */
    contactsAvailable: Boolean = false,
    onContacts: () -> Unit = {},
    /** The Requests screen (the banner of the requests that wait for an answer). */
    onOpenRequests: () -> Unit = {},
    onShareHelp: () -> Unit,
    onOpenItem: (String) -> Unit,
    onOpenImage: (itemId: String, slot: Int) -> Unit,
    onOpenCodeFile: (itemId: String, slot: Int) -> Unit,
    /** The Notifications screen (wake-up by push). Not offered in the demo, which has no relay to be woken by. */
    onPushSettings: () -> Unit = {},
    /** The Metered networks screen (do the history transfers wait for an unmetered network). Not offered in the demo, which has no transfer. */
    onMeteredSettings: () -> Unit = {},
    /** The diagnostic report screen. Not offered in the demo, whose numbers would mean nothing. */
    onDiagnostic: () -> Unit = {},
    /** The self-update (null where there is none) and its Updates screen. Not offered in the demo. */
    updates: UpdateController? = null,
    onUpdateSettings: () -> Unit = {},
    /** The send that just left the compose screen, still within its undo window (null otherwise). */
    sentSubmission: Submission? = null,
    /** "Undo" / "Options" of that banner: takes the item back into the compose screen. */
    onUndoSend: () -> Unit = {},
    onSentBannerTimeout: () -> Unit = {},
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    FeedEventsEffect(viewModel, snackbar)
    // Scoped to this destination; the dialogs and the banner of the departure live in it (they are not part of the feed state).
    val leaveViewModel = containerViewModel { LeaveSpaceViewModel(it.core, it.departureRetrier) }
    val departureBanner by leaveViewModel.banner.collectAsStateWithLifecycle()
    val canOfferLeave by leaveViewModel.canOfferLeave.collectAsStateWithLifecycle()
    val inDemo by viewModel.isDemo.collectAsStateWithLifecycle()
    val rotationStalled by viewModel.rotationStalled.collectAsStateWithLifecycle()
    val pushHintViewModel = containerViewModel { PushHintViewModel(it.push.state, it.prefs) }
    val pushHint by pushHintViewModel.visible.collectAsStateWithLifecycle()
    val pushPanelOffered by pushHintViewModel.panelOffered.collectAsStateWithLifecycle()
    val updateOptInViewModel = containerViewModel { UpdateOptInViewModel(it.updates, it.prefs) }
    val updateOptIn by updateOptInViewModel.visible.collectAsStateWithLifecycle()
    val meteredViewModel = containerViewModel { MeteredTransferViewModel(it.core) }
    val waitingForUnmetered by meteredViewModel.waiting.collectAsStateWithLifecycle()
    val requestsBannerViewModel = containerViewModel { RequestsBannerViewModel(it.core.contacts) }
    val pendingRequests by requestsBannerViewModel.pending.collectAsStateWithLifecycle()
    val sentOffers by viewModel.sentOffers.collectAsStateWithLifecycle()
    val contactChoices by viewModel.contactChoices.collectAsStateWithLifecycle()
    // The item whose files the person is choosing a contact for ("Send to a contact" of its menu).
    var sendingItem by remember { mutableStateOf<TomiItem?>(null) }
    // A hidden one of them, and the contact chosen: asked to confirm before it is sent, every time.
    var confirmingHidden by remember { mutableStateOf<Pair<TomiItem, Recipient.Contact>?>(null) }
    DepartureEventsEffect(leaveViewModel, snackbar)
    val onRetryDeparture = rememberDepartureRetry(leaveViewModel)

    var searching by rememberSaveable { mutableStateOf(false) }
    var filterMenuOpen by remember { mutableStateOf(false) }
    val clearance = rememberToolbarClearance()
    val filterActive = state.filter != FeedFilter.All
    // The filter menu cannot stay open under (or reappear after) the search: its button is gone while searching.
    LaunchedEffect(searching) { if (searching) filterMenuOpen = false }
    // The way out of the search: same for the arrow of the search bar, the toolbar button and the system "back". Clears the
    // query, so the feed is back to its unfiltered list; without it "back" would leave the app.
    val closeSearch = {
        viewModel.setQuery("")
        searching = false
    }
    BackHandler(enabled = searching, onBack = closeSearch)
    // Outside the search, an active filter (the chip of the header) is one more level to leave: "back" returns to the full list
    // before it leaves the app. While searching, the first "back" closes the search and this one takes over on the next.
    BackHandler(enabled = filterActive && !searching) { viewModel.setFilter(FeedFilter.All) }
    // Material "enterAlways" top bar for the logo header, see below. Shown again whenever the list it floats over changes.
    val quickReturn = remember { QuickReturnHeader() }
    val density = LocalDensity.current
    LaunchedEffect(searching, state.filter, state.query) { quickReturn.reset() }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        contentWindowInsets = tomiContentInsets,
    ) { padding ->
        Box(
            Modifier
                .screenContentPadding(padding)
                .fillMaxSize()
                .nestedScroll(quickReturn.connection),
        ) {
            Column(Modifier.fillMaxSize()) {
                if (searching) {
                    SearchHeader(
                        query = state.query,
                        onQuery = viewModel::setQuery,
                        onClose = closeSearch,
                    )
                    FilterChips(state.filter, viewModel::setFilter)
                    if (FeedSearchDisplay.showsCounter(state.query, state.filter)) {
                        val count = pluralStringResource(R.plurals.search_results, state.items.size, state.items.size)
                        Text(
                            if (FeedSearchDisplay.showsMaskedNote(state.query, state.items)) {
                                stringResource(R.string.search_summary_with_note, count, stringResource(R.string.search_masked_note))
                            } else {
                                count
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                        )
                    }
                }

                val hasQueuedDelivery = remember(state.allItems, state.localDeviceId) {
                    state.allItems.any { it.hasQueuedDelivery(state.localDeviceId) }
                }
                val logoHeader: @Composable (Modifier) -> Unit = { modifier ->
                    FeedHeader(
                        offline = !state.isOnline && hasQueuedDelivery,
                        filter = state.filter,
                        onClearFilter = { viewModel.setFilter(FeedFilter.All) },
                        onShareHelp = onShareHelp,
                        onPushSettings = onPushSettings.takeIf { !inDemo && pushPanelOffered },
                        onMeteredSettings = onMeteredSettings.takeIf { !inDemo },
                        onDiagnostic = onDiagnostic.takeIf { !inDemo },
                        onUpdateSettings = onUpdateSettings.takeIf { updates != null && !inDemo },
                        onLeave = leaveViewModel::open.takeIf { canOfferLeave },
                        modifier = modifier,
                    )
                }
                val banner: @Composable () -> Unit = {
                    if (inDemo) DemoBanner(onLeave = viewModel::leaveDemo)
                    if (rotationStalled) RotationStalledBanner()
                    // A contact offered files and waits for an answer: before the suggestions, with the others that need the person.
                    if (pendingRequests > 0 && contactsAvailable && !inDemo) RequestsBanner(count = pendingRequests, onOpen = onOpenRequests)
                    // A history transfer waits for a network that is not metered: not failed, and the person can let it go on now.
                    if (waitingForUnmetered.isNotEmpty() && !inDemo) MeteredTransferBanner(onContinue = meteredViewModel::continueOnThisConnection)
                    if (pushHint && !inDemo) PushHintBanner(onSetUp = onPushSettings, onDismiss = pushHintViewModel::dismiss)
                    if (updateOptIn && !inDemo) {
                        UpdateOptInBanner(onTurnOn = updateOptInViewModel::turnOn, onNotNow = updateOptInViewModel::notNow)
                    }
                    if (updates != null && !inDemo) {
                        val updateState by updates.banner.collectAsStateWithLifecycle()
                        UpdateBanner(updateState, updates)
                    }
                    DepartureBanner(
                        state = departureBanner,
                        onRetry = onRetryDeparture,
                        onCancel = leaveViewModel::cancelFromBanner,
                        onEraseAnyway = leaveViewModel::openErase,
                        onLeave = leaveViewModel::open,
                    )
                }
                // The cards of the files sent to contacts are in the list: with only those, the feed is not empty.
                val showsSent = SentOffersLogic.showsSection(state.filter, state.query, sentOffers)
                val empty = state.items.isEmpty() && state.loaded && !showsSent

                if (searching || empty) {
                    // The search field, or nothing to scroll: everything stays put above the results / the empty state.
                    if (!searching) logoHeader(Modifier)
                    banner()
                    if (empty) {
                        EmptyState(
                            filtered = state.query.isNotBlank() || filterActive,
                            archives = state.filter == FeedFilter.Archives && state.query.isBlank(),
                        )
                    } else {
                        FeedList(state, viewModel, contactsAvailable, clearance.bottomPadding, 0.dp, onOpenItem, onOpenImage, onOpenCodeFile, sentOffers) { sendingItem = it }
                    }
                } else {
                    // The header floats over the list, which starts below it (top padding): it slides away as the feed
                    // scrolls down and comes back as soon as it scrolls up. The banner of a departure stays in view
                    // (spec/api-v1.md 7.9.2): only the logo row hides, the banner slides up to the top and stays there.
                    Box(Modifier.weight(1f).fillMaxWidth().clipToBounds()) {
                        FeedList(
                            state, viewModel, contactsAvailable, clearance.bottomPadding,
                            with(density) { quickReturn.blockHeight.toDp() },
                            onOpenItem, onOpenImage, onOpenCodeFile,
                            sentOffers,
                        ) { sendingItem = it }
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .onSizeChanged { quickReturn.blockHeight = it.height }
                                .graphicsLayer { translationY = quickReturn.offset }
                                .background(MaterialTheme.colorScheme.background),
                        ) {
                            logoHeader(Modifier.onSizeChanged { quickReturn.range = it.height.toFloat() })
                            banner()
                        }
                    }
                }
            }

            Box(
                Modifier
                    .align(Alignment.BottomCenter)
                    .navigationBarsPadding()
                    .padding(bottom = 16.dp),
            ) {
                TomiFloatingToolbar(
                    modifier = Modifier.measureAsToolbar(clearance),
                    fab = {
                        ToolbarFab(
                            contentDescription = stringResource(R.string.action_send),
                            icon = Icons.AutoMirrored.Outlined.Send,
                            onClick = onSend,
                        )
                    },
                ) {
                    ToolbarIconButton(
                        icon = Icons.Outlined.Search,
                        contentDescription = stringResource(R.string.action_search),
                        selected = searching,
                        onClick = {
                            if (searching) viewModel.setQuery("")
                            searching = !searching
                        },
                    )
                    // While searching, the chips under the field do the filtering: no filter button (the filter stays active).
                    if (!searching) {
                        Box {
                            ToolbarIconButton(
                                icon = Icons.Outlined.FilterList,
                                contentDescription = stringResource(R.string.action_filters),
                                selected = filterActive,
                                badge = filterActive,
                                onClick = { filterMenuOpen = true },
                            )
                            FilterMenu(
                                expanded = filterMenuOpen,
                                selected = state.filter,
                                onSelect = {
                                    viewModel.setFilter(it)
                                    filterMenuOpen = false
                                },
                                onDismiss = { filterMenuOpen = false },
                            )
                        }
                    }
                    ToolbarIconButton(
                        icon = Icons.Outlined.Devices,
                        contentDescription = stringResource(R.string.devices_title),
                        onClick = onDevices,
                    )
                    if (contactsAvailable) {
                        ToolbarIconButton(
                            icon = Icons.Outlined.People,
                            contentDescription = stringResource(R.string.contacts_title),
                            onClick = onContacts,
                        )
                    }
                }
            }

            sentSubmission?.let { sent ->
                SentBanner(
                    skippedFiles = sent.skippedFiles,
                    deadline = sent.deadline,
                    onUndo = onUndoSend,
                    onOptions = onUndoSend,
                    onTimeout = onSentBannerTimeout,
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .padding(start = 16.dp, end = 16.dp, bottom = 96.dp),
                )
            }

            TomiSnackbarHost(
                snackbar,
                modifier = Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = 96.dp),
            )
        }
    }

    LeaveSpaceDialog(leaveViewModel)

    // Only contacts here: a picker with no "My devices" row. A tap on a row sends and closes it, with no confirm button, except for a hidden item.
    sendingItem?.let { item ->
        RecipientPicker(
            contacts = contactChoices,
            selected = null,
            deviceNames = emptyList(),
            includeMyDevices = false,
            hidden = item.secret,
            onPick = { picked ->
                if (picked is Recipient.Contact) {
                    if (RecipientLogic.needsConfirmation(picked, item.secret)) {
                        confirmingHidden = item to picked
                    } else {
                        viewModel.sendItemToContact(item, picked.peer)
                    }
                }
            },
            onDismiss = { sendingItem = null },
        )
    }
    confirmingHidden?.let { (item, contact) ->
        ConfirmHiddenSend(
            petname = contact.petname,
            onConfirmed = { viewModel.sendItemToContact(item, contact.peer, hiddenConfirmed = true) },
            onDismiss = { confirmingHidden = null },
        )
    }
}

/** The one-line confirmations of the departure ("Déconnexion annulée"...), in the feedback of the feed. */
@Composable
private fun DepartureEventsEffect(viewModel: LeaveSpaceViewModel, snackbar: SnackbarHostState) {
    val resources = LocalResources.current
    LaunchedEffect(viewModel) {
        viewModel.events.collect { event ->
            val message = when (event) {
                is LeaveEvent.Cancelled -> resources.getString(
                    if (event.kind == DepartureKind.Leave) R.string.departure_cancelled_leave else R.string.departure_cancelled_delete,
                )
                LeaveEvent.Failed -> resources.getString(R.string.departure_failed)
                LeaveEvent.BiometricUnavailable -> resources.getString(R.string.delete_space_unavailable_biometric)
            }
            launch { snackbar.showFeedback(message) }
        }
    }
}

private fun TomiItem.hasQueuedDelivery(localDeviceId: String): Boolean =
    isOutgoing(localDeviceId) && deliveries.any { it.state == DeliveryState.Queued }

private const val SECTION_HEADER_TYPE = -1

/** The content type of a card of the "Sent to contacts" section (its own: it never reuses the composition of an item card). */
private const val SENT_CARD_TYPE = -2

/**
 * What the card of the item is made of. The list keeps the composition of a card that left the screen for the next card of
 * the SAME type: a Markdown card then reuses a Markdown card (its native view included) instead of being rebuilt out of, say,
 * a hidden one. Every card of the lists is wrapped in the same swipe (archive to the left, pin to the right).
 */
private fun TomiItem.cardContentType(): Int {
    val body = when {
        !isReadable -> 0
        secret -> 1
        else -> when (text?.let(RenderModes::previewKind)) {
            PreviewKind.Markdown -> 2
            PreviewKind.Html -> 3
            PreviewKind.Plain -> 4
            null -> 5
        }
    }
    return body
}

@Composable
private fun FeedList(
    state: FeedUiState,
    viewModel: FeedViewModel,
    contactsAvailable: Boolean,
    bottomPadding: Dp,
    /** Space kept free at the top for a header floating over the list. */
    topPadding: Dp,
    onOpenItem: (String) -> Unit,
    onOpenImage: (itemId: String, slot: Int) -> Unit,
    onOpenCodeFile: (itemId: String, slot: Int) -> Unit,
    /** The files sent to contacts: the "Sent to contacts" section, before the recent items. */
    sentOffers: List<SentOfferRow>,
    /** "Send to a contact" of the menu of a card. */
    onSendToContact: (TomiItem) -> Unit,
) {
    val listState = rememberLazyListState()
    // The single card that is open (swipe to reveal), by item id. A plain `remember`: never restored, nothing open after a recreation.
    var openId by remember { mutableStateOf<String?>(null) }
    // Scrolling the list closes the open card (the card closes itself when it is no longer the open one).
    LaunchedEffect(listState) {
        snapshotFlow { listState.isScrollInProgress }.collect { scrolling -> if (scrolling) openId = null }
    }
    ReadWhenSeenEffect(listState, state.items, viewModel)
    // Swipe to the left = archive (un-archive on an archived card), to the right = pin (unpin on a pinned one). A card has the side
    // it can use only: a pinned one swipes to the right alone, an archived one to the left alone.
    val swipeCard: @Composable (TomiItem, Modifier) -> Unit = { item, modifier ->
        SwipeToArchive(
            action = ArchiveSwipe.swipeAction(item, state.localDeviceId),
            onAction = { action -> viewModel.applyArchiveAction(item, action) },
            pinAction = ArchiveSwipe.pinSwipeAction(item),
            onPinAction = { action -> viewModel.applyPinAction(item, action) },
            // One open card at a time: opening this one makes `openId` change, which closes the previous one.
            keepOpen = openId == item.id,
            onOpenChange = { open ->
                if (open) openId = item.id else if (openId == item.id) openId = null
            },
            modifier = modifier,
        ) {
            ItemCardHost(
                item = item,
                localDeviceId = state.localDeviceId,
                isOnline = state.isOnline,
                revealed = item.id in state.revealedIds,
                preferredRenderMode = state.preferredRenderMode,
                viewModel = viewModel,
                expanded = false,
                onOpenDetail = { onOpenItem(item.id) },
                onOpenImage = { index -> onOpenImage(item.id, index) },
                onOpenCodeFile = { index -> onOpenCodeFile(item.id, index) },
                contactsAvailable = contactsAvailable,
                removalEverywhere = false,
                onSendToContact = onSendToContact,
            )
        }
    }
    // While searching the results are one flat list (no section titles): pinned ones first, then the others.
    val flat = FeedSearchDisplay.isFlat(state.query)
    LazyColumn(
        state = listState,
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = topPadding + 4.dp, bottom = bottomPadding),
        verticalArrangement = Arrangement.spacedBy(CardSpacing),
        modifier = Modifier.fillMaxSize(),
    ) {
        if (state.sections.pinned.isNotEmpty()) {
            if (!flat) {
                item(key = "header-pinned", contentType = SECTION_HEADER_TYPE) {
                    SectionHeader(stringResource(R.string.section_pinned), state.sections.pinned.size, pinned = true)
                }
            }
            items(state.sections.pinned, key = { it.id }, contentType = { it.cardContentType() }) { item ->
                swipeCard(item, Modifier.animateItem())
            }
        }
        // Not an item of the feed: the files this person offered to contacts, with where each one stands. Not while filtering or searching.
        if (SentOffersLogic.showsSection(state.filter, state.query, sentOffers)) {
            item(key = "header-sent", contentType = SECTION_HEADER_TYPE) {
                SectionHeader(stringResource(R.string.feed_sent_title), sentOffers.size, pinned = false)
            }
            items(sentOffers, key = { "sent-" + it.offer.offerId }, contentType = { SENT_CARD_TYPE }) { row ->
                SentOfferCard(
                    offer = row.offer,
                    recipientName = row.recipientName,
                    showRecipient = true,
                    busy = false,
                    onWithdraw = viewModel::withdrawOffer,
                    onDismiss = viewModel::dismissOffer,
                    modifier = Modifier.animateItem(),
                )
            }
        }
        if (state.sections.recent.isNotEmpty()) {
            if (!flat) {
                item(key = "header-recent", contentType = SECTION_HEADER_TYPE) {
                    val title = if (state.filter == FeedFilter.Archives) R.string.section_archives else R.string.section_recent
                    SectionHeader(stringResource(title), count = null, pinned = false)
                }
            }
            items(state.sections.recent, key = { it.id }, contentType = { it.cardContentType() }) { item ->
                swipeCard(item, Modifier.animateItem())
            }
        }
    }
}

/**
 * Reads the cards the user looks at: a card on screen (see [SeenTracker.visibleKeys]) for [SeenTracker.DWELL_MS] is marked
 * read. Only while this screen is resumed: in the background, or with another screen on top (the feed's back stack entry is
 * then no longer resumed), nothing is read and the time spent there does not count.
 */
@Composable
private fun ReadWhenSeenEffect(listState: LazyListState, items: List<TomiItem>, viewModel: FeedViewModel) {
    val currentItems by rememberUpdatedState(items)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(listState, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            val tracker = SeenTracker()
            fun now() = SystemClock.elapsedRealtime()
            snapshotFlow { SeenTracker.visibleKeys(listState.layoutInfo) }.collectLatest { onScreen ->
                tracker.update(onScreen, now())
                while (true) {
                    delay(tracker.nextDelay(now()) ?: break)
                    val due = tracker.takeDue(now()).toSet()
                    if (due.isNotEmpty()) viewModel.onItemsSeen(currentItems.filter { it.id in due })
                }
            }
        }
    }
}

/**
 * Material "enterAlways" behaviour for the header floating over the feed: it follows what the list really scrolled (post-scroll,
 * so a list too short to scroll never hides it), down to [range] (the height of the logo row) out of view.
 */
@Stable
private class QuickReturnHeader {
    /** Translation of the header block, from -[range] (logo row hidden) to 0 (shown). */
    var offset by mutableFloatStateOf(0f)
        private set

    /** Height in px of the part that hides (the logo row). */
    var range by mutableFloatStateOf(0f)

    /** Height in px of the whole floating block (logo row + banner): the list keeps it free at its top. */
    var blockHeight by mutableIntStateOf(0)

    fun reset() {
        offset = 0f
    }

    val connection = object : NestedScrollConnection {
        override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
            // What the list consumed moves the header with it. A pull down that the list could not take (it is at its top, or it
            // no longer scrolls since cards left it) brings the header back too: otherwise a header hidden while the list was
            // long stays hidden over a list that became short, with its menu and its filter out of reach.
            offset = (offset + consumed.y + available.y.coerceAtLeast(0f)).coerceIn(-range, 0f)
            return Offset.Zero
        }
    }
}

/**
 * Section title ("Épinglés", "Récents"). The list spaces its items by [CardSpacing]; the title adds [SectionTopGap] on
 * top of that, so there are 24 dp (space.5) above a title and still [CardSpacing] between two cards and between the
 * title and its first card.
 */
@Composable
private fun SectionHeader(title: String, count: Int?, pinned: Boolean) {
    Row(
        Modifier.fillMaxWidth().padding(top = SectionTopGap),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (pinned) {
            Icon(Icons.Outlined.PushPin, contentDescription = null, modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
        if (count != null) {
            Text(count.toString(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** Tidy header: the logotype alone, then (right) the offline chip or the active filter, and the "..." menu. */
@Composable
private fun FeedHeader(
    offline: Boolean,
    filter: FeedFilter,
    onClearFilter: () -> Unit,
    onShareHelp: () -> Unit,
    /** Null in the demo. */
    onPushSettings: (() -> Unit)?,
    /** Null in the demo. */
    onMeteredSettings: (() -> Unit)?,
    /** Null in the demo. */
    onDiagnostic: (() -> Unit)?,
    /** Null in the demo and in a build without self-update. */
    onUpdateSettings: (() -> Unit)?,
    /** Null while a departure is pending or running: the banner of the feed handles it. */
    onLeave: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    var menuOpen by remember { mutableStateOf(false) }
    Row(
        modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 12.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        TomiLogo(height = 32.dp, tint = MaterialTheme.colorScheme.onBackground)
        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
            if (offline) {
                StatusChip(
                    text = stringResource(R.string.banner_offline),
                    icon = Icons.Outlined.CloudOff,
                    tint = TomiTheme.colors.warning,
                    onClick = null,
                )
            } else if (filter != FeedFilter.All) {
                StatusChip(
                    text = stringResource(filter.labelRes()),
                    icon = filter.icon(),
                    tint = MaterialTheme.colorScheme.primary,
                    onClick = onClearFilter,
                    trailingIcon = Icons.Outlined.Close,
                    trailingDescription = stringResource(R.string.action_clear_filter),
                )
            }
        }
        Box {
            IconButton(onClick = { menuOpen = true }) {
                Icon(Icons.Outlined.MoreVert, contentDescription = stringResource(R.string.action_more))
            }
            DropdownMenu(
                expanded = menuOpen,
                onDismissRequest = { menuOpen = false },
                shape = TomiTheme.shapes.menu,
                containerColor = MaterialTheme.colorScheme.surface,
            ) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.menu_share_help)) },
                    onClick = {
                        menuOpen = false
                        onShareHelp()
                    },
                )
                if (onPushSettings != null) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.menu_push)) },
                        onClick = {
                            menuOpen = false
                            onPushSettings()
                        },
                    )
                }
                if (onMeteredSettings != null) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.metered_title)) },
                        onClick = {
                            menuOpen = false
                            onMeteredSettings()
                        },
                    )
                }
                if (onDiagnostic != null) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.diagnostic_title)) },
                        onClick = {
                            menuOpen = false
                            onDiagnostic()
                        },
                    )
                }
                if (onUpdateSettings != null) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.menu_updates)) },
                        onClick = {
                            menuOpen = false
                            onUpdateSettings()
                        },
                    )
                }
                if (onLeave != null) {
                    HorizontalDivider()
                    // The destructive entry, in the error colour (text and icon).
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.menu_leave_space)) },
                        leadingIcon = { Icon(Icons.AutoMirrored.Outlined.Logout, contentDescription = null) },
                        colors = MenuDefaults.itemColors(
                            textColor = MaterialTheme.colorScheme.error,
                            leadingIconColor = MaterialTheme.colorScheme.error,
                        ),
                        onClick = {
                            menuOpen = false
                            onLeave()
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun StatusChip(
    text: String,
    icon: ImageVector,
    tint: androidx.compose.ui.graphics.Color,
    onClick: (() -> Unit)?,
    trailingIcon: ImageVector? = null,
    trailingDescription: String? = null,
) {
    val modifier = if (onClick != null) {
        Modifier.clickableChip(onClick)
    } else {
        Modifier
    }
    Surface(
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surface,
        contentColor = tint,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = modifier,
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(18.dp))
            Text(text, style = MaterialTheme.typography.labelLarge, maxLines = 1)
            if (trailingIcon != null) {
                Icon(trailingIcon, contentDescription = trailingDescription, modifier = Modifier.size(18.dp))
            }
        }
    }
}

private fun Modifier.clickableChip(onClick: () -> Unit): Modifier =
    this.then(Modifier.clip(CircleShape).clickable(onClick = onClick))

@Composable
private fun SearchHeader(query: String, onQuery: (String) -> Unit, onClose: () -> Unit) {
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    // When the search opens, not when it comes back with its query (back from a result): the keyboard would cover the results.
    LaunchedEffect(Unit) { if (query.isEmpty()) focus.requestFocus() }
    Surface(
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surfaceVariant,
        // Explicit: the back arrow has the colour of the one of the top bars (onSurface), not the muted onSurfaceVariant.
        contentColor = MaterialTheme.colorScheme.onSurface,
        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onClose) {
                Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_close_search))
            }
            TextField(
                value = query,
                onValueChange = onQuery,
                singleLine = true,
                placeholder = { Text(stringResource(R.string.search_placeholder)) },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                // The results are already live: "Search" only closes the keyboard, the query stays.
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = androidx.compose.ui.graphics.Color.Transparent,
                    unfocusedContainerColor = androidx.compose.ui.graphics.Color.Transparent,
                    focusedIndicatorColor = androidx.compose.ui.graphics.Color.Transparent,
                    unfocusedIndicatorColor = androidx.compose.ui.graphics.Color.Transparent,
                ),
                modifier = Modifier.weight(1f).focusRequester(focus),
            )
            if (query.isNotEmpty()) {
                IconButton(onClick = { onQuery("") }) {
                    Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.action_clear_filter))
                }
            }
        }
    }
}

@Composable
private fun FilterChips(selected: FeedFilter, onSelect: (FeedFilter) -> Unit) {
    LazyRow(
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(FeedFilter.entries, key = { it }) { filter ->
            FilterChip(
                selected = filter == selected,
                onClick = { onSelect(filter) },
                label = { Text(stringResource(filter.labelRes())) },
                leadingIcon = if (filter == selected) {
                    { Icon(Icons.Outlined.Check, contentDescription = null, modifier = Modifier.size(18.dp)) }
                } else {
                    null
                },
                shape = CircleShape,
            )
        }
    }
}

@Composable
private fun FilterMenu(expanded: Boolean, selected: FeedFilter, onSelect: (FeedFilter) -> Unit, onDismiss: () -> Unit) {
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        shape = TomiTheme.shapes.menu,
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        FeedFilter.entries.forEach { filter ->
            DropdownMenuItem(
                text = { Text(stringResource(filter.labelRes())) },
                leadingIcon = { Icon(filter.icon(), contentDescription = null) },
                trailingIcon = if (filter == selected) {
                    { Icon(Icons.Outlined.Check, contentDescription = null) }
                } else {
                    null
                },
                onClick = { onSelect(filter) },
            )
        }
    }
}

private fun FeedFilter.labelRes(): Int = when (this) {
    FeedFilter.All -> R.string.filter_all
    FeedFilter.Links -> R.string.filter_links
    FeedFilter.Text -> R.string.filter_text
    FeedFilter.Files -> R.string.filter_files
    FeedFilter.Secrets -> R.string.filter_secrets
    FeedFilter.Archives -> R.string.filter_archives
}

private fun FeedFilter.icon(): ImageVector = when (this) {
    FeedFilter.All -> Icons.Outlined.Inbox
    FeedFilter.Links -> Icons.Outlined.Link
    FeedFilter.Text -> Icons.AutoMirrored.Outlined.Notes
    FeedFilter.Files -> Icons.AutoMirrored.Outlined.InsertDriveFile
    FeedFilter.Secrets -> Icons.Outlined.VisibilityOff
    FeedFilter.Archives -> Icons.Outlined.Archive
}

@Composable
private fun EmptyState(filtered: Boolean, archives: Boolean) {
    Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
        Text(
            stringResource(
                when {
                    archives -> R.string.feed_empty_archives
                    filtered -> R.string.feed_empty_filtered
                    else -> R.string.feed_empty
                },
            ),
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** Builds the actions of one item: authentication for hidden items, links, pin, system share, deletion. */
@Composable
fun rememberCardActions(
    item: TomiItem,
    viewModel: FeedViewModel,
    onOpenDetail: () -> Unit,
    onOpenImage: (slot: Int) -> Unit = {},
    onOpenCodeFile: (slot: Int) -> Unit = {},
    onSendToContact: (TomiItem) -> Unit = {},
    contactsAvailable: Boolean = false,
    removalEverywhere: Boolean = false,
): CardActions {
    val context = LocalContext.current
    val authenticator = rememberAuthenticator()
    val chooserTitle = stringResource(R.string.share_chooser_title)
    val hiddenPreviewTitle = stringResource(R.string.share_hidden_preview_title)
    val noApp = stringResource(R.string.share_no_app)
    val currentOnOpenDetail by rememberUpdatedState(onOpenDetail)
    val currentOnOpenImage by rememberUpdatedState(onOpenImage)
    val currentOnOpenCodeFile by rememberUpdatedState(onOpenCodeFile)
    val currentOnSendToContact by rememberUpdatedState(onSendToContact)
    return remember(item, viewModel, authenticator, context, removalEverywhere, contactsAvailable) {
        val authenticate: suspend () -> AuthOutcome = { authenticator?.forSecret() ?: AuthOutcome.Unavailable }
        // Same gate as "Afficher" (same BiometricGate and 2-minute window), with its own prompt wording.
        val authenticateForShare: suspend () -> AuthOutcome = { authenticator?.forShare() ?: AuthOutcome.Unavailable }
        CardActions(
            onCardOpened = { viewModel.onCardOpened(item) },
            onOpenDetail = { currentOnOpenDetail() },
            onOpenAttachment = {
                // Single attachment: system viewer. Not available (not downloaded, no viewer app): the detail instead.
                viewModel.openAttachment(
                    item,
                    launch = { uri, mime -> openAttachmentUri(context, uri, mime) },
                    onUnavailable = { currentOnOpenDetail() },
                )
            },
            // Internal viewer (route "viewer/{id}/{slot}"): the gate for a hidden item is asked by the viewer itself.
            onOpenImage = { index -> currentOnOpenImage(index) },
            // Code screen (route "code/{id}/{slot}"): the gate for a hidden item is asked by the screen itself.
            onOpenCodeFile = { index -> currentOnOpenCodeFile(index) },
            // Any other file of the item (PDF...): system viewer, after the gate for a hidden item.
            onOpenFile = { slot ->
                viewModel.openFile(item, slot, authenticate) { uri, mime -> openAttachmentUri(context, uri, mime) }
            },
            onReveal = { viewModel.reveal(item, authenticate) },
            onHide = { viewModel.hide(item.id) },
            onCopy = { mode -> viewModel.copy(item, mode, authenticate) },
            onCopyLink = { viewModel.copyLink(item) },
            onOpenLink = {
                item.url?.let { if (openHttpLink(context, it)) viewModel.onOpened(item) }
            },
            onShare = {
                if (FileSharing.canShare(item)) {
                    // File / image item: the files go to the share sheet (after the gate for a hidden item).
                    viewModel.shareFiles(item, authenticateForShare) { files, text ->
                        val opened = launchFileShare(context, files, chooserTitle, text)
                        if (!opened) android.widget.Toast.makeText(context, noApp, android.widget.Toast.LENGTH_SHORT).show()
                        opened
                    }
                } else viewModel.share(item, authenticateForShare) { payload ->
                    val opened = launchSystemShare(context, payload, chooserTitle, hiddenPreviewTitle)
                    if (!opened) android.widget.Toast.makeText(context, noApp, android.widget.Toast.LENGTH_SHORT).show()
                    opened
                }
            },
            onSendToContact = { currentOnSendToContact(item) },
            contactsAvailable = contactsAvailable,
            onTogglePin = { viewModel.togglePin(item) },
            onToggleArchive = { viewModel.applyArchiveAction(item) },
            onToggleRead = { viewModel.toggleRead(item) },
            onDeleteLocal = { viewModel.deleteLocal(item.id) },
            onDeleteEverywhere = { viewModel.deleteEverywhere(item.id) },
            onShareFile = { slot ->
                // One file of the "⋮" menu of its row: the file alone, no caption (gate first for a hidden item).
                viewModel.shareFile(item, slot, authenticateForShare) { files ->
                    val opened = launchFileShare(context, files, chooserTitle)
                    if (!opened) android.widget.Toast.makeText(context, noApp, android.widget.Toast.LENGTH_SHORT).show()
                    opened
                }
            },
            // Never for a hidden item (the menu does not offer it, the view model refuses it): no authentication to ask here.
            onDownloadFile = { slot -> viewModel.downloadFile(item, slot) { uri, attachment -> saveToDownloads(context, uri, attachment) } },
            onDeleteAttachment = { slot, everywhere -> viewModel.deleteAttachment(item, slot, everywhere) },
            attachmentRemovalEverywhere = removalEverywhere,
            onRenderMode = viewModel::setRenderMode,
        )
    }
}

/** Wires one card to the view model. */
@Composable
fun ItemCardHost(
    item: TomiItem,
    localDeviceId: String,
    isOnline: Boolean,
    revealed: Boolean,
    preferredRenderMode: RenderMode?,
    viewModel: FeedViewModel,
    expanded: Boolean,
    onOpenDetail: () -> Unit,
    onOpenImage: (slot: Int) -> Unit = {},
    onOpenCodeFile: (slot: Int) -> Unit = {},
    showMenu: Boolean = true,
    contactsAvailable: Boolean = false,
    removalEverywhere: Boolean = false,
    onSendToContact: (TomiItem) -> Unit = {},
) {
    ItemCard(
        item = item,
        localDeviceId = localDeviceId,
        isOnline = isOnline,
        revealed = revealed,
        preferredMode = preferredRenderMode,
        expanded = expanded,
        showMenu = showMenu,
        actions = rememberCardActions(
            item = item,
            viewModel = viewModel,
            onOpenDetail = onOpenDetail,
            onOpenImage = onOpenImage,
            onOpenCodeFile = onOpenCodeFile,
            onSendToContact = onSendToContact,
            contactsAvailable = contactsAvailable,
            removalEverywhere = removalEverywhere,
        ),
    )
}

/** Shows the one-line confirmations (copied, deleted, biometrics missing) as snackbars. */
@Composable
fun FeedEventsEffect(viewModel: FeedViewModel, snackbar: SnackbarHostState) {
    val resources = LocalResources.current
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    // The core clears a notice when it hands it over: it is taken only while the screen is started, so that a notice is never taken
    // for a screen that is not there to show it.
    LaunchedEffect(viewModel, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            viewModel.relayRevocations.collect { revocation ->
                val notice = resources.getString(RelayRevocationNotice.messageRes(revocation.via), revocation.deviceName)
                scope.launch { snackbar.showFeedback(notice) }
            }
        }
    }
    // A send to a contact that the background job could not hand to the core: shown once, generic (the reason, never a name, a file or a path).
    LaunchedEffect(viewModel, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            viewModel.sendFailures.collect { failure ->
                val message = resources.getString(R.string.snackbar_offer_not_sent, resources.getString(ContactMessages.of(failure)))
                viewModel.sendFailureShown()
                scope.launch { snackbar.showFeedback(message) }
            }
        }
    }
    // Only while the screen is started, like the notices above: a screen that is leaving (the detail, right after "Archive" sent the
    // user back to the list) must not take the confirmation and show it in a banner that goes away with it. It waits for the
    // screen that arrives, which is where "Archived · Undo" is expected.
    LaunchedEffect(viewModel, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        viewModel.events.collect { event ->
            val undoLabel = resources.getString(R.string.action_undo)
            val message = resources.getString(
                when (event) {
                    // An ordinary copy: Android 13+ already confirms it itself (see ui/common/Feedback.kt), no second one from the app.
                    FeedEvent.Copied -> return@collect
                    FeedEvent.CopiedSecret -> R.string.snackbar_copied_secret
                    FeedEvent.BiometricUnavailable -> R.string.toast_biometric_unavailable
                    FeedEvent.DeletedLocal -> R.string.snackbar_deleted_local
                    FeedEvent.DeletedEverywhere -> R.string.snackbar_deleted_everywhere
                    FeedEvent.PinFailed -> R.string.snackbar_pin_failed
                    FeedEvent.ActionFailed -> R.string.snackbar_action_failed
                    is FeedEvent.ArchiveDone ->
                        if (event.action == ArchiveAction.Archive) R.string.snackbar_archived else R.string.snackbar_unarchived
                    is FeedEvent.PinDone -> if (event.action == PinAction.Pin) R.string.snackbar_pinned else R.string.snackbar_unpinned
                    FeedEvent.ArchiveFailed -> R.string.snackbar_archive_failed
                    FeedEvent.OfferPending -> R.string.snackbar_offer_sending
                    FeedEvent.OfferSent -> R.string.snackbar_offer_sent
                    FeedEvent.OfferWithdrawn -> R.string.snackbar_offer_withdrawn
                    FeedEvent.OfferCleared -> R.string.snackbar_offer_cleared
                    is FeedEvent.OfferFailed -> event.message
                    FeedEvent.NothingToShare -> R.string.snackbar_nothing_to_share
                    FeedEvent.ImageSaved -> R.string.snackbar_image_saved
                    FeedEvent.ImageUnavailable -> R.string.snackbar_image_unavailable
                    FeedEvent.FileUnavailable -> R.string.snackbar_file_unavailable
                    FeedEvent.FileDownloaded -> R.string.snackbar_file_downloaded
                    FeedEvent.FileDownloadFailed -> R.string.snackbar_file_download_failed
                    FeedEvent.ImageActionFailed -> R.string.snackbar_image_failed
                    is FeedEvent.AttachmentDeleted -> when {
                        event.image && event.everywhere -> R.string.snackbar_image_deleted_everywhere
                        event.image -> R.string.snackbar_image_deleted_local
                        event.everywhere -> R.string.snackbar_file_deleted_everywhere
                        else -> R.string.snackbar_file_deleted_local
                    }
                },
            )
            scope.launch {
                if (event is FeedEvent.ArchiveDone) {
                    // "Archived · Undo" / "Unarchived · Undo": same banner as the other confirmations, with its action.
                    if (snackbar.showFeedback(message, undoLabel, FeedbackTone.Done) == SnackbarResult.ActionPerformed) viewModel.undoArchive(event)
                } else if (event == FeedEvent.OfferPending) {
                    // "Sending… · Undo": the banner lasts the undo window of the send, not the longer life of the other confirmations.
                    val action = withTimeoutOrNull(SendCoordinator.UNDO_WINDOW_MS) { snackbar.showFeedback(message, undoLabel) }
                    if (action == SnackbarResult.ActionPerformed) viewModel.undoItemSend()
                } else if (event is FeedEvent.PinDone) {
                    // "Pinned · Undo" / "Unpinned · Undo": the card changed section, so the banner tells where it went.
                    if (snackbar.showFeedback(message, undoLabel, FeedbackTone.Done) == SnackbarResult.ActionPerformed) viewModel.undoPin(event)
                } else {
                    val done = event == FeedEvent.CopiedSecret || event == FeedEvent.ImageSaved ||
                        event == FeedEvent.FileDownloaded || event == FeedEvent.OfferSent || event == FeedEvent.OfferWithdrawn || event == FeedEvent.OfferCleared ||
                        event == FeedEvent.DeletedLocal || event == FeedEvent.DeletedEverywhere || event is FeedEvent.AttachmentDeleted
                    snackbar.showFeedback(message, tone = if (done) FeedbackTone.Done else FeedbackTone.Neutral)
                }
            }
        }
        }
    }
}
