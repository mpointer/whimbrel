import Foundation

/// The words of Start fresh on the restored-library banner (backups phase 3, c6). The confirm is the wording Mike asked for
/// on 2026-12-13 after the merge decision (other computers keep their libraries); it still needs his approval before release.
enum StartFreshCopy {
    static let button = String(localized: "Start fresh with this library")
    static let confirm = String(localized: "Start fresh with this library? Your sync copy is replaced by this library. Your other computers are signed out and keep their own libraries. When you sign them in again they download this library and send up anything it is missing. Your backups stay as they are.")
    static let confirmButton = String(localized: "Start fresh")
    static let working = String(localized: "Starting fresh…")
    static let notAvailable = String(localized: "Start fresh is only offered for 30 days after you restore on this computer.")
    static let busy = String(localized: "Another computer is starting fresh right now. Try again in a few minutes.")
    static let nothingChanged = String(localized: "Whimbrel could not start fresh. Nothing was changed. Try again.")
    static let unfinished = String(localized: "Your sync copy was replaced, but this computer could not finish getting ready to send its library. Try again.")

    static func message(for outcome: StartFreshOutcome) -> String? {
        switch outcome {
        case .done: nil
        case let .serverRefused(code):
            switch code {
            case "start_fresh_not_available": notAvailable
            case "reset_in_progress", "busy": busy
            default: nothingChanged
            }
        case .libraryNotReady: unfinished
        }
    }
}

enum StartFreshOutcome: Equatable {
    case done
    /// The server said no or could not be reached: nothing changed anywhere.
    case serverRefused(code: String)
    /// The server switched to the new database but this computer could not queue its library. A retry with the same
    /// request id gets the same database back and tries again.
    case libraryNotReady
}

/// What Start fresh does, in order. Each step is a closure so a test can script it; the app fills them from the sync state,
/// the store and the server call.
struct StartFreshSteps {
    /// One id per attempt, kept until the attempt succeeds, so a retry after a lost reply gets the same database back.
    var requestId: () -> String
    var clearRequestId: () -> Void
    var server: (String) async -> Result<FreshDatabase, BackupFailure>
    /// Resets the push cursor and queues every row this computer made (core `begin_start_fresh_repush` then `republish_own_rows`).
    var prepareLibrary: () async -> Bool
    /// Sync goes on against the new database; the group key is kept.
    var adopt: (FreshDatabase) async -> Void
    /// The same as "Keep this library": sync may start and the way back closes.
    var keep: () -> Void
}

/// The order matters: the server first (nothing changes here if it refuses), then this library is made ready to send, then sync
/// is pointed at the new database, and only then does the restored library become the kept one, because that is what lets sync
/// rounds run.
func runStartFresh(_ steps: StartFreshSteps) async -> StartFreshOutcome {
    let id = steps.requestId()
    switch await steps.server(id) {
    case let .failure(failure):
        // Another attempt took over this request id: it can never succeed, so the next try makes a new one.
        if failure.code == "start_fresh_superseded" || failure.code == "invalid_request_id" { steps.clearRequestId() }
        return .serverRefused(code: failure.code)
    case let .success(database):
        guard await steps.prepareLibrary() else { return .libraryNotReady }
        await steps.adopt(database)
        steps.keep()
        steps.clearRequestId()
        return .done
    }
}
