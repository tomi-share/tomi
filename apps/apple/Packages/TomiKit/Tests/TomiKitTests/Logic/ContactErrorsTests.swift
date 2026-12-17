import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/core/ContactErrorsTest.kt: what the core throws for a contacts call, as the UI
// understands it (the codes are `ContactError::code` of the core).
final class ContactErrorsTests: XCTestCase {
    private func failure(_ code: String) -> ContactFailure {
        ContactErrors.failure(of: TomiCoreError(.crypto(code: code)))
    }

    private func relay(_ status: Int, _ code: String) -> TomiCoreError {
        TomiCoreError(.relay(status: status, code: code))
    }

    private let expected: [String: ContactFailure] = [
        "contacts_unavailable": .unavailable,
        "presented_name_required": .presentedNameRequired,
        "exchange_busy": .exchangeBusy,
        "pairing_expired": .expired,
        "pairing_taken": .taken,
        "pairing_cancelled": .cancelled,
        "pairing_failed": .wrongCode,
        "pairing_unsupported": .updateRequired,
        "self_link": .selfLink,
        "device_set_too_large": .tooManyDevices,
        "too_many_recipient_devices": .tooManyDevices,
        "contact_blocked": .contactBlocked,
        "full_code_required": .fullCodeRequired,
        "not_accepted": .notAccepted,
        "contact_suspended": .suspended,
        "no_confirmed_recipient": .noConfirmedRecipient,
        "recipient_not_capable": .recipientNotCapable,
        "offer_too_large": .tooLarge,
        "offer_limit": .offerLimit,
        "inbox_full": .inboxFull,
        "secret_not_allowed": .hiddenNotAllowed,
        "hidden_not_supported": .hiddenNotSupported,
        "offer_files_only": .filesOnly,
        "offer_claimed": .claimed,
        "offer_closed": .closed,
        "offer_not_finished": .notFinished,
        "offer_expired": .offerExpired,
        "offer_not_found": .offerNotFound,
        "offer_file_invalid": .fileInvalid,
        "contact_not_found": .contactNotFound,
        "upload_expired": .sendInterrupted,
        "staging_lost": .sendInterrupted,
    ]

    func testEveryCodeOfTheCoreHasItsFailure() {
        for (code, reason) in expected {
            XCTAssertEqual(failure(code), reason, code)
        }
    }

    func testACodeTheAppDoesNotKnowIsUnexpected() {
        // The refusals of the core about a received offer (a hostile sender's) are never a message of their own, nor an unknown future code.
        for code in ["offer_malformed", "offer_signature_invalid", "relay_not_configured", "something_new", ""] {
            XCTAssertEqual(failure(code), .unexpected, code)
        }
    }

    func testNotAcceptedIsTheSingleAnswerForARefusalAndForAnOfferThatEnded() {
        // One code of the core, one failure of the app, and no other code leads to it: the sender never learns which it was.
        XCTAssertEqual(failure("not_accepted"), .notAccepted)
        XCTAssertEqual(expected.filter { $0.value == .notAccepted }.map(\.key), ["not_accepted"])
        XCTAssertEqual(ContactFailure.allCases.filter { String(describing: $0).lowercased().contains("notaccepted") }.count, 1)
    }

    func testEveryFailureOfTheAppIsReachableFromTheCoreOrFromAnotherKindOfError() {
        // A failure nobody can produce would be a message nobody reads: the ones that are not a code of the core come from elsewhere.
        let fromCodes = Set(expected.values)
        let elsewhere: Set<ContactFailure> = [.network, .channelLimit, .deviceBlocked, .invalidCode, .unexpected, .updateRequired]
        XCTAssertEqual(Set(ContactFailure.allCases).subtracting(fromCodes).subtracting(elsewhere), [])
    }

    func testTheNetworkAndTheTemporaryRefusalsOfTheRelayAreNetwork() {
        XCTAssertEqual(ContactErrors.failure(of: TomiCoreError(.network, reason: "down")), .network)
        XCTAssertEqual(ContactErrors.failure(of: relay(429, "rate_limited")), .network)
        XCTAssertEqual(ContactErrors.failure(of: relay(500, "internal")), .network)
        XCTAssertEqual(ContactErrors.failure(of: relay(503, "unavailable")), .network)
    }

    func testTheRefusalsOfTheRelayThatHaveAMessage() {
        XCTAssertEqual(ContactErrors.failure(of: relay(409, "channel_limit")), .channelLimit)
        XCTAssertEqual(ContactErrors.failure(of: relay(426, "update_required")), .updateRequired)
        XCTAssertEqual(ContactErrors.failure(of: relay(400, "format_unsupported")), .updateRequired)
        XCTAssertEqual(ContactErrors.failure(of: relay(403, "forbidden")), .unexpected)
        // The codes of the pairing that mean nothing for a contact are not mapped to a message of the pairing.
        XCTAssertEqual(ContactErrors.failure(of: relay(409, "too_many_devices")), .unexpected)
    }

    func testABlockedDeviceIsBlockedUnlessTheRelayWantsAnUpdate() {
        XCTAssertEqual(ContactErrors.failure(of: TomiCoreError(.blocked, reason: "Revoked")), .deviceBlocked)
        XCTAssertEqual(ContactErrors.failure(of: TomiCoreError(.blocked, reason: "NotFound")), .deviceBlocked)
        XCTAssertEqual(ContactErrors.failure(of: TomiCoreError(.blocked, reason: "UpdateRequired { .. }")), .updateRequired)
    }

    func testAnInvalidInputIsWhatTheCallSaysItIs() {
        let error = TomiCoreError(.invalidInput, reason: "no")
        XCTAssertEqual(ContactErrors.failure(of: error), .unexpected)
        XCTAssertEqual(ContactErrors.failure(of: error, invalidInput: .invalidCode), .invalidCode)
    }

    func testStorageAndInternalFailuresAreUnexpected() {
        XCTAssertEqual(ContactErrors.failure(of: TomiCoreError(.storage, reason: "disk")), .unexpected)
        XCTAssertEqual(ContactErrors.failure(of: TomiCoreError(.internal, reason: "panic")), .unexpected)
    }

    func testTheTransientErrorsAreTheOnesOfThePairing() {
        XCTAssertTrue(ContactErrors.isTransient(TomiCoreError(.network)))
        XCTAssertTrue(ContactErrors.isTransient(relay(503, "x")))
        XCTAssertFalse(ContactErrors.isTransient(TomiCoreError(.crypto(code: "not_accepted"))))
        XCTAssertFalse(ContactErrors.isTransient(TomiCoreError(.invalidInput)))
    }

    func testTheFailureNeverCarriesTheCodeOfTheCore() {
        let printed = String(describing: failure("contact_not_found"))
        XCTAssertEqual(printed, "contactNotFound")
        XCTAssertFalse(printed.contains("contact_not_found"))
    }
}
