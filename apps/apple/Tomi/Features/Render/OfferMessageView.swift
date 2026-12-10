import SwiftUI
import TomiDesign
import TomiKit

/// The message of an offer to or from a contact: its title, its link, then its text, rendered as the feed renders a text: Markdown when
/// the sender said it is (`OfferMessage.markdown`), plain text otherwise, keeping its line breaks and with the links written in it
/// openable. Never HTML: an offer carries none. Nothing when the message is empty. Shown on the request card (before consenting) and in
/// the detail of a sent offer, on this device only: the message is content and is never printed. Android `OfferMessageView`. It lives
/// with the renderers, not in `Features/Contacts`: its text is selectable like any rendered text, and the contact screens never are
/// (`ContactsConfinementTests`, which guards the safety code).
struct OfferMessageView: View {
    let message: OfferMessage

    var body: some View {
        if !message.isEmpty {
            VStack(alignment: .leading, spacing: TomiSpace.s2) {
                if let title = nonBlank(message.title) {
                    Text(verbatim: title)
                        .tomiText(.subtitle)
                        .foregroundStyle(TomiColor.text)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                }
                if let url = nonBlank(message.url) {
                    // An http(s) link, checked by the core; it opens in the browser like a link of a rendered text.
                    Text(LinkExtractor.linked(url))
                        .tomiText(.body)
                        .foregroundStyle(TomiColor.text)
                        .tint(TomiColor.brand)
                        .lineLimit(3)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                if let text = message.text, !text.isEmpty {
                    if message.markdown {
                        ChunkedMarkdown(markdown: text, fallbackPlain: text)
                    } else {
                        Text(LinkExtractor.linked(text))
                            .tomiText(.body)
                            .foregroundStyle(TomiColor.text)
                            .tint(TomiColor.brand)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    }
                }
            }
            .environment(\.openURL, OpenURLAction { url in
                SafeLinks.isOpenable(url) ? .systemAction(url) : .discarded
            })
        }
    }

    private func nonBlank(_ value: String?) -> String? {
        guard let value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return value
    }
}
