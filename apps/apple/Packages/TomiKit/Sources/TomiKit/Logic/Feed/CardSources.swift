import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/feed/CardSourceLogic.kt: where the header of a card says an item comes from,
// and the provenance block of the detail screen.

/// Where the header of a card says an item comes from.
public enum CardSource: Equatable, Sendable {
    /// An item the person accepted from a contact: "From Léa". The name is the one this person gave the contact when they accepted.
    case contact(petname: String)
    /// An item this device sent.
    case thisDevice
    /// An item another device of the person sent.
    case device(name: String)
}

extension CardSource: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// The name of a contact is content: only the shape is printed.
    public var description: String {
        switch self {
        case .contact: "CardSource.contact(<redacted>)"
        case .thisDevice: "CardSource.thisDevice"
        case .device: "CardSource.device(<redacted>)"
        }
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [], displayStyle: .enum) }
}

public enum CardSources {
    /// The contact comes first: an accepted item is made by the accepting device (so, on that device, it reads as sent from "this phone"),
    /// and its device says nothing about where it came from. The core gives no provenance for a hidden item or an unreadable one.
    public static func of(_ item: TomiItem, outgoing: Bool) -> CardSource {
        if let provenance = provenance(item) { return .contact(petname: provenance.petname) }
        return outgoing ? .thisDevice : .device(name: item.sourceDevice.name)
    }

    /// The provenance the detail screen shows (level and date of acceptance), or nil for any other item. Never for a hidden item.
    public static func provenance(_ item: TomiItem) -> Provenance? {
        item.secret ? nil : item.provenance
    }
}
