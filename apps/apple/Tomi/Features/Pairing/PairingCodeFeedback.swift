import SwiftUI
import TomiDesign
import TomiKit

/// Under the field where a pairing code is typed: what the core says about it (one calm line, read by VoiceOver when it changes) and
/// the words of the list that fit the letters being typed, one tap to take one (`PairingCodeHelp`; Android `PairingCodeFeedback`).
/// Help only: the field and the button keep their own rules. `skipLinks`: a link in the text is read elsewhere (the contact exchange
/// also takes contact links), so it is not judged here.
struct PairingCodeFeedback: View {
    @Binding var code: String
    var skipLinks = false
    var disabled = false

    var body: some View {
        let check = PairingCodeHelp.check(code, skipLinks: skipLinks)
        let words = PairingCodeHelp.suggestions(code)
        if let key = PairingCodeHelp.messageKey(check) {
            Text(LocalizedStringKey(key))
                .tomiText(.caption)
                .foregroundStyle(PairingCodeHelp.isGood(check) ? TomiColor.textMuted : TomiColor.error)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.updatesFrequently)
        }
        if !words.isEmpty {
            VStack(alignment: .leading, spacing: TomiSpace.s1) {
                Text("pair_suggestions_label").tomiText(.caption).foregroundStyle(TomiColor.textMuted)
                FlowLayout(spacing: TomiSpace.s2) {
                    ForEach(words, id: \.self) { word in
                        Button { code = PairingCodeHelp.complete(code, with: word) } label: {
                            Text(verbatim: word)
                                .tomiText(.mono)
                                .padding(.horizontal, TomiSpace.s3)
                                .frame(minHeight: 32)
                                .foregroundStyle(TomiColor.text)
                                .background(TomiColor.surface, in: Capsule())
                                .overlay(Capsule().strokeBorder(TomiColor.borderStrong, lineWidth: TomiBorder.width))
                        }
                        .buttonStyle(.plain)
                        .disabled(disabled)
                    }
                }
            }
        }
    }
}
