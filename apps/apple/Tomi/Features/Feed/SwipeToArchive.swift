import SwiftUI
import TomiDesign
import TomiKit
import UIKit

/// The swipe of a card of the feed, in two stages like Android (`SwipeToArchive.kt`, rules in `SwipeArchiveLogic`): to
/// the LEFT it archives (in "Récents") or brings back (in "Archives"), to the RIGHT it pins, or unpins a pinned card.
/// Past 88 pt the card stays open on a tappable pill; past 58 % of the width the release runs the action. The decision
/// is made at release by the distance only, never by the speed; one strong haptic tick when entering the armed zone.
/// Never a deletion. A card has the side it can use only (`ArchiveSwipe.swipeAction`, `ArchiveSwipe.pinSwipeAction`): a
/// pinned one swipes to the right alone, an archived one to the left alone. The menu and the accessibility actions stay
/// the other ways.
struct SwipeToArchive<Content: View>: View {
    let item: TomiItem
    let action: ArchiveAction?
    let pinAction: PinAction?
    let model: FeedViewModel
    @ViewBuilder let content: () -> Content

    var body: some View {
        SwipeToAct(
            id: item.id,
            openId: Binding(get: { model.openSwipeItemId }, set: { model.openSwipeItemId = $0 }),
            end: action.map { action in
                SwipeSide(
                    icon: (action == .archive ? TomiIcon.archive : TomiIcon.unarchive).image,
                    label: Text(LocalizedStringKey(action == .archive ? "action_archive" : "action_unarchive")),
                    perform: { model.applyArchiveAction(item, action) }
                )
            },
            start: pinAction.map { action in
                SwipeSide(
                    // The pin it will have: outlined to pin, filled on a pinned card.
                    icon: (action == .pin ? TomiIcon.pin : TomiIcon.pinned).image,
                    label: Text(LocalizedStringKey(action == .pin ? "action_pin" : "action_unpin")),
                    perform: { model.applyPinAction(item, action) }
                )
            },
            content: content
        )
    }
}

/// What one side of a swiped card shows and does: the icon of its pill, the name of its accessibility action, the action.
struct SwipeSide {
    let icon: Image
    let label: Text
    let perform: () -> Void
}

/// The gesture of `SwipeToArchive`, for any card and any action: the same stages, the same colours (the brand blue) and the same
/// accessibility actions (the `label` of each side), with the icon of the action. `end` is the action of the swipe to the left,
/// `start` the one of the swipe to the right; the card does not move at all towards a side without an action. A card of a sent offer
/// uses it to delete the card from this device (Android `SwipeToArchive` with an `endVisual`). `openId` is the card that stays open on
/// its pill, one at a time among those that share it.
struct SwipeToAct<Content: View>: View {
    let id: String
    @Binding var openId: String?
    let end: SwipeSide?
    var start: SwipeSide?
    @ViewBuilder let content: () -> Content

    /// Negative: dragged to the left (the `end` action). Positive: to the right (the `start` action).
    @State private var offset: CGFloat = 0
    @State private var dragStart: CGFloat?
    @State private var zone = SwipeZone.closed
    @State private var exiting = false
    @State private var width: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private let actions = CGFloat(SwipeArchiveLogic.actionsWidthDp)
    private let pill = CGFloat(SwipeArchiveLogic.pillSizeDp)
    private var isOpen: Bool { openId == id && !exiting }
    /// How far the card is dragged, on whichever side: what the stages are measured on.
    private var reveal: Float { SwipeArchiveLogic.magnitude(Float(offset)) }
    private var onStartSide: Bool { SwipeArchiveLogic.isStartSide(Float(offset)) }
    private var anchors: SwipeAnchors {
        SwipeArchiveLogic.anchors(width: Float(width), openPx: Float(actions), hasEnd: end != nil, hasStart: start != nil)
    }

    var body: some View {
        ZStack(alignment: .trailing) {
            if offset < 0, let end { underlay(end, onStart: false) }
            // At the leading edge by its own frame: the alignment of the stack never changes while a card closes.
            if offset > 0, let start { underlay(start, onStart: true).frame(maxWidth: .infinity, alignment: .leading) }
            content()
                .offset(x: offset)
                .overlay {
                    // Open: a tap on the card closes it instead of opening the item.
                    if isOpen {
                        Color.clear.contentShape(Rectangle()).offset(x: offset).onTapGesture { close() }
                    }
                }
        }
        .background(GeometryReader { geo in Color.clear.onAppear { width = geo.size.width }.onChange(of: geo.size.width) { _, w in width = w } })
        .modifier(HorizontalDrag(onChanged: dragChanged, onEnded: dragEnded))
        .onChange(of: openId) { _, now in
            // Another card opened, or the list scrolled: closed, stage included (the next drag starts from rest).
            if now != id && offset != 0 && !exiting {
                zone = .closed
                animate(to: 0, spring: true)
            }
        }
        .accessibilityActions {
            if let end { Button(action: end.perform) { end.label } }
            if let start { Button(action: start.perform) { start.label } }
        }
    }

    // MARK: Underlay (the pill)

    /// The pill of `side` under the card: at the trailing edge for the swipe to the left, mirrored at the leading edge for the
    /// swipe to the right (it enters from that edge and stretches away from it, the icon following its far end).
    private func underlay(_ side: SwipeSide, onStart: Bool) -> some View {
        let r = reveal
        let mirror: CGFloat = onStart ? -1 : 1
        let arrival = CGFloat(SwipeArchiveLogic.arrival(reveal: r, actionsWidth: Float(actions)))
        let stretch = CGFloat(SwipeArchiveLogic.stretch(reveal: r, actionsWidth: Float(actions)))
        let iconShift = CGFloat(SwipeArchiveLogic.iconOffsetInPill(reveal: r, actionsWidth: Float(actions), width: Float(width)))
        return RoundedRectangle(cornerRadius: TomiRadius.medium)
            .fill(TomiColor.brandContainer)
            .overlay(alignment: onStart ? .leading : .trailing) {
                Capsule()
                    .fill(TomiColor.brand)
                    .frame(width: pill + stretch, height: pill)
                    .overlay {
                        side.icon
                            .font(.system(size: 20, weight: .medium))
                            .foregroundStyle(TomiColor.onBrand)
                            .offset(x: iconShift * mirror)
                    }
                    .scaleEffect(CGFloat(SwipeArchiveLogic.pillScale(Float(arrival))))
                    .opacity(arrival)
                    .offset(x: CGFloat(SwipeArchiveLogic.arrivalShiftDp) * (1 - arrival) * mirror)
                    .padding(onStart ? .leading : .trailing, (actions - pill) / 2)
                    .contentShape(Capsule())
                    .onTapGesture { if isOpen { commit(onStart: onStart) } }
                    .accessibilityHidden(true)
            }
            .frame(width: CGFloat(r))
    }

    // MARK: Gesture

    /// The finger moved `translation` points horizontally since the drag began (the gesture only begins horizontally).
    private func dragChanged(_ translation: CGFloat) {
        guard !exiting, width > 0 else { return }
        if dragStart == nil {
            dragStart = offset
            if openId != id { openId = nil }
        }
        // A side without an action has no anchor: the card stops at rest that way.
        offset = CGFloat(anchors.clamp(Float((dragStart ?? 0) + translation)))
        let next = SwipeArchiveLogic.nextZone(
            was: zone, reveal: reveal, width: Float(width),
            openPx: Float(actions), hysteresis: SwipeArchiveLogic.hysteresisDp
        )
        if next != zone {
            if SwipeArchiveLogic.vibratesWhenEntering(next) {
                UIImpactFeedbackGenerator(style: .heavy).impactOccurred()
            }
            zone = next
        }
    }

    /// The finger was lifted (or the system took the touch: `cancelled`, the card goes back).
    private func dragEnded(cancelled: Bool) {
        defer { dragStart = nil }
        guard dragStart != nil, !exiting, width > 0 else { return }
        if cancelled { return close() }
        let onStart = onStartSide
        let target = SwipeArchiveLogic.settleTarget(
            was: zone, reveal: reveal, width: Float(width),
            openPx: Float(actions), hysteresis: SwipeArchiveLogic.hysteresisDp
        )
        switch SwipeArchiveLogic.onSide(target, start: onStart) {
        case .out, .outStart: commit(onStart: onStart)
        case .open, .openStart:
            openId = id
            zone = .open
            let open = CGFloat(SwipeArchiveLogic.openOffset(actionsWidth: Float(actions), width: Float(width)))
            animate(to: onStart ? open : -open, spring: false)
        case .resting: close()
        }
    }

    private func close() {
        if openId == id { openId = nil }
        zone = .closed
        animate(to: 0, spring: true)
    }

    /// The card leaves by the side it was dragged to, then the action of that side runs once. If the card is still there a
    /// moment later (it stays in the search results, or the action failed), it comes back.
    private func commit(onStart: Bool) {
        guard !exiting, let side = onStart ? start : end else { return }
        exiting = true
        let out = onStart ? width : -width
        let duration = Double(SwipeArchiveLogic.stretchMs) / 1000
        if reduceMotion { offset = out } else { withAnimation(.easeOut(duration: duration)) { offset = out } }
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(reduceMotion ? 0 : SwipeArchiveLogic.stretchMs))
            side.perform()
            try? await Task.sleep(for: .milliseconds(Int(SwipeArchiveLogic.restoreDelayMs)))
            exiting = false
            zone = .closed
            animate(to: 0, spring: true)
        }
    }

    private func animate(to target: CGFloat, spring: Bool) {
        if reduceMotion {
            offset = target
        } else if spring {
            withAnimation(.interpolatingSpring(stiffness: Double(SwipeArchiveLogic.returnStiffness), damping: 2 * Double(SwipeArchiveLogic.returnDampingRatio) * Double(SwipeArchiveLogic.returnStiffness).squareRoot())) {
                offset = target
            }
        } else {
            withAnimation(.interpolatingSpring(stiffness: Double(SwipeArchiveLogic.returnStiffness), damping: 2 * Double(SwipeArchiveLogic.returnStiffness).squareRoot())) {
                offset = target
            }
        }
    }
}

/// A horizontal drag that never takes a vertical one from the list. From iOS 18 a SwiftUI `DragGesture` on a card
/// blocks the scroll of the `ScrollView` around it, so the drag is a UIKit pan that only begins when the finger moves
/// more sideways than up or down; on iOS 17 the SwiftUI drag cohabits with the scroll and stays.
private struct HorizontalDrag: ViewModifier {
    let onChanged: (CGFloat) -> Void
    let onEnded: (_ cancelled: Bool) -> Void
    @State private var horizontal: Bool?
    /// True while the SwiftUI drag runs; it resets by itself even when the scroll takes the touch (no `onEnded` then).
    @GestureState private var dragging = false

    func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content.gesture(HorizontalPan(onChanged: onChanged, onEnded: onEnded))
        } else {
            content.simultaneousGesture(
                DragGesture(minimumDistance: 12, coordinateSpace: .local)
                    .updating($dragging) { _, state, _ in state = true }
                    .onChanged { value in
                        if horizontal == nil {
                            horizontal = abs(value.translation.width) > abs(value.translation.height)
                        }
                        if horizontal == true { onChanged(value.translation.width) }
                    }
                    .onEnded { _ in
                        if horizontal == true { onEnded(false) }
                        horizontal = nil
                    }
            )
            .onChange(of: dragging) { _, now in
                // Cancelled without `onEnded`: the card goes back and the next drag starts afresh.
                if !now, horizontal != nil {
                    if horizontal == true { onEnded(true) }
                    horizontal = nil
                }
            }
        }
    }
}

@available(iOS 18.0, *)
private struct HorizontalPan: UIGestureRecognizerRepresentable {
    let onChanged: (CGFloat) -> Void
    let onEnded: (_ cancelled: Bool) -> Void

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.delegate = context.coordinator
        pan.maximumNumberOfTouches = 1
        return pan
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPanGestureRecognizer, context: Context) {
        switch recognizer.state {
        case .began, .changed: onChanged(recognizer.translation(in: recognizer.view).x)
        case .ended: onEnded(false)
        case .cancelled, .failed: onEnded(true)
        default: break
        }
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        /// Begins only when the movement is mostly horizontal; a vertical one is left to the scroll.
        func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            guard let pan = recognizer as? UIPanGestureRecognizer else { return false }
            let velocity = pan.velocity(in: pan.view)
            let translation = pan.translation(in: pan.view)
            let dx = abs(velocity.x) + abs(translation.x)
            let dy = abs(velocity.y) + abs(translation.y)
            return dx > dy * 1.2
        }
    }
}
