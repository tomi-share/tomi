import SwiftUI
import TomiDesign

/// Under the header of the feed while a history transfer waits for a network that is not metered (`CoreState.transfersWaitingForUnmetered`):
/// what it waits for, and a button to go on with this connection anyway (Android `MeteredTransferBanner`). Nothing of the history is named.
struct MeteredTransferBanner: View {
    let onContinue: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: TomiSpace.s1) {
            Text("metered_title")
                .tomiText(.label)
                .foregroundStyle(TomiColor.text)
            Text("metered_waiting")
                .tomiText(.caption)
                .foregroundStyle(TomiColor.textMuted)
                .fixedSize(horizontal: false, vertical: true)
            Button(L10n.text("metered_continue"), action: onContinue)
                .buttonStyle(.tomiText)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, TomiSpace.s4)
        .padding(.vertical, TomiSpace.s3)
        .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
        .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.border, lineWidth: TomiBorder.width))
    }
}
