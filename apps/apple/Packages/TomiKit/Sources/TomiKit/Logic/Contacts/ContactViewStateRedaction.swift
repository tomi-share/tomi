import Foundation

// What the contact screens hold in memory is content too (AGENTS.md, golden rule 3): the names of the contacts, the words typed in the
// search, a letter of a name. As for the model (`Contacts.swift`), the description of every type that holds one is redacted
// (`description`, `debugDescription` and `customMirror`), so that `print`, string interpolation, `String(reflecting:)` and `dump` stay
// clean. Only counts and states are printed.

private func redactedMirror(_ subject: Any) -> Mirror {
    Mirror(subject, children: [], displayStyle: .struct)
}

extension ContactSection: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "ContactSection(contacts=\(contacts.count), <redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactListEntry: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        switch self {
        case .letter: "ContactListEntry.letter(<redacted>)"
        case .recentHeader: "ContactListEntry.recentHeader"
        case let .row(_, inRecents): "ContactListEntry.row(inRecents=\(inRecents), <redacted>)"
        }
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactListModel: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "ContactListModel(counts=\(counts), recents=\(recents.count), sections=\(sections.count), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactsUiState: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// The search typed is not printed, only whether there is one.
    public var description: String {
        "ContactsUiState(loaded=\(loaded), filter=\(filter), searching=\(!query.isEmpty), pendingRequests=\(pendingRequests), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactSheetState: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "ContactSheetState(loaded=\(loaded), hasContact=\(contact != nil), offers=\(offers.count), busy=\(busy), gone=\(gone), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactsViewModel: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public nonisolated var description: String { "ContactsViewModel(<redacted>)" }
    public nonisolated var debugDescription: String { description }
    public nonisolated var customMirror: Mirror { Mirror(self, children: [], displayStyle: .class) }
}

extension ContactSheetViewModel: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public nonisolated var description: String { "ContactSheetViewModel(<redacted>)" }
    public nonisolated var debugDescription: String { description }
    public nonisolated var customMirror: Mirror { Mirror(self, children: [], displayStyle: .class) }
}
