import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/send/DeepLinkPrefill.kt.

/// What `tomi-share://send` does to the compose fields. Any web page can open that link, so it must never throw away
/// what the person was writing (a secret included): on an empty draft the link fills the fields; on a non-empty one it
/// is ADDED to the draft (the title only when there is none yet) and the person is told. Nothing is ever sent from here.
public enum DeepLinkPrefill {
    public struct Result: Equatable, Sendable {
        public let title: String
        public let text: String
        /// The link changed a draft in progress: the person is told.
        public let appended: Bool
        /// A draft was in progress: the caller must not reset it (secret switch, attachments, expiry, recipient), not
        /// even when the link added nothing.
        public let keepsDraft: Bool
    }

    public static func apply(
        currentTitle: String, currentText: String, hasAttachments: Bool, title: String?, url: String?, text: String?
    ) -> Result {
        let incoming = [url, text].compactMap { $0 }.joined(separator: "\n")
        let draftIsEmpty = currentTitle.isBlank && currentText.isBlank && !hasAttachments
        if draftIsEmpty { return Result(title: title ?? "", text: incoming, appended: false, keepsDraft: false) }

        let mergedTitle = currentTitle.isBlank ? title ?? "" : currentTitle
        let mergedText: String
        if incoming.isEmpty {
            mergedText = currentText
        } else if currentText.isBlank {
            mergedText = incoming
        } else {
            var kept = Substring(currentText)
            while kept.last == "\n" { kept.removeLast() }
            mergedText = String((kept + "\n" + incoming).prefix(SharePayloadParser.maxText))
        }
        let appended = !incoming.isEmpty || (currentTitle.isBlank && !mergedTitle.isEmpty)
        return Result(title: mergedTitle, text: mergedText, appended: appended, keepsDraft: true)
    }
}
