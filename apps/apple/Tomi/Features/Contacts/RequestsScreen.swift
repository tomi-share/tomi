import SwiftUI
import TomiDesign
import TomiKit

/// The requests (Android `RequestsScreen`, mock-up IPhoneDemande): what contacts offered to send, and nothing of it before the person
/// agrees. Newest first, the first pending request expanded and the others collapsed; **every transfer is accepted or refused on its own
/// card** (there is no "accept all"). A card shows the sender, the message (title, link, text: `OfferMessageView`), the names and sizes of
/// the files, the count and the total, how long the request lives and what the sender suggests about keeping the copies, with the warnings
/// that cannot be dismissed. No preview of the files and no picture: nothing was downloaded, and the core read only the capped envelope. Of
/// hidden content the card says that it is hidden, the number of files and their size, nothing else. The same screen on iPhone, iPad and
/// the Mac.
@MainActor
struct RequestsScreen: View {
    @State private var model: RequestsViewModel
    let feedback: FeedbackCenter
    /// The request whose sender the person is about to block (confirmed first, like the button of a contact's page).
    @State private var blocking: String?

    init(contacts: any ContactsCore, feedback: FeedbackCenter) {
        _model = State(initialValue: RequestsViewModel(core: contacts))
        self.feedback = feedback
    }

    var body: some View {
        let ui = model.ui
        ZStack(alignment: .bottom) {
            TomiColor.bg.ignoresSafeArea()
            if ui.loaded { list(ui) }
            FeedbackHost(center: feedback, bottomPadding: TomiSpace.s4)
        }
        .navigationTitle(Text("requests_title"))
        .inlineNavigationTitle()
        .toolbar {
            if ui.pendingCount > 0 {
                ToolbarItem(placement: .tomiTrailing) {
                    Text(verbatim: L10n.plural("contacts_requests_pending", ui.pendingCount))
                        .tomiText(.caption)
                        .foregroundStyle(TomiColor.brand)
                        .padding(.horizontal, TomiSpace.s3)
                        .padding(.vertical, TomiSpace.s1)
                        .background(TomiColor.brandContainer, in: Capsule())
                }
            }
        }
        .onChange(of: model.failure) { _, failure in
            if let failure { feedback.show(L10n.text(failure.messageKey)) }
        }
        .alert(
            blockTitle(ui),
            isPresented: Binding(get: { blocking != nil && blockedCard(ui) != nil }, set: { if !$0 { blocking = nil } })
        ) {
            Button(L10n.text("action_cancel"), role: .cancel) { blocking = nil }
            Button(L10n.text("contact_block"), role: .destructive) {
                if let id = blocking { Task { await model.block(id) } }
                blocking = nil
            }
        } message: {
            Text("contact_block_body")
        }
    }

    private func blockedCard(_ ui: RequestsUiState) -> RequestCardState? {
        ui.open.first { $0.request.offerId == blocking }
    }

    private func blockTitle(_ ui: RequestsUiState) -> String {
        L10n.text("contact_block_title", blockedCard(ui)?.request.from?.petname ?? "")
    }

    // MARK: List

    private func list(_ ui: RequestsUiState) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: TomiSpace.s3) {
                Text("requests_intro").tomiText(.caption).foregroundStyle(TomiColor.textMuted)
                if ui.open.isEmpty && ui.answered.isEmpty {
                    Text("requests_empty")
                        .tomiText(.body)
                        .foregroundStyle(TomiColor.textMuted)
                        .padding(.vertical, TomiSpace.s5)
                }
                ForEach(ui.open, id: \.request.offerId) { card in
                    if card.expanded {
                        ExpandedRequest(
                            card: card,
                            onKeep: { model.setKeep(card.request.offerId, $0) },
                            onAccept: { Task { await model.accept(card.request.offerId) } },
                            onRefuse: { Task { await model.refuse(card.request.offerId) } },
                            onBlock: { blocking = card.request.offerId }
                        )
                    } else {
                        CollapsedRequest(request: card.request) { model.expand(card.request.offerId) }
                    }
                }
                if !ui.answered.isEmpty {
                    Text("requests_answered_title")
                        .tomiText(.subtitle)
                        .foregroundStyle(TomiColor.text)
                        .padding(.top, TomiSpace.s3)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(ui.answered, id: \.offerId) { request in
                        AnsweredRequest(request: request) { Task { await model.dismiss(request.offerId) } }
                    }
                }
                Text(verbatim: L10n.text("requests_limits", RequestLogic.maxPendingPerContact, RequestLogic.offerLifetimeDays))
                    .tomiText(.caption)
                    .foregroundStyle(TomiColor.textMuted)
                    .padding(.vertical, TomiSpace.s2)
            }
            .padding(.horizontal, TomiSpace.screen)
            .padding(.top, TomiSpace.s1)
            .padding(.bottom, TomiSpace.s6)
            .frame(maxWidth: TomiLayout.readableWidth, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
    }
}

// MARK: Pieces of a card

/// The name this person gave the sender, or "Unknown sender" for a request that could not be attributed.
private func senderName(_ request: ContactRequest) -> String {
    request.from?.petname ?? L10n.text("requests_sender_unknown")
}

/// "2 files · 4.1 MB", or "Text" for a message with no file, after "Hidden content" when it is hidden (which says nothing of a message:
/// whether there is one is not known before the acceptance). The names are never part of a line that is not the file list.
private func countAndSize(_ request: ContactRequest) -> String {
    let count = request.preview?.fileCount ?? 0
    let hidden = RequestLogic.isHidden(request) ? L10n.text("hidden_content") : nil
    if count == 0 { return hidden ?? L10n.text("kind_text") }
    let files = L10n.plural("attachments_summary_files", count, formatFileSize(request.preview?.totalBytes ?? 0))
    return [hidden, files].compactMap { $0 }.joined(separator: " · ")
}

/// Who sends what: the name first, then the count (the plural of the files, whichever the position of the name in a language).
private func wantsToSend(_ request: ContactRequest) -> String {
    let name = senderName(request)
    if RequestLogic.isHidden(request) { return L10n.text("requests_wants_to_send_hidden", name) }
    let count = request.preview?.files.count ?? 0
    return count == 0 ? L10n.text("requests_wants_to_send_message", name) : L10n.plural("requests_wants_to_send", count, name)
}

/// "when it came · expires in 7 days": the expiry only while there is time left.
private func whenAndExpiry(_ request: ContactRequest, now: Date) -> String {
    var parts = [formatTimestamp(request.receivedAt, now: now).text(yesterday: L10n.text("time_yesterday"))]
    if let left = formatRemaining(request.expiresAt, now: now) {
        parts.append(L10n.text("expires_in", L10n.plural(left.resourceKey, left.count)))
    }
    return parts.joined(separator: " · ")
}

/// The warning mark: ochre, the colour of what waits and needs a look (never the red of an error).
private let warningTint = TomiColor.secondary

private struct CollapsedRequest: View {
    let request: ContactRequest
    let onOpen: () -> Void

    var body: some View {
        let warned = !RequestLogic.warnings(request).isEmpty
        Button(action: onOpen) {
            HStack(spacing: TomiSpace.s3) {
                ContactAvatar(name: request.from?.petname ?? "?")
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: senderName(request)).tomiText(.body).foregroundStyle(TomiColor.text).lineLimit(1)
                    TimelineView(.periodic(from: .now, by: 60)) { context in
                        Text(verbatim: [countAndSize(request), whenAndExpiry(request, now: context.date)].joined(separator: " · "))
                            .tomiText(.caption)
                            .foregroundStyle(TomiColor.textMuted)
                    }
                }
                Spacer(minLength: TomiSpace.s2)
                if warned {
                    Image(systemName: "exclamationmark.triangle")
                        .foregroundStyle(warningTint)
                        .accessibilityLabel(Text("requests_has_warning"))
                }
                Image(systemName: "chevron.down").font(.system(size: 13, weight: .semibold)).foregroundStyle(TomiColor.textMuted)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, TomiSpace.s4)
            .frame(minHeight: 64)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
            .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.border, lineWidth: TomiBorder.width))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }
}

private struct ExpandedRequest: View {
    let card: RequestCardState
    let onKeep: (Bool) -> Void
    let onAccept: () -> Void
    let onRefuse: () -> Void
    let onBlock: () -> Void

    var body: some View {
        let request = card.request
        let name = senderName(request)
        let files = request.preview?.files ?? []
        VStack(alignment: .leading, spacing: TomiSpace.s3) {
            HStack(spacing: TomiSpace.s3) {
                ContactAvatar(name: request.from?.petname ?? "?")
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: wantsToSend(request))
                        .tomiText(.subtitle)
                        .foregroundStyle(TomiColor.text)
                    TimelineView(.periodic(from: .now, by: 60)) { context in
                        Text(verbatim: [countAndSize(request), whenAndExpiry(request, now: context.date)].joined(separator: " · "))
                            .tomiText(.caption)
                            .foregroundStyle(TomiColor.textMuted)
                    }
                }
                Spacer(minLength: 0)
            }
            .accessibilityElement(children: .combine)
            if let level = request.from?.level { LevelBadge(level: level) }

            // The warnings come with the buttons: there is no way to dismiss them, and no button that skips them.
            ForEach(card.warnings, id: \.self) { WarningCard(warning: $0) }

            if RequestLogic.isHidden(request) {
                Text("requests_hidden_note")
                    .tomiText(.body)
                    .foregroundStyle(TomiColor.text)
                    .fixedSize(horizontal: false, vertical: true)
            }

            // Nothing for hidden content: the core gives no message and no name before the acceptance.
            if let message = request.preview?.message { OfferMessageView(message: message) }

            if !files.isEmpty { FileList(files: files) }

            // Shown only when the sender suggested a keep time. The sender never imposes an expiry: unticked, the copies never expire.
            if let suggestion = request.preview?.keepSuggestion {
                keepToggle(suggestion: suggestion, name: name)
            }

            if request.status == .accepting || card.working {
                VStack(alignment: .leading, spacing: TomiSpace.s1) {
                    Text("requests_accepting").tomiText(.caption).foregroundStyle(TomiColor.text)
                    TomiLinearProgress()
                }
            }
            if request.handledElsewhere {
                Text("requests_handled_elsewhere").tomiText(.caption).foregroundStyle(TomiColor.textMuted)
            }
            if card.contactSuspended {
                Text(verbatim: L10n.text("requests_suspended_note", name)).tomiText(.caption).foregroundStyle(TomiColor.error)
            }

            // "Refuse" and "Accept" side by side, one transfer at a time.
            HStack(spacing: TomiSpace.s2) {
                Button(L10n.text("requests_refuse"), action: onRefuse).buttonStyle(.tomiSecondary).disabled(!card.canRefuse)
                Button(L10n.text("requests_accept"), action: onAccept).buttonStyle(.tomiPrimary).disabled(!card.canAccept)
            }
            if request.from != nil {
                Button(L10n.text("requests_block", name), action: onBlock)
                    .buttonStyle(TomiTextButtonStyle(color: TomiColor.error))
                    .disabled(!card.canBlock)
            }
        }
        .padding(TomiSpace.s4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
        .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.border, lineWidth: TomiBorder.width))
        .accessibilityElement(children: .contain)
    }

    private func keepToggle(suggestion: Duration, name: String) -> some View {
        let base = Date()
        let seconds = Double(suggestion.components.seconds)
        let label = formatRemaining(base.addingTimeInterval(seconds), now: base).map { L10n.plural($0.resourceKey, $0.count) } ?? ""
        return Toggle(isOn: Binding(get: { card.keep }, set: onKeep)) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: L10n.text("requests_keep_title", label)).tomiText(.body).foregroundStyle(TomiColor.text)
                Text(verbatim: L10n.text("requests_keep_help", name)).tomiText(.caption).foregroundStyle(TomiColor.textMuted)
            }
        }
        .tint(TomiColor.brand)
        .disabled(card.working)
    }
}

/// The files, names and sizes, in the order of the offer. A program is marked. Names are content: on this screen and nowhere else.
private struct FileList: View {
    let files: [RequestFile]

    var body: some View {
        VStack(alignment: .leading, spacing: TomiSpace.s1) {
            ForEach(Array(files.enumerated()), id: \.offset) { _, file in
                HStack(spacing: TomiSpace.s2) {
                    if RequestLogic.isProgram(file.name) {
                        Image(systemName: "exclamationmark.triangle")
                            .font(.system(size: 13))
                            .foregroundStyle(warningTint)
                            .accessibilityLabel(Text("requests_program_tag"))
                    }
                    Text(verbatim: file.name).tomiText(.mono).foregroundStyle(TomiColor.text).lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Text(verbatim: formatFileSize(file.size)).tomiText(.caption).foregroundStyle(TomiColor.textMuted)
                }
            }
        }
        .padding(.horizontal, TomiSpace.s3)
        .padding(.vertical, TomiSpace.s2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(TomiColor.surfaceAlt, in: RoundedRectangle(cornerRadius: TomiRadius.small))
    }
}

/// A warning of a request. No button, no way to dismiss it, nothing that skips it.
private struct WarningCard: View {
    let warning: RequestWarning

    var body: some View {
        HStack(alignment: .top, spacing: TomiSpace.s3) {
            Image(systemName: "exclamationmark.triangle").foregroundStyle(warningTint).accessibilityHidden(true)
            Text(verbatim: text).tomiText(.body).foregroundStyle(TomiColor.text).fixedSize(horizontal: false, vertical: true)
        }
        .padding(TomiSpace.s3)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.small))
        .overlay(RoundedRectangle(cornerRadius: TomiRadius.small).strokeBorder(warningTint, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }

    private var text: String {
        switch warning {
        case .unknownSender: L10n.text("requests_warn_unknown_sender")
        case .executable: L10n.text("requests_warn_executable")
        }
    }
}

private struct AnsweredRequest: View {
    let request: ContactRequest
    let onDismiss: () -> Void

    var body: some View {
        let line = L10n.text(RequestLogic.answeredLabel(RequestLogic.answeredLine(request)))
        HStack(spacing: TomiSpace.s3) {
            ContactAvatar(name: request.from?.petname ?? "?")
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: senderName(request)).tomiText(.body).foregroundStyle(TomiColor.text).lineLimit(1)
                let when = formatTimestamp(request.receivedAt, now: Date()).text(yesterday: L10n.text("time_yesterday"))
                Text(verbatim: L10n.text("contact_offer_state_detail", line, when)).tomiText(.caption).foregroundStyle(TomiColor.textMuted)
            }
            Spacer(minLength: TomiSpace.s2)
            Button(L10n.text("contact_offer_dismiss"), action: onDismiss).buttonStyle(.tomiText).fixedSize()
        }
        .padding(.leading, TomiSpace.s4)
        .padding(.trailing, TomiSpace.s2)
        .frame(minHeight: 64)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
        .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.border, lineWidth: TomiBorder.width))
    }
}

// MARK: Banner

/// At the top of the feed while requests wait for an answer: a contact offered files, and nothing comes in until the person says yes.
/// Same card as the other banners. It is not dismissed ("Later"): it goes away by itself once every request is answered. It says how
/// many, never who or what.
struct RequestsBanner: View {
    let count: Int
    let onOpen: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: TomiSpace.s2) {
            Text("requests_title").tomiText(.subtitle).foregroundStyle(TomiColor.text)
            Text(verbatim: L10n.plural("requests_banner_text", count)).tomiText(.body).foregroundStyle(TomiColor.textMuted)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Button(L10n.text("action_open"), action: onOpen).buttonStyle(TomiTextButtonStyle()).fixedSize()
                Spacer(minLength: 0)
            }
        }
        .padding(TomiSpace.s4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(TomiColor.surfaceAlt, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
        .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.border, lineWidth: TomiBorder.width))
        .accessibilityElement(children: .contain)
    }
}
