import SwiftUI
import TomiDesign
import TomiKit
#if canImport(UIKit)
import UIKit
#else
import AppKit
#endif

/// What the diagnostic report screen shows.
enum DiagnosticReportState: Equatable {
    case loading
    /// A text with no content, title, file or device name, key or identifier (the core builds it from counts, sizes and fixed codes).
    case ready(String)
    case failed

    /// Builds the report once. A report the core cannot build, or an empty one, is `failed`: never thrown to the screen.
    @MainActor
    static func load(from core: any TomiCore) async -> DiagnosticReportState {
        guard let text = try? await core.diagnosticReport(), !text.isBlank else { return .failed }
        return .ready(text)
    }
}

/// "Diagnostic report" (Android `DiagnosticReportScreen`): what the core says about this device, in clear, with Copy and Share (the
/// system share sheet; on the Mac its sharing menu). It is safe to hand over: it holds no content, title, file or device name, key or
/// identifier, and the screen says so. Nothing of it is kept: it is built again each time the screen opens.
struct DiagnosticReportScreen: View {
    let core: any TomiCore
    let feedback: FeedbackCenter
    @State private var state = DiagnosticReportState.loading

    var body: some View {
        ZStack(alignment: .bottom) {
            TomiColor.bg.ignoresSafeArea()
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: TomiSpace.s4) {
                        Text("diagnostic_intro").tomiText(.body).foregroundStyle(TomiColor.textMuted)
                        switch state {
                        case .loading:
                            TomiLinearProgress()
                        case .failed:
                            Text("diagnostic_failed").tomiText(.body).foregroundStyle(TomiColor.error)
                        case let .ready(text):
                            Text(verbatim: text)
                                .tomiText(.mono)
                                .foregroundStyle(TomiColor.text)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(TomiSpace.s3)
                                .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
                        }
                    }
                    .padding(TomiSpace.screen)
                    .frame(maxWidth: TomiLayout.readableWidth, alignment: .leading)
                    .frame(maxWidth: .infinity)
                }
                if case let .ready(text) = state {
                    BottomActions {
                        Button(L10n.text("action_copy")) { copy(text) }
                            .buttonStyle(.tomiPrimary)
                        ShareLink(item: text, subject: Text("diagnostic_title")) {
                            Text("action_share")
                        }
                        .buttonStyle(.tomiSecondary)
                    }
                }
            }
            FeedbackHost(center: feedback, bottomPadding: TomiSpace.s4)
        }
        .navigationTitle(Text("diagnostic_title"))
        .inlineNavigationTitle()
        .task { state = await DiagnosticReportState.load(from: core) }
    }

    /// A plain copy: the report is not a secret (no flag, no expiry).
    private func copy(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #else
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
        feedback.show(L10n.text("diagnostic_copied"))
    }
}
