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
        "ContactSheetState(loaded=\(loaded), hasContact=\(contact != nil), offers=\(offers.count), busy=\(busy), gone=\(gone), canSend=\(canSend), <redacted>)"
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

// "Add a contact": the codes, the safety code and the names live in these states. Only the shape is printed.

extension AddContactVerify: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "AddContactVerify(mode=\(mode), level=\(level), reverify=\(reverify), fullCodeRequired=\(fullCodeRequired), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension AddContactState: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        switch self {
        case let .chooseMode(selected, checking): "AddContactState.chooseMode(selected=\(selected), checking=\(checking))"
        case let .presentedName(mode, invalid, saving, failure):
            "AddContactState.presentedName(mode=\(mode), invalid=\(invalid), saving=\(saving), failure=\(failure.map { "\($0)" } ?? "none"))"
        case let .liveCall(mode): "AddContactState.liveCall(mode=\(mode))"
        case let .chooseRole(mode): "AddContactState.chooseRole(mode=\(mode))"
        case let .enterCode(mode, invalid, joining): "AddContactState.enterCode(mode=\(mode), invalid=\(invalid), joining=\(joining))"
        case let .starting(mode): "AddContactState.starting(mode=\(mode))"
        case let .showCode(mode, _, qr, _): "AddContactState.showCode(mode=\(mode), hasQr=\(qr != nil), <redacted>)"
        case let .connecting(mode): "AddContactState.connecting(mode=\(mode))"
        case let .verify(verify): "AddContactState.verify(\(verify))"
        case let .confirming(mode): "AddContactState.confirming(mode=\(mode))"
        case let .done(_, reverified): "AddContactState.done(reverified=\(reverified), <redacted>)"
        case let .failed(reason, otherPerson): "AddContactState.failed(reason=\(reason), otherPerson=\(otherPerson))"
        }
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [], displayStyle: .enum) }
}

extension ContactExchangeFlow: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public nonisolated var description: String { "ContactExchangeFlow(<redacted>)" }
    public nonisolated var debugDescription: String { description }
    public nonisolated var customMirror: Mirror { Mirror(self, children: [], displayStyle: .class) }
}

// The Requests screen: the name of a sender and the names of the files live in these states. Only the shape is printed.

extension RequestCardState: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "RequestCardState(expanded=\(expanded), keep=\(keep), working=\(working), contactSuspended=\(contactSuspended), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension RequestsUiState: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "RequestsUiState(loaded=\(loaded), open=\(open.count), answered=\(answered.count), pendingCount=\(pendingCount), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension RequestsViewModel: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public nonisolated var description: String { "RequestsViewModel(<redacted>)" }
    public nonisolated var debugDescription: String { description }
    public nonisolated var customMirror: Mirror { Mirror(self, children: [], displayStyle: .class) }
}
