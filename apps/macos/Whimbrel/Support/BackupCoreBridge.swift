import Foundation

// The hosted backup C ABI (core/ffi `whimbrel_backup_*`, docs/superpowers/specs/2026-11-29-backups-restore-design.md
// section 19) as Swift types. Every call returns JSON: `{"ok":true,...}` or `{"ok":false,"code":...,"message":...}`
// with the server's stable codes. Nothing here logs or prints a token, a key or a session.

/// What a call to the backup server needs: a fresh Google ID token and this computer's device key, passed for
/// one call and never kept. Printing it shows nothing.
struct BackupCredentials: CustomStringConvertible, CustomDebugStringConvertible {
    let baseURL: String
    let idToken: String
    let devicePublicKey: String
    var description: String { "BackupCredentials(<redacted>)" }
    var debugDescription: String { description }
}

/// A call that did not work. `code` is one of the ABI's pinned strings (`offline`, `signed_out`, `storage_full`,
/// `source_corrupt`, `cancelled`, ...). `message` is for the log and the "Copy details" button, never for the screen.
struct BackupFailure: Error, Equatable {
    let code: String
    let message: String
    /// Only for `recovery_paused`: how long the server said to wait.
    var retryAfterSeconds: Int?

    static let cancelled = BackupFailure(code: "cancelled", message: "cancelled")
}

/// The server's account of this person's backups, as it sent it. The app decides nothing from the plan: the card
/// renders this.
struct BackupServerStatus: Decodable, Equatable {
    struct RecoveryKey: Decodable, Equatable {
        var exists: Bool
        var version: Int64?
        var updatedAt: Int64?
        var reconfirmNeeded: Bool
    }

    var available: Bool
    var eligible: Bool
    var access: String
    var reason: String?
    var message: String?
    var accountId: String
    var lastBackupAt: Int64?
    var bytesStored: Int64
    var retiredBytes: Int64
    var softCapBytes: Int64
    var hardCapBytes: Int64
    var softCapReached: Bool
    var hardCapReached: Bool
    var series: Int
    var restorableUntil: Int64?
    var recoveryKey: RecoveryKey
}

struct BackupRunReport: Decodable, Equatable {
    var snapshotId: String
    var rows: Int64
    var chunks: Int
    var chunksUploaded: Int
    var bytesUploaded: Int64
    var bytesStored: Int64
    var softCapReached: Bool
    var chunksChecked: Int
}

enum BackupRunOutcome: Equatable {
    /// Committed and spot-checked: this is "backed up".
    case verified(BackupRunReport)
    /// A verified daily backup of this computer exists in the last 20 hours. Not a failure.
    case alreadyDone
    /// Another computer holds the upload slot. Not a failure; try again later.
    case busy
}

/// How far the snapshot is: tables done of the total, and rows so far.
struct BackupProgress: Decodable, Equatable {
    var table: String
    var tablesDone: Int
    var tablesTotal: Int
    var rowsDone: Int64

    var fraction: Double {
        tablesTotal > 0 ? min(1, max(0, Double(tablesDone) / Double(tablesTotal))) : 0
    }
}

struct BackupRunRequest: Equatable {
    var library: String
    var scratchDir: String
    var deviceId: String
    var deviceName: String
    var appVersion: String
    var createdAtMs: Int64
    var manual: Bool
}

/// What the scheduler remembers between runs (the library `kv`, keys `backup:*`).
struct BackupSchedulerState: Equatable {
    var enabled = false
    var keyConfirmed = false
    var lastVerifiedMs: Int64?
    var lastAttemptMs: Int64?
    var attemptsToday = 0
    var failuresInRow = 0
    var lastTestRestoreMs: Int64?
}

/// What this Mac can see right now.
struct BackupConditions: Equatable {
    var signedIn: Bool
    var onAC: Bool
    /// Real sleep: a locked screen on power is not asleep.
    var asleep: Bool
    var freeDiskBytes: Int64
    var scratchNeededBytes: Int64
    var metered: Bool
}

enum BackupWait: Equatable {
    case off, needsKey, signedOut, notDue, asleep, power
    case disk(neededBytes: Int64)
    case dailyLimit
    case backoff(untilMs: Int64)
    case wifi
}

enum BackupDecision: Equatable {
    case run
    case wait(BackupWait)
}

enum BackupHealth: String, Equatable {
    case noBackupYet = "no_backup_yet"
    case healthy, behind, overdue, failing
}

/// A flag the running backup polls at each piece. Set it from any thread; the run stops with `cancelled`.
final class BackupCancel: @unchecked Sendable {
    fileprivate let flag: UnsafeMutableRawPointer
    /// The pointer core polls.
    var flagPointer: UnsafeMutableRawPointer { flag }
    private let lock = NSLock()
    private var cancelled = false

    init() { flag = whimbrel_backup_cancel_new() }
    func cancel() {
        lock.lock()
        cancelled = true
        lock.unlock()
        whimbrel_backup_cancel_set(flag)
    }
    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }
    deinit { whimbrel_backup_cancel_free(flag) }
}

/// The calls the card and the scheduler make. The live one is `LiveBackupEngine`; tests give a fake that answers from a
/// script, so no test reaches a server.
protocol BackupEngine: Sendable {
    func status(_ credentials: BackupCredentials) -> Result<BackupServerStatus, BackupFailure>
    /// Blocks until the backup ends: call it off the main thread.
    func run(
        _ request: BackupRunRequest, credentials: BackupCredentials, groupKey: Data, libraryKey: Data?, cancel: BackupCancel,
        progress: @escaping @Sendable (BackupProgress) -> Void
    ) -> Result<BackupRunOutcome, BackupFailure>
    /// "Remove from backups too": one server call that deletes every backup of the account. `true` when the server says
    /// it is done; ask again while `false`. Blocks: call it off the main thread.
    func removeAll(_ credentials: BackupCredentials) -> Result<Bool, BackupFailure>
    func decide(now: Date, state: BackupSchedulerState, conditions: BackupConditions, manual: Bool) -> BackupDecision
    func health(now: Date, lastVerifiedMs: Int64?, failuresInRow: Int) -> BackupHealth
    func scratchNeeded(library: String) -> Int64
}

struct LiveBackupEngine: BackupEngine {
    // MARK: JSON in and out

    private static func text(_ object: [String: Any]) -> String {
        (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    /// Takes (and frees) the library's answer.
    private static func take(_ out: UnsafeMutablePointer<CChar>?) -> Data? {
        guard let out else { return nil }
        defer { whimbrel_core_free_string(out) }
        return Data(String(cString: out).utf8)
    }

    /// `{"ok":false,...}` as a failure, or nil when the answer is a success.
    static func failure(_ data: Data?) -> BackupFailure? {
        guard let data, let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            return BackupFailure(code: "invalid", message: "the library gave no answer")
        }
        if object["ok"] as? Bool == true { return nil }
        return BackupFailure(code: object["code"] as? String ?? "invalid", message: object["message"] as? String ?? "")
    }

    private static func decode<T: Decodable>(_ type: T.Type, from data: Data?, at key: String? = nil) -> Result<T, BackupFailure> {
        if let failure = failure(data) { return .failure(failure) }
        guard let data else { return .failure(BackupFailure(code: "invalid", message: "no answer")) }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        do {
            if let key {
                guard let object = (try JSONSerialization.jsonObject(with: data)) as? [String: Any], let inner = object[key] else {
                    return .failure(BackupFailure(code: "invalid", message: "the answer has no \(key)"))
                }
                return .success(try decoder.decode(T.self, from: JSONSerialization.data(withJSONObject: inner)))
            }
            return .success(try decoder.decode(T.self, from: data))
        } catch {
            return .failure(BackupFailure(code: "invalid", message: "the answer could not be read"))
        }
    }

    private static func authFields(_ c: BackupCredentials) -> [String: Any] {
        ["base_url": c.baseURL, "id_token": c.idToken, "device_public_key": c.devicePublicKey]
    }

    // MARK: Calls

    func status(_ credentials: BackupCredentials) -> Result<BackupServerStatus, BackupFailure> {
        let request = Self.text(Self.authFields(credentials))
        let data = Self.take(request.withCString { whimbrel_backup_status($0) })
        return Self.decode(BackupServerStatus.self, from: data, at: "status")
    }

    func removeAll(_ credentials: BackupCredentials) -> Result<Bool, BackupFailure> {
        let request = Self.text(Self.authFields(credentials))
        let data = Self.take(request.withCString { whimbrel_backup_remove_all($0) })
        if var failure = Self.failure(data) {
            if let data, let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] {
                failure.retryAfterSeconds = (object["retry_after_s"] as? NSNumber)?.intValue
            }
            return .failure(failure)
        }
        guard let data, let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let done = object["done"] as? Bool else {
            return .failure(BackupFailure(code: "invalid", message: "the answer has no done"))
        }
        return .success(done)
    }

    /// The pointer a progress call gets back. Retained for the length of the run.
    private final class ProgressBox {
        let handler: @Sendable (BackupProgress) -> Void
        init(_ handler: @escaping @Sendable (BackupProgress) -> Void) { self.handler = handler }
    }

    func run(
        _ request: BackupRunRequest, credentials: BackupCredentials, groupKey: Data, libraryKey: Data?, cancel: BackupCancel,
        progress: @escaping @Sendable (BackupProgress) -> Void
    ) -> Result<BackupRunOutcome, BackupFailure> {
        guard groupKey.count == 32 else { return .failure(BackupFailure(code: "invalid", message: "the sync key is not 32 bytes")) }
        var fields = Self.authFields(credentials)
        fields["library"] = request.library
        fields["scratch_dir"] = request.scratchDir
        fields["device_id"] = request.deviceId
        fields["device_name"] = request.deviceName
        fields["app_version"] = request.appVersion
        fields["created_at_unix_ms"] = request.createdAtMs
        fields["manual"] = request.manual
        let json = Self.text(fields)
        let box = ProgressBox(progress)
        let context = Unmanaged.passRetained(box).toOpaque()
        defer { Unmanaged<ProgressBox>.fromOpaque(context).release() }
        let callback: @convention(c) (UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void = { line, context in
            guard let line, let context else { return }
            let box = Unmanaged<ProgressBox>.fromOpaque(context).takeUnretainedValue()
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            if let value = try? decoder.decode(BackupProgress.self, from: Data(String(cString: line).utf8)) { box.handler(value) }
        }
        let out: UnsafeMutablePointer<CChar>? = json.withCString { request in
            groupKey.withUnsafeBytes { gk in
                CoreMemoryStore.withKeyBytes(libraryKey) { lk, ln in
                    whimbrel_backup_run(
                        request, gk.bindMemory(to: UInt8.self).baseAddress, gk.count, lk, ln, cancel.flag, callback, context)
                }
            }
        }
        let data = Self.take(out)
        if let failure = Self.failure(data) { return .failure(failure) }
        guard let data, let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            return .failure(BackupFailure(code: "invalid", message: "no answer"))
        }
        switch object["outcome"] as? String {
        case "already_done": return .success(.alreadyDone)
        case "busy": return .success(.busy)
        case "verified":
            return Self.decode(BackupRunReport.self, from: data, at: "report").map { .verified($0) }
        default: return .failure(BackupFailure(code: "invalid", message: "unknown outcome"))
        }
    }

    func decide(now: Date, state: BackupSchedulerState, conditions: BackupConditions, manual: Bool) -> BackupDecision {
        var s: [String: Any] = [
            "enabled": state.enabled, "key_confirmed": state.keyConfirmed, "attempts_today": state.attemptsToday,
            "failures_in_row": state.failuresInRow,
        ]
        if let v = state.lastVerifiedMs { s["last_verified_ms"] = v }
        if let v = state.lastAttemptMs { s["last_attempt_ms"] = v }
        if let v = state.lastTestRestoreMs { s["last_test_restore_ms"] = v }
        let c: [String: Any] = [
            "signed_in": conditions.signedIn, "on_ac": conditions.onAC, "asleep": conditions.asleep,
            "free_disk_bytes": max(0, conditions.freeDiskBytes), "scratch_needed_bytes": max(0, conditions.scratchNeededBytes),
            "metered": conditions.metered,
        ]
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        let data = Self.take(Self.text(s).withCString { sc in Self.text(c).withCString { cc in whimbrel_backup_decide(nowMs, sc, cc, manual) } })
        // A wrong answer never starts a backup: the safe reading of "no answer" is to wait.
        guard Self.failure(data) == nil, let data, let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            return .wait(.notDue)
        }
        if o["decision"] as? String == "run" { return .run }
        switch o["wait"] as? String {
        case "off": return .wait(.off)
        case "needs_key": return .wait(.needsKey)
        case "signed_out": return .wait(.signedOut)
        case "asleep": return .wait(.asleep)
        case "power": return .wait(.power)
        case "disk": return .wait(.disk(neededBytes: (o["needed_bytes"] as? NSNumber)?.int64Value ?? 0))
        case "daily_limit": return .wait(.dailyLimit)
        case "backoff": return .wait(.backoff(untilMs: (o["until_ms"] as? NSNumber)?.int64Value ?? 0))
        case "wifi": return .wait(.wifi)
        default: return .wait(.notDue)
        }
    }

    func health(now: Date, lastVerifiedMs: Int64?, failuresInRow: Int) -> BackupHealth {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        let data = Self.take(whimbrel_backup_health(nowMs, lastVerifiedMs ?? -1, UInt32(max(0, failuresInRow))))
        guard Self.failure(data) == nil, let data, let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let word = o["health"] as? String, let h = BackupHealth(rawValue: word) else { return .noBackupYet }
        return h
    }

    func scratchNeeded(library: String) -> Int64 {
        let data = Self.take(library.withCString { whimbrel_backup_scratch_needed($0) })
        guard Self.failure(data) == nil, let data, let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return 0 }
        return (o["bytes"] as? NSNumber)?.int64Value ?? 0
    }

    /// One library `kv` read or write for the `backup:` keys (call on the store's access queue).
    static func kvValue(_ out: UnsafeMutablePointer<CChar>?) -> String? {
        guard let data = take(out), failure(data) == nil,
              let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
        return o["value"] as? String
    }

    static func kvOK(_ out: UnsafeMutablePointer<CChar>?) -> Bool {
        guard let data = take(out) else { return false }
        return failure(data) == nil
    }
}


/// The new, empty sync database Start fresh made. The token is a secret: never logged.
struct FreshDatabase: Equatable, CustomStringConvertible {
    let tursoToken: String
    let tursoDatabaseUrl: String
    var description: String { "FreshDatabase(<redacted>)" }
}

/// The one server call of Start fresh. Tests give a fake.
protocol StartFreshEngine: Sendable {
    /// Blocks: call it off the main thread. `requestId` is made once per attempt and reused on a retry.
    func startFresh(_ credentials: BackupCredentials, requestId: String) -> Result<FreshDatabase, BackupFailure>
}

extension LiveBackupEngine: StartFreshEngine {
    func startFresh(_ credentials: BackupCredentials, requestId: String) -> Result<FreshDatabase, BackupFailure> {
        var fields = Self.authFields(credentials)
        fields["request_id"] = requestId
        let data = Self.take(Self.text(fields).withCString { whimbrel_backup_start_fresh($0) })
        if let failure = Self.failure(data) { return .failure(failure) }
        guard let data, let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let token = object["turso_token"] as? String, let url = object["turso_database_url"] as? String else {
            return .failure(BackupFailure(code: "invalid", message: "the answer has no database"))
        }
        return .success(FreshDatabase(tursoToken: token, tursoDatabaseUrl: url))
    }
}
