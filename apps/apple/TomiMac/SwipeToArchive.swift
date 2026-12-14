import SwiftUI
import TomiKit

/// The Mac counterpart of the swipe of the iOS feed: no swipe on a Mac (as on Windows), the card is shown as it is.
/// Archiving and pinning stay in the context menu of the card, in the bar of the detail, and as accessibility actions.
struct SwipeToArchive<Content: View>: View {
    let item: TomiItem
    let action: ArchiveAction?
    let pinAction: PinAction?
    let model: FeedViewModel
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .accessibilityActions {
                if let action {
                    Button(LocalizedStringKey(action == .archive ? "action_archive" : "action_unarchive")) {
                        model.applyArchiveAction(item, action)
                    }
                }
                if let pinAction {
                    Button(LocalizedStringKey(pinAction == .pin ? "action_pin" : "action_unpin")) {
                        model.applyPinAction(item, pinAction)
                    }
                }
            }
    }
}
