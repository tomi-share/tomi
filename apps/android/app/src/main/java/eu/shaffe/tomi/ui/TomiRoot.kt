package eu.shaffe.tomi.ui

import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavBackStackEntry
import androidx.navigation.NavType
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import androidx.navigation.navArgument
import androidx.compose.ui.platform.LocalContext
import eu.shaffe.tomi.MainViewModel
import eu.shaffe.tomi.core.RelayAddress
import eu.shaffe.tomi.deeplink.DeepLink
import eu.shaffe.tomi.ui.common.FlagSecureEffect
import eu.shaffe.tomi.ui.common.appContainer
import eu.shaffe.tomi.ui.common.containerViewModel
import eu.shaffe.tomi.ui.code.CodeFileScreen
import eu.shaffe.tomi.ui.contacts.AddContactScreen
import eu.shaffe.tomi.ui.contacts.AddContactViewModel
import eu.shaffe.tomi.ui.contacts.ContactSheetScreen
import eu.shaffe.tomi.ui.contacts.ContactSheetViewModel
import eu.shaffe.tomi.ui.contacts.ContactsScreen
import eu.shaffe.tomi.ui.contacts.ContactsViewModel
import eu.shaffe.tomi.ui.contacts.RequestsScreen
import eu.shaffe.tomi.ui.contacts.RequestsViewModel
import eu.shaffe.tomi.ui.devices.DevicesScreen
import eu.shaffe.tomi.ui.devices.DevicesViewModel
import eu.shaffe.tomi.ui.feed.FeedScreen
import eu.shaffe.tomi.ui.feed.FeedViewModel
import eu.shaffe.tomi.ui.feed.ItemDetailScreen
import eu.shaffe.tomi.ui.onboarding.OnboardingScreen
import eu.shaffe.tomi.ui.pairing.CreateSpaceScreen
import eu.shaffe.tomi.ui.pairing.CreateSpaceViewModel
import eu.shaffe.tomi.ui.pairing.InviteScreen
import eu.shaffe.tomi.ui.pairing.InviteViewModel
import eu.shaffe.tomi.ui.pairing.PairingScreen
import eu.shaffe.tomi.ui.pairing.PairingViewModel
import eu.shaffe.tomi.ui.network.MeteredSettingsScreen
import eu.shaffe.tomi.ui.diagnostic.DiagnosticReportScreen
import eu.shaffe.tomi.ui.diagnostic.DiagnosticReportViewModel
import eu.shaffe.tomi.ui.network.MeteredSettingsViewModel
import eu.shaffe.tomi.ui.pairing.WelcomeScreen
import eu.shaffe.tomi.ui.send.SendScreen
import eu.shaffe.tomi.ui.send.SendViewModel
import eu.shaffe.tomi.ui.push.PushSettingsScreen
import eu.shaffe.tomi.ui.update.UpdateSettingsScreen
import eu.shaffe.tomi.ui.viewer.ImageViewerScreen

internal object Routes {
    /** First screen of a device that is not in a space yet: create the space or join it. */
    const val WELCOME = "welcome"

    /** Joins an existing space from another device: QR code or invitation code, comparison of the verification code. */
    const val PAIR = "pair"

    /** First device of a space: creates it with the installation token of the relay. */
    const val CREATE = "create"

    /** Adds a device to the space from this one: code, QR code, comparison of the verification code. */
    const val INVITE = "invite"
    const val ONBOARDING = "onboarding"
    const val FEED = "feed"
    const val SEND = "send"
    const val DEVICES = "devices"

    /** The contacts: other people's spaces on the same relay. Reached from the feed only while the relay offers them. */
    const val CONTACTS = "contacts"

    /** The requests: what contacts offered to send, accepted or refused one by one. Reached from the feed banner, the contacts list and the notification. */
    const val REQUESTS = "requests"

    /** One contact. The argument is the contact's space id (an identifier, never printed or logged), encoded for the route. */
    const val CONTACT = "contact/{peer}"
    fun contact(peer: String) = "contact/${Uri.encode(peer)}"

    /** Adds a contact, or verifies one again when the optional argument names it (its space id, an identifier, never printed or logged). */
    const val ADD_CONTACT = "contact-add?reverify={peer}"
    fun addContact(reverify: String? = null) = if (reverify == null) "contact-add" else "contact-add?reverify=${Uri.encode(reverify)}"

    /** Notifications: the wake-up by push. */
    const val PUSH = "push"

    /** Metered networks: do the history transfers wait for a network that is not metered. */
    const val METERED = "metered"

    /** The diagnostic report: a text to give to whoever helps, with no content and no name. */
    const val DIAGNOSTIC = "diagnostic"

    /** Updates: the daily look for a newer version. */
    const val UPDATES = "updates"
    const val ITEM = "item/{id}"
    fun item(id: String) = "item/$id"

    /** Internal full-screen image viewer: item id and SLOT (`Attachment.slot`) of the first image to show. */
    const val VIEWER = "viewer/{id}/{slot}"
    fun viewer(id: String, slot: Int) = "viewer/$id/$slot"

    /** Internal full-screen code screen: item id and SLOT (`Attachment.slot`) of the first code file to show. */
    const val CODE = "code/{id}/{slot}"
    fun code(id: String, slot: Int) = "code/$id/$slot"
}

@Composable
fun TomiRoot(mainViewModel: MainViewModel, onLeftSpace: () -> Unit) {
    val container = LocalContext.current.appContainer()
    val nav = rememberNavController()
    val feedViewModel = containerViewModel { FeedViewModel(it) }
    val sendViewModel = containerViewModel { SendViewModel(it) }
    val pairingViewModel = containerViewModel { PairingViewModel(it) }
    val devicesViewModel = containerViewModel { DevicesViewModel(it.core) }
    val paired by container.core.isPaired.collectAsStateWithLifecycle()
    // The contacts button of the feed exists only while the relay offers the feature (never in the demo).
    val contactsAvailable by container.core.contacts.available.collectAsStateWithLifecycle()
    // Left the space (Feed menu, or a departure settled at start-up): every screen starts again from the welcome screen, by a new task.
    // Saveable: a recreation of the activity (rotation, process death with saved state) must still see that the device was paired when
    // the restored back stack is the feed; otherwise a departure that ends meanwhile would leave an empty feed on an unpaired device.
    var wasPaired by rememberSaveable { mutableStateOf(paired) }
    LaunchedEffect(paired) {
        if (wasPaired && !paired) onLeftSpace()
        wasPaired = paired
    }
    val hasRevealedSecrets by feedViewModel.hasRevealedSecrets.collectAsStateWithLifecycle()
    // A creation link waiting for the "create your space" screen to take it. Never submitted from here.
    var pendingSetup by remember { mutableStateOf<DeepLink.Setup?>(null) }
    val startDestination = remember { if (container.core.isPaired.value) Routes.FEED else Routes.WELCOME }

    // No screenshot or recording while any secret is shown in clear, and secrets are hidden again when the app leaves the screen.
    FlagSecureEffect(enabled = hasRevealedSecrets)
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { feedViewModel.hideAll() }

    // The device is in a space (joined or created): onboarding the first time, then the feed. Leaves the pairing screens for good.
    val onSpaceReady = {
        val next = if (container.prefs.onboardingDone) Routes.FEED else Routes.ONBOARDING
        nav.navigate(next) { popUpTo(Routes.WELCOME) { inclusive = true } }
        Unit
    }

    // A screen that is leaving is still composed while its exit transition runs, and can still call its `onBack` (a second tap on
    // the arrow, an effect that closes the screen right after a button already did): a second pop would take the screen below
    // with it, down to an empty app. Only the destination that is still on top of the stack goes back.
    fun onTop(entry: NavBackStackEntry): Boolean = nav.currentBackStackEntry?.id == entry.id
    fun back(entry: NavBackStackEntry): () -> Unit = { if (onTop(entry)) nav.popBackStack() }
    fun openItemDetail(entry: NavBackStackEntry, fromRoute: String, itemId: String): () -> Unit = detail@{
        if (!onTop(entry)) return@detail
        // Coming from the detail of the same item: go back to it instead of stacking a second one.
        val below = nav.previousBackStackEntry
        if (below?.destination?.route == Routes.ITEM && below.arguments?.getString("id") == itemId) {
            nav.popBackStack()
        } else {
            nav.navigate(Routes.item(itemId)) {
                popUpTo(fromRoute) { inclusive = true }
                launchSingleTop = true
            }
        }
    }

    val transitions = rememberScreenTransitions()

    NavHost(
        navController = nav,
        startDestination = startDestination,
        // Seen at the edges while the screens slide.
        modifier = Modifier.background(MaterialTheme.colorScheme.background),
        enterTransition = transitions::enter,
        exitTransition = transitions::exit,
        popEnterTransition = transitions::popEnter,
        popExitTransition = transitions::popExit,
        predictivePopEnterTransition = { transitions.gestureEnter(this) },
        predictivePopExitTransition = { transitions.gestureExit(this) },
    ) {
        composable(Routes.WELCOME) {
            WelcomeScreen(
                onCreateSpace = { nav.navigate(Routes.CREATE) { launchSingleTop = true } },
                onJoinSpace = { nav.navigate(Routes.PAIR) { launchSingleTop = true } },
            )
        }
        composable(Routes.PAIR) { entry ->
            PairingScreen(
                pairingViewModel,
                onFinished = onSpaceReady,
                onBack = back(entry),
                // Straight to the demo feed, without the first-launch screen (like iOS).
                onDemoEntered = { nav.navigate(Routes.FEED) { popUpTo(Routes.WELCOME) { inclusive = true } } },
            )
        }
        composable(Routes.CREATE) { entry ->
            // Scoped to this destination: the token typed here is gone when the screen is left.
            val createSpaceViewModel = containerViewModel { CreateSpaceViewModel(it) }
            // A creation link (App Link): fills the relay and the key, submits nothing.
            LaunchedEffect(pendingSetup) {
                pendingSetup?.let {
                    createSpaceViewModel.onSetupLink(it.relayUrl, it.token)
                    pendingSetup = null
                }
            }
            CreateSpaceScreen(
                createSpaceViewModel,
                onBack = back(entry),
                // The relay already has a space: on to "join a space".
                onJoin = { nav.navigate(Routes.PAIR) { launchSingleTop = true } },
                onFinished = onSpaceReady,
            )
        }
        composable(Routes.INVITE) { entry ->
            // Scoped to this destination: leaving the screen, by any way, closes the invitation at the relay.
            val inviteViewModel = containerViewModel { InviteViewModel(it) }
            InviteScreen(inviteViewModel, onBack = back(entry))
        }
        composable(Routes.ONBOARDING) { entry ->
            OnboardingScreen(
                // Opened from the menu of the feed (something is below it) rather than right after the pairing.
                fromHelp = nav.previousBackStackEntry != null,
                onDone = done@{
                    container.prefs.onboardingDone = true
                    // A second tap while the screen leaves would otherwise stack a second feed.
                    if (!onTop(entry)) return@done
                    if (nav.previousBackStackEntry != null) {
                        nav.popBackStack()
                    } else {
                        nav.navigate(Routes.FEED) { popUpTo(Routes.ONBOARDING) { inclusive = true } }
                    }
                },
            )
        }
        composable(Routes.FEED) {
            FeedScreen(
                viewModel = feedViewModel,
                onSend = { nav.navigate(Routes.SEND) { launchSingleTop = true } },
                onDevices = { nav.navigate(Routes.DEVICES) { launchSingleTop = true } },
                contactsAvailable = contactsAvailable,
                onContacts = { nav.navigate(Routes.CONTACTS) { launchSingleTop = true } },
                onOpenRequests = { nav.navigate(Routes.REQUESTS) { launchSingleTop = true } },
                onShareHelp = { nav.navigate(Routes.ONBOARDING) { launchSingleTop = true } },
                onPushSettings = { nav.navigate(Routes.PUSH) { launchSingleTop = true } },
                onMeteredSettings = { nav.navigate(Routes.METERED) { launchSingleTop = true } },
                onDiagnostic = { nav.navigate(Routes.DIAGNOSTIC) { launchSingleTop = true } },
                updates = container.updates,
                onUpdateSettings = { nav.navigate(Routes.UPDATES) { launchSingleTop = true } },
                onOpenItem = { nav.navigate(Routes.item(it)) { launchSingleTop = true } },
                onOpenImage = { id, slot -> nav.navigate(Routes.viewer(id, slot)) { launchSingleTop = true } },
                onOpenCodeFile = { id, slot -> nav.navigate(Routes.code(id, slot)) { launchSingleTop = true } },
                sentSubmission = sendViewModel.submission,
                onUndoSend = {
                    // The compose screen shows the text back once the core has cancelled, or says "too late".
                    sendViewModel.undo()
                    nav.navigate(Routes.SEND) { launchSingleTop = true }
                },
                onSentBannerTimeout = sendViewModel::onBannerTimeout,
            )
        }
        composable(Routes.SEND) { entry ->
            SendScreen(
                sendViewModel,
                onBack = back(entry),
                // Sent from a contact's sheet: back to the feed, where the "Sent / Undo" banner is. Otherwise back where it was opened.
                onSent = sent@{
                    if (!onTop(entry)) return@sent
                    val fromContact = nav.previousBackStackEntry?.destination?.route == Routes.CONTACT
                    if (!fromContact || !nav.popBackStack(Routes.FEED, inclusive = false)) nav.popBackStack()
                },
            )
        }
        composable(Routes.DEVICES) { entry ->
            DevicesScreen(
                devicesViewModel,
                onBack = back(entry),
                onAddDevice = { nav.navigate(Routes.INVITE) { launchSingleTop = true } },
            )
        }
        composable(Routes.CONTACTS) {
            // Scoped to this destination: the search and the filter are gone when the list is left.
            val contactsViewModel = containerViewModel { ContactsViewModel(it.core.contacts) }
            ContactsScreen(
                contactsViewModel,
                onBack = { nav.popBackStack() },
                onOpenContact = { nav.navigate(Routes.contact(it)) { launchSingleTop = true } },
                onOpenRequests = { nav.navigate(Routes.REQUESTS) { launchSingleTop = true } },
                onAddContact = if (contactsAvailable) {
                    { nav.navigate(Routes.addContact()) { launchSingleTop = true } }
                } else {
                    null
                },
            )
        }
        composable(Routes.REQUESTS) {
            // Scoped to this destination: the ticked boxes and the open card are gone when the screen is left.
            val requestsViewModel = containerViewModel { RequestsViewModel(it.core.contacts) }
            RequestsScreen(requestsViewModel, onBack = { nav.popBackStack() })
        }
        composable(Routes.CONTACT, arguments = listOf(navArgument("peer") { type = NavType.StringType })) { entry ->
            val peer = entry.arguments?.getString("peer").orEmpty()
            val sheetViewModel = containerViewModel { ContactSheetViewModel(it.core.contacts, peer) }
            ContactSheetScreen(
                sheetViewModel,
                onBack = { nav.popBackStack() },
                // Only while the relay offers contacts; the sheet shows the button for a suspended contact or one to verify again.
                onVerifyAgain = if (contactsAvailable) {
                    { nav.navigate(Routes.addContact(peer)) { launchSingleTop = true } }
                } else {
                    null
                },
                // The send screen with this contact chosen, the draft in progress kept; the sheet shows the button only when the contact can be
                // chosen there. Back returns to the sheet.
                onSend = { recipient ->
                    sendViewModel.chooseContact(recipient)
                    nav.navigate(Routes.SEND) { launchSingleTop = true }
                },
            )
        }
        composable(
            Routes.ADD_CONTACT,
            arguments = listOf(navArgument("peer") { type = NavType.StringType; nullable = true; defaultValue = null }),
        ) { entry ->
            val reverifyPeer = entry.arguments?.getString("peer")
            // Scoped to this destination: leaving the screen, by any way, closes the exchange at the relay and drops what was typed.
            val addContactViewModel = containerViewModel { app ->
                AddContactViewModel(
                    app.core.contacts,
                    relay = { app.core.relayUrl()?.let(RelayAddress::authority) },
                    appScope = app.scope,
                    reverifyPeer = reverifyPeer,
                )
            }
            AddContactScreen(
                addContactViewModel,
                onBack = { nav.popBackStack() },
                onFinished = { added ->
                    if (reverifyPeer != null) {
                        // Back to the sheet that asked for it.
                        nav.popBackStack()
                    } else {
                        nav.navigate(Routes.contact(added)) {
                            popUpTo(Routes.ADD_CONTACT) { inclusive = true }
                            launchSingleTop = true
                        }
                    }
                },
            )
        }
        composable(Routes.PUSH) { entry ->
            PushSettingsScreen(container.push, onBack = back(entry))
        }
        composable(Routes.METERED) { entry ->
            // Scoped to this destination: the switch is read again from the core each time the screen opens.
            val meteredViewModel = containerViewModel { MeteredSettingsViewModel(it.core) }
            MeteredSettingsScreen(meteredViewModel, onBack = back(entry))
        }
        composable(Routes.DIAGNOSTIC) { entry ->
            // Scoped to this destination: a new report is built each time the screen opens.
            val diagnosticViewModel = containerViewModel { DiagnosticReportViewModel(it.core) }
            DiagnosticReportScreen(
                diagnosticViewModel,
                onCopy = { container.clipboard.copy(it, sensitive = false) },
                onBack = back(entry),
            )
        }
        composable(Routes.UPDATES) {
            container.updates?.let { UpdateSettingsScreen(it, onBack = { nav.popBackStack() }) }
        }
        composable(Routes.ITEM, arguments = listOf(navArgument("id") { type = NavType.StringType })) { entry ->
            val itemId = entry.arguments?.getString("id").orEmpty()
            ItemDetailScreen(
                itemId = itemId,
                viewModel = feedViewModel,
                onBack = back(entry),
                onOpenImage = { slot -> nav.navigate(Routes.viewer(itemId, slot)) { launchSingleTop = true } },
                onOpenCodeFile = { slot -> nav.navigate(Routes.code(itemId, slot)) { launchSingleTop = true } },
            )
        }
        composable(
            Routes.CODE,
            arguments = listOf(
                navArgument("id") { type = NavType.StringType },
                navArgument("slot") { type = NavType.IntType },
            ),
        ) { entry ->
            val itemId = entry.arguments?.getString("id").orEmpty()
            CodeFileScreen(
                itemId = itemId,
                startSlot = entry.arguments?.getInt("slot") ?: 0,
                viewModel = feedViewModel,
                onBack = back(entry),
                onOpenDetail = openItemDetail(entry, Routes.CODE, itemId),
            )
        }
        composable(
            Routes.VIEWER,
            arguments = listOf(
                navArgument("id") { type = NavType.StringType },
                navArgument("slot") { type = NavType.IntType },
            ),
        ) { entry ->
            val itemId = entry.arguments?.getString("id").orEmpty()
            ImageViewerScreen(
                itemId = itemId,
                startSlot = entry.arguments?.getInt("slot") ?: 0,
                viewModel = feedViewModel,
                onBack = back(entry),
                onOpenDetail = openItemDetail(entry, Routes.VIEWER, itemId),
            )
        }
    }

    // Deep links and notification taps. They only navigate or pre-fill; nothing is ever sent from here.
    val link by mainViewModel.link.collectAsStateWithLifecycle()
    LaunchedEffect(link, paired) {
        val pending = link ?: return@LaunchedEffect
        when {
            pending is DeepLink.Pair -> if (!paired) {
                pairingViewModel.offerPayload(pending.payload, pending.relayUrl)
                nav.navigate(Routes.PAIR) { launchSingleTop = true }
            }
            pending is DeepLink.Setup -> if (!paired) {
                pendingSetup = pending
                nav.navigate(Routes.CREATE) { launchSingleTop = true }
            }
            !paired -> Unit
            else -> when (pending) {
                DeepLink.Open -> nav.navigate(Routes.FEED) { popUpTo(Routes.FEED); launchSingleTop = true }
                is DeepLink.Send -> {
                    sendViewModel.prefill(pending)
                    nav.navigate(Routes.SEND) { launchSingleTop = true }
                }
                is DeepLink.Item -> nav.navigate(Routes.item(pending.id)) { launchSingleTop = true }
                // The tap on the "New request" notification (an internal intent, never a URI).
                DeepLink.Requests -> nav.navigate(Routes.REQUESTS) { launchSingleTop = true }
                is DeepLink.Pair -> Unit
                is DeepLink.Setup -> Unit
            }
        }
        mainViewModel.consume()
    }
}
