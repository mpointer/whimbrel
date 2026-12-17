import XCTest
@testable import Whimbrel

/// The order of Start fresh, with every step scripted. The server call, the library and the sync state are tested where they
/// live (server/test/startFresh.realsql.test.ts, core/memory start_fresh tests, core/ffi/tests/backup_hosted_ffi.rs).
final class StartFreshFlowTests: XCTestCase {
    private final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [String] = []
        func add(_ s: String) { lock.lock(); items.append(s); lock.unlock() }
        var all: [String] { lock.lock(); defer { lock.unlock() }; return items }
    }

    private func steps(_ log: Log, server: Result<FreshDatabase, BackupFailure>, prepared: Bool = true) -> StartFreshSteps {
        StartFreshSteps(
            requestId: { log.add("id"); return "req-1" },
            clearRequestId: { log.add("clear") },
            server: { id in log.add("server:\(id)"); return server },
            prepareLibrary: { log.add("prepare"); return prepared },
            adopt: { db in log.add("adopt:\(db.tursoDatabaseUrl)") },
            keep: { log.add("keep") })
    }

    private let fresh = FreshDatabase(tursoToken: "t", tursoDatabaseUrl: "libsql://new")

    func testRunsTheStepsInOrderAndClearsTheRequestId() async {
        let log = Log()
        let outcome = await runStartFresh(steps(log, server: .success(fresh)))
        XCTAssertEqual(outcome, .done)
        XCTAssertEqual(log.all, ["id", "server:req-1", "prepare", "adopt:libsql://new", "keep", "clear"])
    }

    func testAServerRefusalChangesNothingHere() async {
        let log = Log()
        let outcome = await runStartFresh(steps(log, server: .failure(BackupFailure(code: "start_fresh_not_available", message: ""))))
        XCTAssertEqual(outcome, .serverRefused(code: "start_fresh_not_available"))
        XCTAssertEqual(log.all, ["id", "server:req-1"], "no library change, no sync change, no keep")
        XCTAssertEqual(StartFreshCopy.message(for: outcome), StartFreshCopy.notAvailable)
    }

    func testASupersededRequestIdIsDroppedSoTheRetryGetsANewOne() async {
        let log = Log()
        let outcome = await runStartFresh(steps(log, server: .failure(BackupFailure(code: "start_fresh_superseded", message: ""))))
        XCTAssertEqual(outcome, .serverRefused(code: "start_fresh_superseded"))
        XCTAssertEqual(log.all, ["id", "server:req-1", "clear"])
    }

    func testALibraryThatCannotBePreparedKeepsTheRequestIdForARetry() async {
        let log = Log()
        let outcome = await runStartFresh(steps(log, server: .success(fresh), prepared: false))
        XCTAssertEqual(outcome, .libraryNotReady)
        XCTAssertEqual(log.all, ["id", "server:req-1", "prepare"], "sync is not pointed at the new database and nothing is kept")
        XCTAssertEqual(StartFreshCopy.message(for: outcome), StartFreshCopy.unfinished)
    }

    func testDoneHasNoMessage() {
        XCTAssertNil(StartFreshCopy.message(for: .done))
    }

    func testTheRedactedDatabaseNeverPrintsItsToken() {
        XCTAssertFalse("\(fresh)".contains("t\""), "redacted")
        XCTAssertEqual("\(fresh)", "FreshDatabase(<redacted>)")
    }
}
