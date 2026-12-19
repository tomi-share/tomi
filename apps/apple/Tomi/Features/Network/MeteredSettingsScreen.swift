import SwiftUI
import TomiDesign
import TomiKit

/// "Metered networks" (Android `MeteredSettingsScreen`): one setting of this device. On a connection the system calls expensive
/// (cellular, a personal hotspot) or constrained (Low Data Mode), moving the history to a new device waits instead of using the data
/// plan. The core keeps the value (`defer_transfers_on_metered`); the screen only shows it.
struct MeteredSettingsScreen: View {
    let core: any TomiCore
    @State private var deferred = false
    /// The value is read: the switch is not shown before, so that it never jumps.
    @State private var loaded = false

    var body: some View {
        ZStack {
            TomiColor.bg.ignoresSafeArea()
            List {
                Section {
                    Toggle(isOn: Binding(get: { deferred }, set: change)) {
                        Text("metered_defer_switch").tomiText(.body).foregroundStyle(TomiColor.text)
                    }
                    .disabled(!loaded)
                    .listRowBackground(TomiColor.surface)
                } footer: {
                    Text("metered_defer_desc").tomiText(.caption).foregroundStyle(TomiColor.textMuted)
                }
            }
            .scrollContentBackground(.hidden)
            .frame(maxWidth: TomiLayout.readableWidth)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle(Text("metered_title"))
        .inlineNavigationTitle()
        .task {
            deferred = await core.deferTransfersOnMetered()
            loaded = true
        }
    }

    /// Optimistic: the switch moves at once, and goes back if the core refuses.
    private func change(_ wanted: Bool) {
        let previous = deferred
        deferred = wanted
        Task {
            do {
                try await core.setDeferTransfersOnMetered(wanted)
            } catch {
                deferred = previous
            }
        }
    }
}
