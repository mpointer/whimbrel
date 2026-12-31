import XCTest
@testable import Whimbrel

/// A library begun again under this computer's key gets a new one, and the old one is handed over before anything syncs
/// (#1510). Fakes only: no network, no Keychain.
@MainActor
final class LibraryIdentitySyncTests: XCTestCase {
    typealias T = SyncAccountActionsTests

    /// The account's device list, moved the way the Worker's routes move it.
    final class Account: SyncWorker {
        var devices: [SyncDeviceRecord] = []
        var replaces: [String: String] = [:]
        var calls: [String] = []
        var deleted = false
        /// The named call throws once.
        var failOnce: String?
        var workerURL: String { "" }

        func add(_ id: String, key: String, status: String) {
            devices.append(SyncDeviceRecord(id: id, accountId: "acct", publicKey: key, name: "Studio Mac", platform: "mac", status: status, enrolledAtUnixMs: 0, revokedAtUnixMs: nil))
        }
        func status(of key: String) -> String? { devices.first { $0.publicKey == key }?.status }
        private func set(_ id: String, _ status: String) {
            devices = devices.map { d in
                d.id != id ? d : SyncDeviceRecord(id: d.id, accountId: d.accountId, publicKey: d.publicKey, name: d.name, platform: d.platform, status: status, enrolledAtUnixMs: 0, revokedAtUnixMs: nil)
            }
        }
        private func step(_ name: String) throws {
            calls.append(name)
            if failOnce == name {
                failOnce = nil
                throw SyncAPIError.networkError(URLError(.notConnectedToInternet))
            }
        }
        func authenticateGoogle(idToken: String, devicePublicKey: String) async throws -> GoogleAuthResult {
            try step("auth")
            if deleted { throw SyncAPIError.httpError(status: 403, body: #"{"error":"account_deleted"}"#) }
            if status(of: devicePublicKey) == nil { add("new-row", key: devicePublicKey, status: "pending") }
            switch status(of: devicePublicKey) {
            case "approved": return .approved(tursoToken: "t", tursoDatabaseUrl: "libsql://x", wrappedGroupKey: nil)
            case "revoked": throw SyncAPIError.httpError(status: 403, body: #"{"error":"device revoked"}"#)
            default: return .pending
            }
        }
        func listDevices(idToken: String, devicePublicKey: String) async throws -> [SyncDeviceRecord] {
            try step("list")
            guard status(of: devicePublicKey) == "approved" else { throw SyncAPIError.httpError(status: 403, body: #"{"error":"device not approved"}"#) }
            return devices
        }
        func swapDevice(idToken: String, devicePublicKey: String, replaceDeviceId: String) async throws {
            try step("swap")
            if status(of: devicePublicKey) == nil { add("new-row", key: devicePublicKey, status: "pending") }
            replaces["new-row"] = replaceDeviceId
        }
        func approveDevice(idToken: String, devicePublicKey: String, targetDeviceId: String, wrappedGroupKey: String) async throws {
            try step("approve")
            set(targetDeviceId, "approved")
            try step("revokeOnApprove")
            if let old = replaces.removeValue(forKey: targetDeviceId) { set(old, "revoked") }
        }
        func revoke(idToken: String, devicePublicKey: String, targetDeviceId: String) async throws {
            try step("revoke")
            set(targetDeviceId, "revoked")
        }
        func setDeviceName(idToken: String, devicePublicKey: String, name: String) async throws { try step("name") }
        func joinWaitlist(idToken: String, devicePublicKey: String, wants: [String]) async throws {}
        func resetAccount(idToken: String, devicePublicKey: String) async throws -> GoogleAuthResult { throw SyncAPIError.malformedResponse }
        func deleteAccount(idToken: String, devicePublicKey: String) async throws {}
    }

    /// `FakeKeys` with the two slots this adds.
    final class Keys: SyncKeyStore {
        var device: String?
        var group: String? = Data(repeating: 7, count: 32).base64EncodedString()
        var replaced: String?
        var record: String?
        var recordUnreadable = false
        var deviceUnwritable = false
        func loadDeviceSecretKey() throws -> String? { device }
        func saveDeviceSecretKey(_ base64: String) throws {
            if deviceUnwritable { throw SyncKeychainError.writeFailed(-1) }
            device = base64
        }
        func loadGroupKey() throws -> String? { group }
        func saveGroupKey(_ base64: String) throws { group = base64 }
        func deleteGroupKey() throws { group = nil }
        func loadReplacedDeviceSecretKey() throws -> String? { replaced }
        func saveReplacedDeviceSecretKey(_ base64: String) throws { replaced = base64 }
        func deleteReplacedDeviceSecretKey() throws { replaced = nil }
        func loadLibraryRecord() throws -> String? {
            if recordUnreadable { throw SyncKeychainError.readFailed(-1) }
            return record
        }
        func saveLibraryRecord(_ new: String) throws { record = new }
        func deleteLibraryRecord() throws { record = nil }
    }

    private var account: Account!
    private var keys: Keys!
    private var defaults: UserDefaults!
    private var state: SyncState!
    private var oldKey = ""
    private var recorded: [String] = []

    override func setUp() async throws {
        account = Account()
        keys = Keys()
        keys.device = CoreMemoryStore.generateSyncDeviceKeypair()?.secretKeyBase64
        oldKey = publicKey(keys.device)
        account.add("old-row", key: oldKey, status: "approved")
        defaults = UserDefaults(suiteName: "LibraryIdentitySyncTests-\(UUID().uuidString)")
        recorded = []
        makeState()
    }

    override func tearDown() async throws { state.stopWaitingPoll() }

    /// A launch: what is in the Keychain and in defaults stays.
    private func makeState() {
        state = SyncState(signIn: T.FakeSignIn(T.Recorder()), worker: account, keys: keys, defaults: defaults)
        state.resetPushCursor = { true }
        state.recordReplacedDevice = { [weak self] old in
            self?.recorded.append(old)
            return true
        }
    }

    private func publicKey(_ secret: String?) -> String { secret.flatMap { CoreMemoryStore.syncDevicePublicKey(secretKeyBase64: $0) } ?? "" }

    private func open(_ decision: LibraryCheck.Decision) {
        state.adoptLibrary { _, _, _ in LibraryCheck(decision: decision, library: "library-two") }
    }

    private func assertHandedOver(file: StaticString = #filePath, line: UInt = #line) {
        guard case .ready = state.status else { return XCTFail("\(state.status)", file: file, line: line) }
        XCTAssertEqual(account.status(of: oldKey), "revoked", file: file, line: line)
        XCTAssertEqual(account.status(of: publicKey(keys.device)), "approved", file: file, line: line)
        XCTAssertNil(keys.replaced, file: file, line: line)
        XCTAssertEqual(recorded, [oldKey], file: file, line: line)
    }

    func testTheNewKeyIsCurrentBeforeAnyNetworkCallAndTheOldOneIsKept() {
        let old = keys.device
        var moved: (String, String)?
        state.onIdentityReplaced = { moved = ($0, $1) }
        open(.replace)
        XCTAssertNotEqual(keys.device, old)
        XCTAssertEqual(keys.replaced, old)
        XCTAssertEqual(state.ensureLocalDeviceIdentity(), publicKey(keys.device))
        XCTAssertEqual(moved?.0, oldKey)
        XCTAssertEqual(moved?.1, publicKey(keys.device))
        XCTAssertEqual(keys.record, LibraryCheck(decision: .record, library: "library-two").record(deviceId: publicKey(keys.device)))
        XCTAssertTrue(account.calls.isEmpty)
    }

    func testRecordAndUnchangedLeaveTheIdentity() {
        let old = keys.device
        open(.record)
        XCTAssertNotNil(keys.record)
        open(.unchanged)
        XCTAssertEqual(keys.device, old)
        XCTAssertNil(keys.replaced)
    }

    func testARecordThatCannotBeReadDecidesNothing() {
        let old = keys.device
        keys.recordUnreadable = true
        open(.replace)
        XCTAssertEqual(keys.device, old)
        XCTAssertNil(keys.replaced)
    }

    func testWithoutASyncKeyThereIsNothingToHandOver() async {
        keys.group = nil
        let old = keys.device
        open(.replace)
        XCTAssertNotEqual(keys.device, old)
        XCTAssertNil(keys.replaced)
    }

    func testASecondBeginningKeepsTheIdentityTheAccountKnows() {
        let old = keys.device
        open(.replace)
        open(.replace)
        XCTAssertEqual(keys.replaced, old)
    }

    func testTheHandoverReplacesTheOldEntryThenSyncStarts() async {
        open(.replace)
        await state.silentResumeIfPossible()
        assertHandedOver()
        XCTAssertEqual(account.calls.prefix(3), ["auth", "list", "swap"], "the old key signs in first")
    }

    func testAStopAtAnyStepIsTakenUpAgain() async {
        for step in ["auth", "list", "swap", "approve", "revokeOnApprove"] {
            try? await setUp()
            open(.replace)
            account.failOnce = step
            await state.silentResumeIfPossible()
            if case .ready = state.status { XCTFail("synced with the handover unfinished at \(step)") }
            XCTAssertNotNil(keys.replaced, "the old key is kept at \(step)")
            makeState()
            await state.silentResumeIfPossible()
            assertHandedOver()
        }
    }

    /// #1339: a removed computer asks to join only from the button, begun again or not.
    func testARemovedComputerDoesNotAskToJoinByItself() async {
        account.devices = []
        account.add("old-row", key: oldKey, status: "revoked")
        open(.replace)
        let newKey = publicKey(keys.device)
        await state.silentResumeIfPossible()
        XCTAssertTrue(state.removedFromSync)
        XCTAssertEqual(state.status, .notSignedIn)

        // After a restart, on a renewal, and from a plain Enable Sync.
        makeState()
        XCTAssertTrue(state.removedFromSync)
        await state.silentResumeIfPossible()
        await state.renewIfDue(afterFailure: true)
        await state.enableSync(presentationContextProvider: WindowPresentationContextProvider())
        XCTAssertEqual(state.status, .notSignedIn)
        XCTAssertNil(account.status(of: newKey), "the new key was never enrolled")
        XCTAssertNotNil(keys.replaced)

        await state.enableSync(presentationContextProvider: WindowPresentationContextProvider(), requestAgain: true)
        XCTAssertEqual(state.status, .waitingForApproval)
        XCTAssertEqual(account.status(of: newKey), "pending")
        XCTAssertNil(keys.replaced)
        XCTAssertEqual(recorded, [oldKey])
    }

    func testARemovedComputerWithNoSyncKeyDoesNotAskByItself() async {
        account.devices = []
        account.add("old-row", key: oldKey, status: "revoked")
        defaults.set(true, forKey: "whimbrel.syncDeviceRemoved")
        makeState()
        keys.group = nil
        open(.replace)
        await state.silentResumeIfPossible()
        XCTAssertNil(account.status(of: publicKey(keys.device)))
    }

    func testAnOldEntryNeverApprovedLetsTheNewKeyAsk() async {
        account.devices = []
        account.add("old-row", key: oldKey, status: "pending")
        open(.replace)
        await state.silentResumeIfPossible()
        XCTAssertEqual(state.status, .waitingForApproval)
        XCTAssertNil(keys.replaced)
        XCTAssertFalse(state.removedFromSync)
    }

    /// The old entry is revoked because this handover removed it: not a removed computer.
    func testAStopAfterTheOldEntryIsGoneFinishes() async {
        open(.replace)
        var refused = false
        state.recordReplacedDevice = { _ in
            refused = true
            return false
        }
        await state.silentResumeIfPossible()
        XCTAssertTrue(refused)
        XCTAssertEqual(account.status(of: oldKey), "revoked")
        makeState()
        await state.silentResumeIfPossible()
        XCTAssertFalse(state.removedFromSync)
        assertHandedOver()
    }

    func testADeletedAccountIsNotMadeAgainUnderTheNewKey() async {
        account.deleted = true
        open(.replace)
        await state.silentResumeIfPossible()
        XCTAssertEqual(account.calls, ["auth"], "only the old key asked")
        XCTAssertNil(keys.group)
        XCTAssertNil(keys.replaced)
    }

    func testAFailedSaveOfTheNewKeyRevokesNothing() async {
        keys.deviceUnwritable = true
        open(.replace)
        await state.silentResumeIfPossible()
        guard case .ready = state.status else { return XCTFail("\(state.status)") }
        XCTAssertEqual(account.status(of: oldKey), "approved")
        XCTAssertEqual(publicKey(keys.device), oldKey)
        XCTAssertNil(keys.replaced)
        XCTAssertFalse(account.calls.contains("revoke"))
    }

    func testARefusedRestoreEnrolmentKeepsTheLibrarysRecord() {
        open(.record)
        let record = keys.record
        state.beginRecoveryEnrol()
        state.endRecoveryEnrolWithoutKey(mayHaveEnrolled: false)
        XCTAssertEqual(keys.record, record)
    }

    /// Restore over a library, then go back or keep: the enrolment's hold must not outlive the switch.
    func testASwitchedRestoreOverALibraryLeavesNoHold() throws {
        let enrollment = RecoveredEnrollment(accountId: "acct", tursoToken: "tt", tursoDatabaseUrl: "libsql://x", groupKey: Data(repeating: 5, count: 32))
        var unsettled: [Bool] = []
        let read = { (_: String?, _: String, held: Bool) -> LibraryCheck? in
            unsettled.append(held)
            return LibraryCheck(decision: .unchanged, library: "library-two")
        }
        state.beginRecoveryEnrol()
        try state.saveRecoveredKey(enrollment)
        for untouched in [RestoreSwapState.make(.newComputer, .active), .make(.goBack, .ready)] {
            RestoreSwapAfterLaunch.releaseHoldOfSwitchedRestore(state: untouched, syncState: state)
            XCTAssertTrue(state.recoveryRestoreHold)
        }
        state.adoptLibrary(read: read)
        RestoreSwapAfterLaunch.releaseHoldOfSwitchedRestore(state: .make(.goBack, .wentBack), syncState: state)
        state.adoptLibrary(read: read)
        XCTAssertEqual(unsettled, [true, false])
    }

    func testARestoreEnrolmentDropsTheRecordAndTheReplacedKey() throws {
        open(.replace)
        state.beginRecoveryEnrol()
        XCTAssertNil(keys.record)
        try state.saveRecoveredKey(RecoveredEnrollment(accountId: "acct", tursoToken: "tt", tursoDatabaseUrl: "libsql://x", groupKey: Data(repeating: 5, count: 32)))
        XCTAssertNil(keys.replaced)
    }
}
