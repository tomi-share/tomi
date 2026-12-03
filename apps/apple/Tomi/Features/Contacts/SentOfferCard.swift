import SwiftUI
import TomiDesign
import TomiKit

/// One offer sent to a contact, on the "Sent" list of that contact's page (and, later, in the "Sent to contacts" section of the feed).
/// Android `SentOfferCard`. It says where the offer is (never what the recipient did with the files: refused, ended, removed and blocked
/// all read "Not accepted"), and offers "Withdraw" while the recipient has not answered and "Clear" once it is over (`OfferCards.action`,
/// from what the core says). Both ask first.
///
/// `recipientName` is what this person calls the contact (nil when the contact is not known any more); it is shown as "to <name>" only
/// when `showRecipient` (the feed: the page is already that contact's). The names of the files are content: shown here, on this device,
/// and nowhere else.
struct SentOfferCard: View {
    let offer: OutgoingOffer
    let recipientName: String?
    let showRecipient: Bool
    let busy: Bool
    let onWithdraw: (String) -> Void
    let onDismiss: (String) -> Void
    @State private var confirming: OfferAction?

    var body: some View {
        TomiCard {
            VStack(alignment: .leading, spacing: TomiSpace.s2) {
                HStack(alignment: .top, spacing: TomiSpace.s2) {
                    Text(verbatim: title)
                        .tomiText(.mono)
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
                    Text(verbatim: stateLine(now: context.date))
                        .tomiText(.caption)
                        .foregroundStyle(offer.state == .failed ? TomiColor.error : TomiColor.textMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                switch OfferCards.action(offer) {
                case .withdraw:
                    Button(L10n.text("contact_offer_withdraw")) { confirming = .withdraw }
                        .buttonStyle(.tomiSecondary)
                        .disabled(busy)
                case .dismiss:
                    Button(L10n.text("contact_offer_dismiss")) { confirming = .dismiss }
                        .buttonStyle(.tomiText)
                        .disabled(busy)
                case .none:
                    EmptyView()
                }
            }
        }
        .accessibilityElement(children: .contain)
        .alert(
            confirming == .withdraw ? L10n.text("contact_withdraw_title") : L10n.text("sent_offer_clear_title"),
            isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } })
        ) {
            Button(L10n.text("action_cancel"), role: .cancel) { confirming = nil }
            if confirming == .withdraw {
                Button(L10n.text("contact_offer_withdraw")) {
                    confirming = nil
                    onWithdraw(offer.offerId)
                }
            } else {
                // Local only: the card goes from this device. What the other person accepted is theirs, and nothing is sent to them.
                Button(L10n.text("contact_offer_dismiss")) {
                    confirming = nil
                    onDismiss(offer.offerId)
                }
            }
        } message: {
            if confirming == .withdraw {
                Text(verbatim: L10n.text("contact_withdraw_body", recipientName ?? L10n.text("sent_offer_unknown_contact")))
            } else {
                Text("sent_offer_clear_body")
            }
        }
    }

    /// "name.pdf", "name.pdf + 2 more files", or "3 files · 4.2 MB" when this device does not know the names (an offer another device
    /// made).
    private var title: String {
        guard let first = OfferCards.firstName(offer) else {
            return L10n.plural("attachments_summary_files", offer.fileCount, formatFileSize(offer.totalBytes))
        }
        if offer.fileCount > 1 {
            return L10n.text("contact_offer_title_more", first, L10n.plural("more_files", offer.fileCount - 1))
        }
        return first
    }

    /// The state of the offer, then how long it waits or when it ended.
    private func stateLine(now: Date) -> String {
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
