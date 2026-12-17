import SwiftUI
import TomiDesign
import TomiKit

/// One offer sent to a contact, on the "Sent" list of that contact's page and in the "Sent to contacts" section of the feed. Android
/// `SentOfferCard`. A compact card: what names the offer (its title, else its first file, else its link or the first line of its text:
/// `OfferCards.heading`), the recipient, and where the offer is (never what the recipient did with it: refused, ended, removed and
/// blocked all read "Not accepted"). A tap opens the detail (`SentOfferDetail`). "Withdraw" stays on the card while the recipient has not
/// answered (it asks first). Once the offer is over the card is deleted from this device by the swipe of the feed (the brand blue, the
/// "delete from this device" icon and label), its context menu or its accessibility action: no button, no confirmation, like archiving;
/// the recipient's copy is never touched (`OfferCards.action`, from what the core says).
///
/// `recipientName` is what this person calls the contact (nil when the contact is not known any more); it is shown as "to <name>" only
/// when `showRecipient` (the feed: the page is already that contact's). The message and the names of the files are content: shown here,
/// on this device, and nowhere else.
struct SentOfferCard: View {
    let offer: OutgoingOffer
    let recipientName: String?
    let showRecipient: Bool
    let busy: Bool
    let onWithdraw: (String) -> Void
    let onDismiss: (String) -> Void
    @Binding var openSwipe: String?
    @State private var confirmingWithdraw = false
    @State private var showingDetail = false

    /// The card can be deleted from this device now.
    private var deletable: Bool { OfferCards.action(offer) == .dismiss && !busy }

    var body: some View {
        swipeable
            .contextMenu {
                Button(L10n.text("action_details")) { showingDetail = true }
                if deletable {
                    Button(role: .destructive) {
                        onDismiss(offer.offerId)
                    } label: {
                        Label { Text("action_delete_local") } icon: { TomiIcon.delete.image }
                    }
                }
            }
            .sheet(isPresented: $showingDetail) {
                SentOfferDetail(offer: offer, recipientName: recipientName)
            }
            .alert(L10n.text("contact_withdraw_title"), isPresented: $confirmingWithdraw) {
                Button(L10n.text("action_cancel"), role: .cancel) {}
                Button(L10n.text("contact_offer_withdraw")) { onWithdraw(offer.offerId) }
            } message: {
                Text(verbatim: L10n.text("contact_withdraw_body", recipientName ?? L10n.text("sent_offer_unknown_contact")))
            }
    }

    /// The card, wrapped in the swipe that deletes it from this device when it can be (iOS; on the Mac, the context menu and the
    /// accessibility action, like archiving).
    @ViewBuilder
    private var swipeable: some View {
        #if os(iOS)
        if deletable {
            SwipeToAct(
                id: offer.offerId, openId: $openSwipe,
                end: SwipeSide(icon: TomiIcon.delete.image, label: Text("action_delete_local"), perform: { onDismiss(offer.offerId) })
            ) { card }
        } else {
            card
        }
        #else
        if deletable {
            card.accessibilityAction(named: Text("action_delete_local")) { onDismiss(offer.offerId) }
        } else {
            card
        }
        #endif
    }

    private var card: some View {
        TomiCard {
            VStack(alignment: .leading, spacing: TomiSpace.s2) {
                HStack(alignment: .top, spacing: TomiSpace.s2) {
                    Text(verbatim: headingText)
                        .tomiText(isFileHeading ? .mono : .body)
                        .foregroundStyle(TomiColor.text)
                        .lineLimit(2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if showRecipient, let recipientName {
                        Text(verbatim: L10n.text("sent_offer_to", recipientName))
                            .tomiText(.caption)
                            .foregroundStyle(TomiColor.textMuted)
                            .lineLimit(1)
                    }
                }
                // The countdown refreshes by itself; the timeline stops when the card is off screen.
                TimelineView(.periodic(from: .now, by: 30)) { context in
                    Text(verbatim: SentOfferText.stateLine(offer, now: context.date))
                        .tomiText(.caption)
                        .foregroundStyle(offer.state == .failed ? TomiColor.error : TomiColor.textMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if OfferCards.action(offer) == .withdraw {
                    Button(L10n.text("contact_offer_withdraw")) { confirmingWithdraw = true }
                        .buttonStyle(.tomiSecondary)
                        .disabled(busy)
                }
            }
        }
        .contentShape(Rectangle())
        .onTapGesture { showingDetail = true }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: Text("action_details")) { showingDetail = true }
    }

    private var isFileHeading: Bool {
        if case .file = OfferCards.heading(offer) { return true }
        return false
    }

    /// "Title", "name.pdf", "name.pdf + 2 more files", "3 files · 4.2 MB" when this device does not know the names (an offer another
    /// device made), "Text" for a message this device knows nothing of, or "Hidden content" (and its number of files).
    private var headingText: String {
        switch OfferCards.heading(offer) {
        case let .hidden(files):
            let hidden = L10n.text("hidden_content")
            return files == 0
                ? hidden : hidden + " · " + L10n.plural("attachments_summary_files", files, formatFileSize(offer.totalBytes))
        case let .title(text):
            return text
        case let .file(name, more):
            return more > 0 ? L10n.text("contact_offer_title_more", name, L10n.plural("more_files", more)) : name
        case let .count(files):
            return L10n.plural("attachments_summary_files", files, formatFileSize(offer.totalBytes))
        case .message:
            return L10n.text("kind_text")
        }
    }
}

/// The lines a card and the detail of a sent offer share.
enum SentOfferText {
    /// The state of the offer, then how long it waits or when it ended.
    static func stateLine(_ offer: OutgoingOffer, now: Date) -> String {
        let label = L10n.text(OfferCards.label(offer))
        let detail: String? = switch OfferCards.detail(offer) {
        case .expiresIn:
            formatRemaining(offer.expiresAt, now: now).map { L10n.text("expires_in", L10n.plural($0.resourceKey, $0.count)) }
        case .changedAt:
            formatTimestamp(offer.changedAt, now: now).text(yesterday: L10n.text("time_yesterday"))
        case .none:
            nil
        }
        return detail.map { L10n.text("contact_offer_state_detail", label, $0) } ?? label
    }
}

/// The detail of a sent offer, opened by a tap on its card (Android `SentOfferDetail`): the recipient, the state and the times, then what
/// was sent: the title, the link and the text (rendered like the card of a request, `OfferMessageView`), and the files with their names
/// and sizes when this device knows them. An offer another device of the person sent is only partly known here, and the detail says so.
struct SentOfferDetail: View {
    let offer: OutgoingOffer
    let recipientName: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ZStack {
                TomiColor.bg.ignoresSafeArea()
                ScrollView {
                    VStack(alignment: .leading, spacing: TomiSpace.s3) {
                        TimelineView(.periodic(from: .now, by: 30)) { context in
                            VStack(alignment: .leading, spacing: TomiSpace.s1) {
                                Text(verbatim: SentOfferText.stateLine(offer, now: context.date))
                                    .tomiText(.body)
                                    .foregroundStyle(offer.state == .failed ? TomiColor.error : TomiColor.text)
                                Text(verbatim: L10n.text(
                                    "contact_offer_state_detail", L10n.text("status_sent"),
                                    formatTimestamp(offer.createdAt, now: context.date).text(yesterday: L10n.text("time_yesterday"))
                                ))
                                .tomiText(.caption)
                                .foregroundStyle(TomiColor.textMuted)
                            }
                            .fixedSize(horizontal: false, vertical: true)
                        }
                        Divider()
                        // Nothing else is known of hidden content but the number of files and their size, on any device.
                        if offer.hidden { Text("hidden_content").tomiText(.body).foregroundStyle(TomiColor.text) }
                        OfferMessageView(message: offer.message)
                        let files = OfferCards.files(offer)
                        if !files.isEmpty {
                            VStack(alignment: .leading, spacing: TomiSpace.s1) {
                                ForEach(Array(files.enumerated()), id: \.offset) { _, file in
                                    HStack(alignment: .firstTextBaseline, spacing: TomiSpace.s2) {
                                        Text(verbatim: file.name)
                                            .tomiText(.mono)
                                            .foregroundStyle(TomiColor.text)
                                            .lineLimit(2)
                                            .frame(maxWidth: .infinity, alignment: .leading)
                                        if let size = file.size {
                                            Text(verbatim: formatFileSize(size))
                                                .tomiText(.caption)
                                                .foregroundStyle(TomiColor.textMuted)
                                        }
                                    }
                                }
                            }
                        }
                        if offer.fileCount > 0 && files.count < offer.fileCount {
                            // Not every name is known here: the count and the total say what was sent.
                            Text(verbatim: L10n.plural("attachments_summary_files", offer.fileCount, formatFileSize(offer.totalBytes)))
                                .tomiText(.caption)
                                .foregroundStyle(TomiColor.textMuted)
                        }
                        if OfferCards.knownInPart(offer) {
                            Text("sent_offer_other_device")
                                .tomiText(.caption)
                                .foregroundStyle(TomiColor.textMuted)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .padding(TomiSpace.screen)
                    .frame(maxWidth: TomiLayout.readableWidth, alignment: .leading)
                    .frame(maxWidth: .infinity)
                }
            }
            .navigationTitle(Text(verbatim: L10n.text(
                "sent_offer_detail_title", recipientName ?? L10n.text("sent_offer_unknown_contact")
            )))
            .inlineNavigationTitle()
            .toolbar {
                ToolbarItem(placement: .tomiTrailing) {
                    Button(L10n.text("action_close")) { dismiss() }
                        .barControl()
                }
            }
            .screenControls()
        }
        .systemBarControls()
        #if os(macOS)
        .frame(minWidth: 420, minHeight: 420)
        #endif
    }
}
