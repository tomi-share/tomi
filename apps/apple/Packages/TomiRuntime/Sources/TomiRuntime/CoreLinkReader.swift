import Foundation
import TomiCore
import TomiKit

/// `TomiKit.LinkReading` over the Rust core: the single reading of pairing links, creation links and installation tokens
/// that the three platforms share (`parse_pair_link`, `parse_setup_link`, `is_install_token_shape` of
/// `crates/core/src/ffi.rs`). Pure functions of the core: no network, nothing stored, no state.
///
/// The methods are named differently from the free functions of the core (`readPairLink` / `parsePairLink`...) so that a
/// call inside this type never resolves to the method itself.
public struct CoreLinkReader: LinkReading {
    public init() {}

    public func readPairLink(_ text: String) -> ParsedPairLink? {
        parsePairLink(text: text).map { ParsedPairLink(relayUrl: $0.relayUrl, code: $0.code) }
    }

    public func readSetupLink(_ text: String) -> ParsedSetupLink? {
        parseSetupLink(text: text).map { ParsedSetupLink(relayUrl: $0.relayUrl, token: $0.token) }
    }

    public func hasTokenShape(_ text: String) -> Bool {
        isInstallTokenShape(text: text)
    }

    /// The reading the join itself uses (`check_pairing_code_input`): pure, and the answer does not echo the text.
    public func checkCode(_ text: String) -> PairingCodeCheck {
        switch checkPairingCodeInput(text: text) {
        case .valid: .valid
        case .empty: .empty
        case .incomplete: .incomplete
        case .invalidChannel: .invalidChannel
        case .unknownFirstWord: .unknownFirstWord
        case .unknownSecondWord: .unknownSecondWord
        case .invalidFormat: .invalidFormat
        }
    }

    public func wordsFitting(_ prefix: String, limit: Int) -> [String] {
        suggestPairingWords(prefix: prefix, limit: UInt32(clamping: max(limit, 0)))
    }
}
