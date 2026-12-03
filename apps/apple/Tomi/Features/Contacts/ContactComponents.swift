import SwiftUI
import TomiDesign
import TomiKit

// What the contact list, the contact page and (later) the requests share: the avatar, the level badge and the words of a status.
// Android: `Avatar` (ContactsScreen.kt), `LevelBadge.kt`.

extension VerificationLevel {
    /// The words of a verification level. Always spelled out: a link verified by a live call is never shown as one verified in person.
    var labelKey: String {
        switch self {
        case .inPerson: "contact_level_in_person"
        case .remote: "contact_level_remote"
        }
    }

    var symbol: String {
        switch self {
        case .inPerson: "checkmark.shield"
        case .remote: "phone"
        }
    }
}

extension ContactStatus {
    /// The second line of a row; nil when there is nothing to say.
    var captionKey: String? {
        switch self {
        case .suspended: "contacts_status_suspended"
        case .needsVerification: "contacts_status_needs_verification"
        case .newDevice: "contacts_status_new_device"
        case .inPerson: "contact_level_in_person"
        case .remote: "contact_level_remote"
        case .none: nil
        }
    }

    var captionColor: Color {
        switch self {
        case .suspended: TomiColor.error
        case .needsVerification, .newDevice: TomiColor.brand
        case .inPerson, .remote, .none: TomiColor.textMuted
        }
    }
}

/// The round initial of a contact. The name is read next to it: the initial adds nothing for VoiceOver.
struct ContactAvatar: View {
    let name: String
    var size: CGFloat = 40

    var body: some View {
        Text(verbatim: ContactListLogic.initialOf(name))
            .font(.system(size: size * 0.42, weight: .semibold))
            .foregroundStyle(TomiColor.brand)
            .frame(width: size, height: size)
            .background(TomiColor.brandContainer, in: Circle())
            .accessibilityHidden(true)
    }
}

/// How a link was verified: "Verified in person" or "Verified remotely" (a live call). Text and icon together, never the icon alone, and
/// the same two labels on every screen that shows a level.
struct LevelBadge: View {
    let level: VerificationLevel

    var body: some View {
        HStack(spacing: TomiSpace.s2) {
            Image(systemName: level.symbol)
                .font(.system(size: 14))
                .accessibilityHidden(true)
            Text(L10n.text(level.labelKey)).tomiText(.label)
        }
        .foregroundStyle(TomiColor.text)
        .padding(.horizontal, TomiSpace.s3)
        .padding(.vertical, TomiSpace.s2)
        .background(TomiColor.surfaceAlt, in: RoundedRectangle(cornerRadius: TomiRadius.small))
        .accessibilityElement(children: .combine)
    }
}
