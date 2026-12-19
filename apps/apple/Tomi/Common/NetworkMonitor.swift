import Network
import Observation

/// Whether the device has a usable network. Only labels things ("Hors ligne · en attente",
/// "En attente de réseau"); it never blocks a send (the core retries by itself).
///
/// It also says whether the connection is metered (`isMetered`): the system calls it expensive (cellular, a personal
/// hotspot) or constrained (Low Data Mode). The core is told through `onMeteredChange` (the history transfer waits there,
/// see `docs/FEATURES.md`).
@MainActor
@Observable
final class NetworkMonitor {
    private(set) var isOnline = true
    /// Expensive or constrained: a connection the person may not want a bulk transfer on.
    private(set) var isMetered = false
    /// Called on the main actor each time `isMetered` changes (not for the first reading when it is false).
    @ObservationIgnored var onMeteredChange: ((Bool) -> Void)?
    private let monitor = NWPathMonitor()

    /// What a path says about the cost of the connection. One rule, for the monitor and its test.
    nonisolated static func isMetered(expensive: Bool, constrained: Bool) -> Bool {
        expensive || constrained
    }

    init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let online = path.status == .satisfied
            let metered = Self.isMetered(expensive: path.isExpensive, constrained: path.isConstrained)
            Task { @MainActor in
                guard let self else { return }
                self.isOnline = online
                if metered != self.isMetered {
                    self.isMetered = metered
                    self.onMeteredChange?(metered)
                }
            }
        }
        monitor.start(queue: DispatchQueue(label: "eu.shaffe.tomi.network"))
    }

    deinit {
        monitor.cancel()
    }
}
