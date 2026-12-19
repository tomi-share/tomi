import SwiftUI
import TomiDesign
import TomiKit

/// Screens reachable from the feed.
enum Route: Hashable {
    case item(String)
    case send
    case devices
    case invite
    /// The contacts of this person (other people's spaces they send files to), and one of them by its space id.
    case contacts
    case contact(String)
    /// "Add a contact", and "Verify again" for the contact it is given (its space id).
    case addContact
    case verifyAgain(String)
    /// The requests of the contacts (what they offered to send): from the banner of the feed, the contacts row and the notification.
    case requests
    case onboarding
    /// "Metered networks": the setting of the history transfer on a metered connection.
    case metered
    /// "Diagnostic report": a text to give to whoever helps, with no content and no name.
    case diagnostic
    /// The code file reader.
    case code(ViewerRequest)
}

/// Root of the app: the opening state; then, on a device that has not joined a space, the pairing screen (and the
/// first-launch explanation after it); otherwise the feed in a navigation stack (detail, send, devices).
struct RootView: View {
    @Environment(AppContainer.self) private var container

    var body: some View {
        Group {
            if let feed = container.feed, let core = container.core, container.pairingFlow != nil {
                ReadyRoot(container: container, feed: feed, core: core)
            } else if case let .unreadable(resetFailed) = container.phase {
                UnreadableDataScreen(
                    resetFailed: resetFailed,
                    onRetry: { container.retryOpening() },
                    onReset: { container.resetUnreadableData() }
                )
            } else if case .misconfigured = container.phase {
                MisconfiguredScreen { container.retryOpening() }
            } else {
                opening
            }
        }
        // Under the cover, VoiceOver does not read what it hides either.
        .accessibilityHidden(container.coversSensitiveContent)
        .tint(TomiColor.brand)
        // A secret on screen: covered in the app switcher and while the screen is recorded or mirrored.
        .overlay {
            if container.coversSensitiveContent {
                PrivacyCover(
                    captured: container.coverIsForCapture,
                    pairing: container.pairingFlow == true,
                    onLeave: { container.leaveSensitiveContent() },
                    onAllowForDev: allowCaptureForDev
                )
                    .transition(.identity)
            }
        }
        // The first screen is chosen once the core has read its state (paired or not), never before.
        .onChange(of: container.core?.state.loaded == true, initial: true) { _, loaded in
            if loaded { container.coreLoaded() }
        }
    }

    private var allowCaptureForDev: (() -> Void)? {
        #if DEBUG || TOMI_DEV_TOOLS
        return { container.allowCaptureForDev() }
        #else
        return nil
        #endif
    }

    /// The logotype where the header of the feed puts it (beside an occupied corner, on the line of the status content
    /// or of the window controls), so that it does not move when the feed shows.
    private var opening: some View {
        ActionBarScaffold { layout in
            let band = layout.topBand
            ZStack {
                TomiColor.bg.ignoresSafeArea()
                VStack(alignment: .leading, spacing: TomiSpace.s5) {
                    Image("TomiLogotype")
                        .renderingMode(.template)
                        .resizable()
                        .scaledToFit()
                        .frame(height: 32)
                        .foregroundStyle(TomiColor.logo)
                        .accessibilityLabel(Text("app_name"))
                    TomiLinearProgress().frame(maxWidth: 160)
                    Spacer()
                }
                .padding(.leading, max(TomiSpace.screen, CGFloat(band?.leading ?? 0)))
                .padding(.trailing, max(TomiSpace.screen, CGFloat(band?.trailing ?? 0)))
                .padding(.top, layout.headerCenter == nil ? TomiSpace.s4 : layout.topPadding(rowHeight: 32))
                .frame(maxWidth: TomiLayout.readableWidth, alignment: .leading)
                .frame(maxWidth: .infinity)
                .ignoresSafeArea(.container, edges: band == nil ? [] : .top)
            }
        } bar: { _ in
            EmptyView()
        }
    }
}

/// The app once the core is open: pairing, first launch, or the feed.
private struct ReadyRoot: View {
    let container: AppContainer
    let feed: FeedViewModel
    let core: any TomiCore
    @State private var path: [Route] = []

    var body: some View {
        content
            .onChange(of: core.state.isPaired) { _, paired in
                if !paired {
                    path = []
                    container.pairingLost()
                }
            }
            // "Envoyer avec Tomi" (App Shortcut).
            .onReceive(NotificationCenter.default.publisher(for: PendingShortcut.didChange)) { _ in takeShortcut() }
            .onAppear { takeShortcut() }
            // A notification, a link or a shortcut asks for a screen of the feed.
            .onChange(of: container.pendingRoute, initial: true) { _, _ in takePendingRoute() }
            // Asked during the entry (pairing, "Appareil ajouté"): taken once the feed shows.
            .onChange(of: container.pairingFlow) { _, _ in
                takePendingRoute()
                takeShortcut()
                takeRelayRevocations()
            }
            .onChange(of: container.onboardingFlow) { _, _ in takeRelayRevocations() }
            // The relay alone removed a device: a one-time notice, never a blocking one.
            .onChange(of: core.state.relayRevocations, initial: true) { _, _ in takeRelayRevocations() }
            .onChange(of: container.resetPathRequested) { _, reset in
                guard reset else { return }
                container.resetPathRequested = false
                feed.viewerRequest = nil
                feed.fileRequest = nil
                path = []
            }
            // The network came back: one automatic attempt of a pending departure, and the sends that wait leave.
            .onChange(of: container.network.isOnline) { _, online in
                guard online else { return }
                container.departureComeBack()
                container.retryWaitingSends()
            }
            #if os(macOS)
            // Escape on the Mac goes back one screen (`MacSurfaces.escape`). Not from a screen whose way back does
            // more than leave (an invitation being shown, the first-launch page, an exchange of contacts that goes back one step
            // at a time): they keep their own button.
            .onChange(of: path.count, initial: true) { _, depth in container.stackDepth = depth }
            .onChange(of: container.backRequests) { _, _ in
                switch path.last {
                case .invite?, .onboarding?, .addContact?, .verifyAgain?, nil: break
                default: path.removeLast()
                }
            }
            #endif
    }

    @ViewBuilder
    private var content: some View {
        if container.pairingFlow == true {
            EntryFlow(container: container, core: core)
        } else if container.onboardingFlow {
            NavigationStack {
                OnboardingScreen { container.finishOnboarding() }
                    .screenControls()
            }
            .systemBarControls()
        } else {
            stack
        }
    }

    private var stack: some View {
        NavigationStack(path: $path) {
            FeedScreen(
                model: feed,
                onOpenItem: { path.append(.item($0)) },
                onDevices: { path.append(.devices) },
                onSend: { path.append(.send) },
                // Only on a relay that offers contacts (never in the demo).
                onContacts: core.contacts.state.available ? { path.append(.contacts) } : nil,
                // How many requests wait for an answer, and nothing else (never in the demo, nor while the relay offers no contacts).
                pendingRequests: core.isDemo ? 0 : RequestLogic.bannerCount(available: core.contacts.state.available, requests: core.contacts.state.requests),
                onOpenRequests: { path.append(.requests) },
                onShareHelp: { path.append(.onboarding) },
                onMeteredSettings: { path.append(.metered) },
                onDiagnostic: { path.append(.diagnostic) },
                leave: container.leave,
                gate: container.gate,
                send: container.send,
                onUndoSend: {
                    // The send screen shows the draft back once the core has cancelled, or says "too late".
                    if let send = container.send { Task { await send.undo() } }
                    if path.last != .send { path.append(.send) }
                },
                isOnTop: path.isEmpty
            )
            .hiddenNavigationBar()
            .appWindowTitle()
            .screenControls()
            .navigationDestination(for: Route.self) { route in
                destination(route).screenControls()
            }
        }
        .systemBarControls()
        // One presenter for the whole stack: the feed stays under the detail.
        // The image viewer, over everything (night background, no bars).
        .coverScreen(item: Binding(get: { feed.viewerRequest }, set: { feed.viewerRequest = $0 })) { request in
            ImageViewerScreen(request: request, model: feed, onClose: { feed.viewerRequest = nil }) { id in
                feed.viewerRequest = nil
                path.append(.item(id))
            }
        }
        // Another file (documents, audio, video): the file viewer, over everything like the image viewer.
        .coverScreen(item: Binding(get: { feed.fileRequest }, set: { feed.fileRequest = $0 })) { request in
            FileViewerScreen(request: request, model: feed, onClose: { feed.fileRequest = nil }) { id in
                feed.fileRequest = nil
                path.append(.item(id))
            }
        }
        // "Send to a contact" of the menu of a card: only contacts here (no "My devices" row). A tap on a row sends and closes it, with no
        // confirm button except for a hidden item, confirmed and authenticated once the sheet is closed; "Withdraw" on the card of the feed
        // takes it back while the contact has not answered.
        .sheet(
            item: Binding(get: { feed.contactPickerItem }, set: { feed.contactPickerItem = $0 }),
            onDismiss: { feed.contactPickerClosed() }
        ) { item in
            RecipientPicker(
                contacts: feed.contactChoices, selected: nil, deviceNames: [], includeMyDevices: false, hidden: item.secret,
                onPick: { feed.pickContact($0, for: item) }
            )
        }
        .hiddenSendConfirmation(
            Binding(get: { feed.hiddenSendRecipient }, set: { feed.hiddenSendRecipient = $0 }), gate: container.gate,
            feedback: container.feedback
        ) { peer in feed.confirmHiddenSend(to: peer) }
        // A send to a contact that the job could not hand to the core: said once, with its reason (never a name, a file or a path), when
        // the feed is in front (Android collects it only while the feed is started).
        .onChange(of: container.contactSendOutcomes.pending, initial: true) { _, _ in showSendFailure() }
        .onChange(of: path.isEmpty) { _, _ in showSendFailure() }
        // A code file: pushed on the stack.
        .onChange(of: feed.codeRequest) { _, request in
            guard let request else { return }
            feed.codeRequest = nil
            path.append(.code(request))
        }
    }

    @ViewBuilder
    private func destination(_ route: Route) -> some View {
        switch route {
        case let .item(id):
            ItemDetailScreen(itemId: id, model: feed)
        case .send:
            if let send = container.send, let picked = container.picked {
                SendScreen(model: send, picked: picked, gate: container.gate, feedback: container.feedback) {
                    // Sent from a contact's page: back to the feed, where the "Sent / Undo" banner is. Otherwise back where it
                    // was opened.
                    guard path.last == .send else { return }
                    if case .contact = path.dropLast().last { path.removeAll() } else { path.removeLast() }
                }
            }
        case .devices:
            DevicesScreen(core: core, gate: container.gate, feedback: container.feedback) { path.append(.invite) }
        case .invite:
            InviteScreen(core: core)
        case .contacts:
            ContactsScreen(
                contacts: core.contacts,
                onOpenContact: { path.append(.contact($0)) },
                onOpenRequests: { path.append(.requests) },
                onAddContact: core.contacts.state.available ? { path.append(.addContact) } : nil
            )
        case .requests:
            RequestsScreen(contacts: core.contacts, feedback: container.feedback)
        case let .contact(peer):
            ContactSheetScreen(
                contacts: core.contacts, peer: peer, feedback: container.feedback,
                onBack: { if path.last == .contact(peer) { path.removeLast() } },
                // Only while the relay offers contacts; the page shows the button for a suspended contact or one to verify again.
                onVerifyAgain: core.contacts.state.available ? { path.append(.verifyAgain(peer)) } : nil,
                // The send screen with this contact chosen, the draft in progress kept; the page shows the button only when the contact
                // can be chosen there. Back returns to the page.
                onSend: container.send == nil ? nil : { (recipient: Recipient) in
                    container.send?.chooseContact(recipient)
                    if path.last != .send { path.append(.send) }
                }
            )
        case .addContact:
            AddContactScreen(
                core: core,
                onBack: { if path.last == .addContact { path.removeLast() } },
                onFinished: { added in
                    // The new contact's page replaces this screen.
                    if let index = path.lastIndex(of: .addContact) { path.removeSubrange(index...) }
                    path.append(.contact(added))
                }
            )
        case let .verifyAgain(peer):
            AddContactScreen(
                core: core, reverifyPeer: peer,
                onBack: { if path.last == .verifyAgain(peer) { path.removeLast() } },
                // Back to the page that asked for it.
                onFinished: { _ in if path.last == .verifyAgain(peer) { path.removeLast() } }
            )
        case let .code(request):
            CodeFileScreen(request: request, model: feed, prefs: container.prefs, onClose: {
                // With what was opened from it (its details): nothing of a hidden file stays a "back" away.
                if let index = path.lastIndex(of: .code(request)) { path.removeSubrange(index...) }
            }, onDetails: { path.append(.item($0)) })
        case .metered:
            MeteredSettingsScreen(core: core)
        case .diagnostic:
            DiagnosticReportScreen(core: core, feedback: container.feedback)
        case .onboarding:
            OnboardingScreen(fromHelp: true) {
                container.prefs.onboardingDone = true
                if path.last == .onboarding { path.removeLast() }
            }
        }
    }

    private func showSendFailure() {
        guard path.isEmpty, let failure = container.contactSendOutcomes.pending else { return }
        container.contactSendOutcomes.shown()
        container.feedback.show(L10n.text("snackbar_offer_not_sent", L10n.text(ContactMessages.key(of: failure))))
    }

    private func takePendingRoute() {
        guard let route = container.pendingRoute, container.pairingFlow == false else { return }
        container.pendingRoute = nil
        // A viewer covers the whole stack: left open, it would hide the screen asked for.
        feed.viewerRequest = nil
        feed.fileRequest = nil
        path = [route]
    }

    /// Not during the entry (pairing, creation): the notice waits in the state until the feed shows.
    private func takeRelayRevocations() {
        guard container.pairingFlow == false, !container.onboardingFlow else { return }
        feed.showRelayRevocations()
    }

    private func takeShortcut() {
        guard PendingShortcut.openSend, container.pairingFlow == false else { return }
        PendingShortcut.openSend = false
        // A viewer covers the whole stack: left open, it would hide the screen asked for.
        feed.viewerRequest = nil
        feed.fileRequest = nil
        path = [.send]
    }

}

/// Routes of the entry, a device not in a space yet.
private enum EntryRoute: Hashable {
    case create, join
}

/// Welcome, then "Crée ton espace" or "Rejoins ton espace" (Android `TomiRoot`: `welcome`, `create`, `pair`). From the
/// creation, "Rejoindre l'espace existant" goes on to the join; the end of either leaves the entry for good.
private struct EntryFlow: View {
    let container: AppContainer
    let core: any TomiCore
    @State private var path: [EntryRoute] = []

    var body: some View {
        NavigationStack(path: $path) {
            WelcomeScreen(onCreateSpace: { path.append(.create) }, onJoinSpace: { path.append(.join) })
                .screenControls()
                .navigationDestination(for: EntryRoute.self) { route in
                    Group {
                    switch route {
                    case .create:
                        CreateSpaceDestination(core: core, takeLink: { container.takeSetupLink() }) {
                            path.append(.join)
                        } onFinished: {
                            container.finishPairing(showOnboarding: true)
                        }
                    case .join:
                        PairingScreen(
                            model: container.pairing,
                            localDeviceName: core.state.localDevice?.name ?? AppContainer.deviceName,
                            onFinished: { container.finishPairing(showOnboarding: true) },
                            onDemoEntered: { container.finishPairing(showOnboarding: false) }
                        )
                    }
                    }
                    .screenControls()
                }
        }
        .systemBarControls()
        // A pairing link opened the app: the join screen, with the link offered.
        .onChange(of: container.pendingJoin, initial: true) { _, join in
            guard join else { return }
            container.pendingJoin = false
            path = [.join]
        }
        // A creation link opened the app: the creation screen, with its relay and token offered.
        .onChange(of: container.pendingCreate, initial: true) { _, create in
            guard create else { return }
            container.pendingCreate = false
            path = [.create]
        }
        #if DEBUG
        .onChange(of: container.debugEntryRoute, initial: true) { _, route in
            guard let route else { return }
            container.debugEntryRoute = nil
            path = route == "create" ? [.create] : (route == "join" ? [.join] : [])
        }
        #endif
        // A pairing settled at start-up while the join screen waits on its first step.
        .onChange(of: core.state.isPaired) { _, paired in
            container.pairing.pairedChanged(paired)
            // Paired while on Welcome (a pairing interrupted by a stop, settled at start-up): nothing left to enter.
            if paired && path.isEmpty { container.finishPairing(showOnboarding: true) }
        }
        // "Masquer et revenir" of the privacy cover: the pairing code or the new space leave the screen.
        .onChange(of: container.leaveEntryRequests) { _, _ in path = [] }
        #if os(macOS)
        // Told so that Escape does not close anything here; the screens of the entry go back by their own button
        // only (creating a space or joining one has steps that must not be skipped).
        .onChange(of: path.count, initial: true) { _, depth in container.stackDepth = depth }
        #endif
        .onChange(of: path) { old, new in
            // Back from the join to an earlier screen: the pairing in progress (if any) is left.
            if old.contains(.join) && !new.contains(.join) { container.pairing.reset() }
        }
    }
}

/// "Crée ton espace" with a model of its own: the token lives as long as the screen.
private struct CreateSpaceDestination: View {
    let core: any TomiCore
    /// The creation link that opened the app, if any: taken once, when the model is built.
    let takeLink: () -> ParsedSetupLink?
    let onJoinInstead: () -> Void
    let onFinished: () -> Void
    /// Built once, when the screen shows (not at every evaluation of the destination).
    @State private var model: CreateSpaceViewModel?

    var body: some View {
        Group {
            if let model {
                CreateSpaceScreen(model: model, onJoinInstead: onJoinInstead, onFinished: onFinished)
            } else {
                TomiColor.bg.ignoresSafeArea()
            }
        }
        .onAppear {
            if model == nil {
                let created = CreateSpaceViewModel(core: core, suggestedName: AppContainer.deviceName)
                if let link = takeLink() { created.offerLink(relayUrl: link.relayUrl, token: link.token) }
                #if DEBUG
                // Tests against a local relay on a simulator that cannot type: `-TomiDebugInstallToken <token>`.
                if let token = UserDefaults.standard.string(forKey: "TomiDebugInstallToken") { created.onTokenChange(token) }
                #endif
                model = created
            }
        }
    }
}

#Preview {
    RootView().environment(AppContainer(mode: .demo(startPaired: true, assets: nil)))
}
