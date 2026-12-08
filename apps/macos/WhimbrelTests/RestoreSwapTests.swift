import XCTest
@testable import Whimbrel

/// A swap engine that remembers what it was asked and answers from a script. The real one is core's `backup::swap`, tested
/// there (every stop point) and in core/ffi/tests/backup_swap_ffi.rs on real libraries.
final class FakeSwapEngine: RestoreSwapEngine, @unchecked Sendable {
    private let lock = NSLock()
    private var _state: RestoreSwapState?
    private var _calls: [String] = []
    var resumeKeys: [Data?] = []
    var resumeResult: Result<RestoreSwapState?, BackupFailure>?
    var stageResult: Result<RestoreSwapState?, BackupFailure> = .success(nil)

    init(_ state: RestoreSwapState? = nil) { _state = state }
    var state: RestoreSwapState? { lock.lock(); defer { lock.unlock() }; return _state }
    var calls: [String] { lock.lock(); defer { lock.unlock() }; return _calls }
    func set(_ s: RestoreSwapState?) { lock.lock(); _state = s; lock.unlock() }

    func status(root: URL) -> RestoreSwapState? { state }
    func stage(root: URL, library: String, staged: String, kind: RestoreSwapState.Kind, now: Date, key: Data?) -> Result<RestoreSwapState?, BackupFailure> {
        lock.lock(); _calls.append("stage:\(kind.rawValue)"); lock.unlock()
        return stageResult
    }
    func resume(root: URL, now: Date, key: Data?) -> Result<RestoreSwapState?, BackupFailure> {
        lock.lock(); _calls.append("resume"); resumeKeys.append(key); lock.unlock()
        return resumeResult ?? .success(state)
    }
    func act(root: URL, now: Date, _ action: RestoreSwapAction) -> Result<RestoreSwapState?, BackupFailure> {
        lock.lock(); _calls.append(action.rawValue)
        switch action {
        case .keep: _state?.phase = .kept
        case .promoted: _state?.promoted = true
        case .goBack: _state?.phase = .goingBack
        case .clearReady: _state = nil
        }
        if var updated = _state {
            updated.restoredIsLive = [.active, .kept].contains(updated.phase) && updated.keyed && !updated.promoted
            _state = updated
        }
        let s = _state
        lock.unlock()
        return .success(s)
    }
}

extension RestoreSwapState {
    static func make(_ kind: Kind = .goBack, _ phase: Phase = .active, keyed: Bool = true, promoted: Bool = false) -> RestoreSwapState {
        RestoreSwapState(kind: kind, phase: phase, keyed: keyed, startedMs: 1_000, windowEndsMs: 2_000, promoted: promoted, failure: nil,
                         restoredIsLive: [.active, .kept].contains(phase) && keyed && !promoted)
    }
}

final class RestoreSwapTests: XCTestCase {
    private let root = URL(fileURLWithPath: "/tmp/never-used")
    private func keys() -> DbKeyStore { DbKeyStore(service: "restore-swap-tests.\(UUID().uuidString)") }

    func testDecodesCoresAnswerAndSaysWhenSyncIsPaused() {
        let json = #"{"ok":true,"state":{"kind":"go_back","phase":"active","keyed":true,"started_ms":5,"window_ends_ms":9,"promoted":false,"failure":null,"restored_is_live":true}}"#
        let state = RestoreSwapState.decode((try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any])
        XCTAssertEqual(state, RestoreSwapState(kind: .goBack, phase: .active, keyed: true, startedMs: 5, windowEndsMs: 9, promoted: false, failure: nil, restoredIsLive: true))
        XCTAssertTrue(state?.syncPaused ?? false)
        XCTAssertNil(RestoreSwapState.decode((try? JSONSerialization.jsonObject(with: Data(#"{"ok":true,"state":null}"#.utf8))) as? [String: Any]))
        // Paused only for a restore on a computer that had a library, from the switch until the person has chosen.
        XCTAssertFalse(RestoreSwapState.make(.newComputer, .active).syncPaused)
        XCTAssertFalse(RestoreSwapState.make(.goBack, .ready).syncPaused, "nothing is switched yet: the library in use syncs")
        for phase in [RestoreSwapState.Phase.moving, .active, .goingBack] { XCTAssertTrue(RestoreSwapState.make(.goBack, phase).syncPaused, "\(phase)") }
        for phase in [RestoreSwapState.Phase.kept, .wentBack, .failed] { XCTAssertFalse(RestoreSwapState.make(.goBack, phase).syncPaused, "\(phase)") }
    }

    func testTheLibraryOpensWithTheRestoreKeyWhileTheOldKeyStaysWhereItWas() throws {
        let store = keys()
        let old = try store.create()
        let restored = try store.restoredKey()
        XCTAssertNotEqual(old, restored)
        var state: RestoreSwapState? = nil
        let aware = RestoreAwareKeys(base: store, state: { state })
        XCTAssertEqual(aware.lookup(), .found(old), "no restore on record")
        state = .make(.goBack, .ready)
        XCTAssertEqual(aware.lookup(), .found(old), "not switched yet: the live library is the old one")
        state = .make(.goBack, .active)
        XCTAssertEqual(aware.lookup(), .found(restored))
        XCTAssertEqual(store.lookup(), .found(old), "db-key is never touched while the restore is open")
        state = .make(.goBack, .wentBack)
        XCTAssertEqual(aware.lookup(), .found(old), "going back opens the old library with its own key")
        state = .make(.goBack, .failed)
        XCTAssertEqual(aware.lookup(), .found(old))
        state = .make(.goBack, .kept, promoted: true)
        XCTAssertEqual(aware.lookup(), .found(old), "after promotion db-key is read like any other")
        state = .make(.goBack, .active, keyed: false)
        XCTAssertEqual(aware.lookup(), .found(old), "a plain restored library has no key to redirect to")
    }

    func testTheLaunchHandsTheRestoreKeyToAPendingSwitchAndLeavesItAloneWhenTheKeyIsMissing() throws {
        let store = keys()
        _ = try store.create()
        let engine = FakeSwapEngine(.make(.goBack, .ready))
        // The key is not there: nothing is switched (never a half-done swap with no way to check the new library).
        XCTAssertEqual(RestoreSwapLaunch.resume(root: root, engine: engine, keys: store)?.phase, .ready)
        XCTAssertTrue(engine.calls.isEmpty)
        let restored = try store.restoredKey()
        _ = RestoreSwapLaunch.resume(root: root, engine: engine, keys: store)
        XCTAssertEqual(engine.calls, ["resume"])
        XCTAssertEqual(engine.resumeKeys, [restored])
        // No restore on record: core is still called (it tidies old set-aside folders), with no key.
        let none = FakeSwapEngine(nil)
        XCTAssertNil(RestoreSwapLaunch.resume(root: root, engine: none, keys: store))
        XCTAssertEqual(none.resumeKeys.count, 1)
        XCTAssertNil(none.resumeKeys[0])
    }

    func testAKeptRestoreMakesItsKeyDbKeyAndKeepsTheOldKeyInAPreviousSlot() throws {
        let store = keys()
        let old = try store.create()
        let restored = try store.restoredKey()
        let engine = FakeSwapEngine(.make(.goBack, .active))
        RestoreSwapLaunch.promoteIfKept(root: root, engine: engine, keys: store)
        XCTAssertEqual(store.lookup(), .found(old), "not kept yet: nothing changes")
        engine.set(.make(.goBack, .kept))
        RestoreSwapLaunch.promoteIfKept(root: root, engine: engine, keys: store)
        XCTAssertEqual(store.lookup(), .found(restored))
        XCTAssertEqual(store.lookupPrevious(), [old], "the old key is kept")
        XCTAssertEqual(engine.state?.promoted, true)
        // Again after a crash between the two steps: nothing is lost or duplicated.
        engine.set(.make(.goBack, .kept))
        RestoreSwapLaunch.promoteIfKept(root: root, engine: engine, keys: store)
        XCTAssertEqual(store.lookup(), .found(restored))
        XCTAssertEqual(store.lookupPrevious(), [old])
    }

    func testAKeptRestoreOnAComputerWithNoDbKeyJustStoresTheRestoreKey() throws {
        let store = keys()
        let restored = try store.restoredKey()
        let engine = FakeSwapEngine(.make(.newComputer, .kept))
        RestoreSwapLaunch.promoteIfKept(root: root, engine: engine, keys: store)
        XCTAssertEqual(store.lookup(), .found(restored))
        XCTAssertTrue(store.lookupPrevious().isEmpty)
    }

    @MainActor
    func testGoBackRecordsTheFormerIdThenDropsTheOldSecret() async throws {
        let recorder = SyncAccountActionsTests.Recorder()
        let syncKeys = SyncAccountActionsTests.FakeKeys(recorder)
        let sync = SyncState(signIn: SyncAccountActionsTests.FakeSignIn(recorder), worker: SyncAccountActionsTests.FakeWorker(recorder), keys: syncKeys, defaults: UserDefaults(suiteName: "RestoreSwapTests-\(UUID().uuidString)")!)
        let old = try XCTUnwrap(CoreMemoryStore.generateSyncDeviceKeypair())
        syncKeys.previousDeviceSecretKey = old.secretKeyBase64
        var recorded: [String] = []
        // Not a go back, or not gone back yet: nothing is recorded and the secret stays.
        for state in [FakeSwapEngine(.make(.newComputer, .wentBack)), FakeSwapEngine(.make(.goBack, .active))] {
            await RestoreSwapAfterLaunch.finishGoBack(root: root, engine: state, syncState: sync) { recorded.append($0); return true }
        }
        XCTAssertTrue(recorded.isEmpty)
        XCTAssertNotNil(syncKeys.previousDeviceSecretKey)
        // The library could not take it: the secret stays for the next launch.
        let went = FakeSwapEngine(.make(.goBack, .wentBack))
        await RestoreSwapAfterLaunch.finishGoBack(root: root, engine: went, syncState: sync) { recorded.append($0); return false }
        XCTAssertEqual(recorded, [old.publicKeyBase64])
        XCTAssertNotNil(syncKeys.previousDeviceSecretKey)
        await RestoreSwapAfterLaunch.finishGoBack(root: root, engine: went, syncState: sync) { _ in true }
        XCTAssertNil(syncKeys.previousDeviceSecretKey, "only the public id stays in the library")
    }

    @MainActor
    func testANewComputerKeepsTheRestoredLibraryAndReleasesSyncOnlyAfterTheSwitch() async throws {
        let recorder = SyncAccountActionsTests.Recorder()
        let worker = SyncAccountActionsTests.FakeWorker(recorder)
        let syncKeys = SyncAccountActionsTests.FakeKeys(recorder)
        let sync = SyncState(signIn: SyncAccountActionsTests.FakeSignIn(recorder), worker: worker, keys: syncKeys, defaults: UserDefaults(suiteName: "RestoreSwapTests-\(UUID().uuidString)")!)
        _ = sync.ensureLocalDeviceIdentity()
        sync.beginRecoveryEnrol()
        try sync.saveRecoveredKey(RecoveredEnrollment(accountId: "a", tursoToken: "t", tursoDatabaseUrl: "u", groupKey: Data(repeating: 5, count: 32)))
        worker.authResults = [.approved(tursoToken: "t", tursoDatabaseUrl: "u", wrappedGroupKey: nil)]
        let store = keys()
        _ = try store.restoredKey()
        // Not switched yet (a restore waiting for its restart): the hold stays.
        let waiting = FakeSwapEngine(.make(.newComputer, .ready))
        await RestoreSwapAfterLaunch.finishNewComputer(root: root, engine: waiting, keys: store, syncState: sync)
        XCTAssertTrue(sync.recoveryRestoreHold)
        // A computer that had a library is not touched by this step.
        let goBack = FakeSwapEngine(.make(.goBack, .active))
        await RestoreSwapAfterLaunch.finishNewComputer(root: root, engine: goBack, keys: store, syncState: sync)
        XCTAssertTrue(sync.recoveryRestoreHold)
        XCTAssertTrue(goBack.calls.isEmpty)
        let switched = FakeSwapEngine(.make(.newComputer, .active))
        await RestoreSwapAfterLaunch.finishNewComputer(root: root, engine: switched, keys: store, syncState: sync)
        XCTAssertFalse(sync.recoveryRestoreHold)
        XCTAssertEqual(switched.calls, ["keep", "promoted"])
        guard case .ready = sync.status else { return XCTFail("\(sync.status)") }
    }

    @MainActor
    func testTheIndexingLineShowsOnlyForARestoredLibraryAndStopsWhenDone() async {
        var applies = true
        var progress: RestoreIndexingProgress? = RestoreIndexingProgress(done: 40, total: 100)
        let monitor = RestoreIndexingMonitor(applies: { applies }, read: { progress }, interval: .milliseconds(5))
        XCTAssertNil(monitor.line)
        let finished = await monitor.refresh()
        XCTAssertFalse(finished)
        XCTAssertEqual(monitor.line, "Keyword search works now. Search by meaning is still being built: 40 percent.")
        progress = RestoreIndexingProgress(done: 100, total: 100)
        let done = await monitor.refresh()
        XCTAssertTrue(done)
        XCTAssertNil(monitor.line)
        progress = RestoreIndexingProgress(done: 1, total: 100)
        applies = false
        let off = await monitor.refresh()
        XCTAssertTrue(off)
        XCTAssertNil(monitor.line, "a library that was not restored never shows the line")
        progress = nil
        applies = true
        let unreadable = await monitor.refresh()
        XCTAssertFalse(unreadable, "an unreadable answer is asked again")
    }

    @MainActor
    func testTheBannerFollowsTheMarker() {
        let engine = FakeSwapEngine(.make(.goBack, .active))
        var restarts = 0
        var clock = Date(timeIntervalSince1970: 1)
        let banner = RestoredLibraryBannerModel(engine: engine, root: root, keys: keys(), now: { clock }, restart: { restarts += 1 })
        XCTAssertEqual(banner.shown, .choose(until: Date(timeIntervalSince1970: 2)))
        XCTAssertEqual(
            RestoredLibraryCopy.banner(until: "31 Dec"),
            "Syncing is paused. Edits you make now stay on this computer and sync after you keep this library. Items you deleted before the restore stay deleted. Choose by 31 Dec or Whimbrel keeps this library.")
        XCTAssertEqual(RestoredLibraryCopy.keepConfirm, "Keep this library? You will not be able to go back to what you had.")
        banner.goBack()
        XCTAssertEqual(engine.calls, ["go_back"])
        XCTAssertEqual(banner.shown, .restartToGoBack)
        XCTAssertEqual(LibraryRestoreCopy.goBackReady, "Your earlier library is ready. Restart Whimbrel to switch back.")
        banner.restartNow()
        XCTAssertEqual(restarts, 1)
        // Keep: sync may start, nothing is deleted, the way back closes.
        let kept = FakeSwapEngine(.make(.goBack, .active))
        var forgotten = 0
        let b2 = RestoredLibraryBannerModel(engine: kept, root: root, keys: keys(), now: { clock }, forgetOldIdentity: { forgotten += 1 }, restart: {})
        b2.confirmingKeep = true
        b2.keep()
        XCTAssertFalse(b2.confirmingKeep)
        XCTAssertEqual(kept.calls.first, "keep")
        XCTAssertEqual(forgotten, 1, "the old identity is dropped once the way back is closed")
        XCTAssertEqual(b2.shown, .none)
        // Day 30: the restored library was kept for the person.
        clock = Date(timeIntervalSince1970: 5)
        kept.set(.make(.goBack, .kept, promoted: true))
        b2.refresh()
        XCTAssertEqual(b2.shown, .removed(on: Date(timeIntervalSince1970: 2)))
        b2.dismiss()
        XCTAssertEqual(forgotten, 2)
        XCTAssertNil(kept.state, "a promoted, kept record is cleared once read")
        // A new computer has no banner, and a failed switch is said once.
        XCTAssertEqual(RestoredLibraryBannerModel(engine: FakeSwapEngine(.make(.newComputer, .active)), root: root, keys: keys(), restart: {}).shown, .none)
        let failed = RestoredLibraryBannerModel(engine: FakeSwapEngine(.make(.goBack, .failed)), root: root, keys: keys(), restart: {})
        XCTAssertEqual(failed.shown, .failed)
    }

    func testTheFormerDeviceIdListGrowsOnceAndIsReadAsJSON() {
        XCTAssertEqual(FormerDeviceIds.adding("old", to: nil), "[\"old\"]")
        XCTAssertNil(FormerDeviceIds.adding("old", to: "[\"old\"]"))
        XCTAssertEqual(FormerDeviceIds.adding("two", to: "[\"old\"]"), "[\"old\",\"two\"]")
        XCTAssertEqual(FormerDeviceIds.adding("x", to: "not json"), "[\"x\"]")
    }
}
