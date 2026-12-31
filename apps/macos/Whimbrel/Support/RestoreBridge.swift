import Foundation

// The new-computer restore calls of core (`whimbrel_backup_restore_*`, `whimbrel_backup_recover_enrol`,
// `whimbrel_recovery_diagnose_words`; docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, task c3). The
// recovery key words, the group key and the sync tokens pass through here: every answer that holds one is freed
// with `whimbrel_core_free_secret_string`, which wipes it, and nothing here logs or prints one.

/// What a recovery enrolment gave this computer. Printing it shows nothing: it holds the sync key and token.
struct RecoveredEnrollment: Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    let accountId: String
    let tursoToken: String
    let tursoDatabaseUrl: String
    let groupKey: Data
    /// The locked blob exactly as the server holds it, to confirm the key with (issue 1383).
    var recoveryBlob = ""
    var recoveryVersion = 0
    var description: String { "RecoveredEnrollment(<redacted>)" }
    var debugDescription: String { description }
}

/// The key the person has: 24 words, or a sealed file and its passphrase.
enum RecoveryKeyInput: CustomStringConvertible, CustomDebugStringConvertible {
    case words([String])
    case file(text: String, passphrase: String)
    var description: String { "RecoveryKeyInput(<redacted>)" }
    var debugDescription: String { description }
}

/// The local word check (before anything is sent).
enum WordsCheck: Equatable {
    case ok
    /// The word at this position (1 to 24) is not in the word list.
    case badWord(Int)
    case badChecksum
}

/// One row of the picker.
struct RestorePickerRow: Equatable, Identifiable {
    enum State: String, Equatable { case openable, newer, unreadable }
    let id: String
    let createdAtMs: Int64
    let bytes: Int64
    /// Nil when the manifest would not open: the row says "Unknown computer".
    let deviceName: String?
    let state: State
}

/// Where one restore builds its files. The cache holds sealed pieces so a retry fetches only what is left.
struct RestoreJob: Equatable {
    var snapshotId: String
    var appVersion: String
    var cacheDir: String
    var destLibrary: String
    var modelsDir: String
    var newDeviceId: String
}

/// How many bytes of the snapshot the restore has read so far.
struct RestoreBytes: Decodable, Equatable {
    var phase: String
    var bytesDone: Int64
}

protocol RestoreEngine: Sendable {
    func diagnose(words: [String]) -> WordsCheck
    /// Success: this account has a recovery key. Failure `no_recovery_key`: it has none.
    func probe(_ credentials: BackupCredentials) -> Result<Void, BackupFailure>
    func enrol(_ credentials: BackupCredentials, key: RecoveryKeyInput) -> Result<RecoveredEnrollment, BackupFailure>
    /// Tells the server this computer holds the key that just enrolled it, so it stops asking. Best effort.
    func confirmEnrolled(_ credentials: BackupCredentials, key: RecoveryKeyInput, enrollment: RecoveredEnrollment) -> Result<Void, BackupFailure>
    func list(_ credentials: BackupCredentials, groupKey: Data, appVersion: String) -> Result<[RestorePickerRow], BackupFailure>
    func check(
        _ credentials: BackupCredentials, groupKey: Data, job: RestoreJob, cancel: BackupCancel,
        progress: @escaping @Sendable (Int64) -> Void
    ) -> Result<Void, BackupFailure>
    func run(
        _ credentials: BackupCredentials, groupKey: Data, newLibraryKey: Data?, job: RestoreJob, cancel: BackupCancel,
        progress: @escaping @Sendable (Int64) -> Void
    ) -> Result<Void, BackupFailure>
    func clearCache(_ directory: String)
}

struct LiveRestoreEngine: RestoreEngine {
    private static func text(_ object: [String: Any]) -> String {
        (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    /// Reads and wipes an answer that may hold a key or a token.
    private static func takeSecret(_ out: UnsafeMutablePointer<CChar>?) -> [String: Any]? {
        guard let out else { return nil }
        defer { whimbrel_core_free_secret_string(out) }
        return (try? JSONSerialization.jsonObject(with: Data(String(cString: out).utf8))) as? [String: Any]
    }

    private static func failure(_ o: [String: Any]?) -> BackupFailure? {
        guard let o else { return BackupFailure(code: "invalid", message: "the library gave no answer") }
        if o["ok"] as? Bool == true { return nil }
        return BackupFailure(
            code: o["code"] as? String ?? "invalid", message: o["message"] as? String ?? "",
            retryAfterSeconds: (o["retry_after_s"] as? NSNumber)?.intValue)
    }

    private static func auth(_ c: BackupCredentials, _ extra: [String: Any] = [:]) -> String {
        var fields: [String: Any] = ["base_url": c.baseURL, "id_token": c.idToken, "device_public_key": c.devicePublicKey]
        for (k, v) in extra { fields[k] = v }
        return text(fields)
    }

    private static func jobFields(_ j: RestoreJob) -> [String: Any] {
        [
            "snapshot_id": j.snapshotId, "app_version": j.appVersion, "cache_dir": j.cacheDir, "dest_library": j.destLibrary,
            "models_dir": j.modelsDir, "new_device_id": j.newDeviceId,
        ]
    }

    func diagnose(words: [String]) -> WordsCheck {
        let json = (try? JSONSerialization.data(withJSONObject: words)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
        guard let o = Self.takeSecret(json.withCString { whimbrel_recovery_diagnose_words($0) }) else { return .badChecksum }
        if o["ok"] as? Bool == true { return .ok }
        if o["code"] as? String == "bad_word", let n = (o["word"] as? NSNumber)?.intValue { return .badWord(n) }
        return .badChecksum
    }

    func probe(_ credentials: BackupCredentials) -> Result<Void, BackupFailure> {
        let o = Self.takeSecret(Self.auth(credentials).withCString { whimbrel_backup_recovery_probe($0) })
        return Self.failure(o).map { .failure($0) } ?? .success(())
    }

    func enrol(_ credentials: BackupCredentials, key: RecoveryKeyInput) -> Result<RecoveredEnrollment, BackupFailure> {
        let request = Self.auth(credentials, ["platform": "mac"])
        let out: UnsafeMutablePointer<CChar>?
        switch key {
        case let .words(words):
            let json = (try? JSONSerialization.data(withJSONObject: words)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
            out = request.withCString { r in json.withCString { w in whimbrel_backup_recover_enrol(r, w, nil, nil) } }
        case let .file(text, passphrase):
            out = request.withCString { r in text.withCString { f in passphrase.withCString { p in whimbrel_backup_recover_enrol(r, nil, f, p) } } }
        }
        let o = Self.takeSecret(out)
        if let failure = Self.failure(o) { return .failure(failure) }
        guard let o, let account = o["account_id"] as? String, let token = o["turso_token"] as? String,
              let url = o["turso_database_url"] as? String, let b64 = o["group_key_base64"] as? String,
              let key = Data(base64Encoded: b64), key.count == 32 else {
            return .failure(BackupFailure(code: "damaged", message: "the enrolment answer could not be read"))
        }
        return .success(RecoveredEnrollment(
            accountId: account, tursoToken: token, tursoDatabaseUrl: url, groupKey: key,
            recoveryBlob: o["recovery_blob"] as? String ?? "", recoveryVersion: (o["recovery_version"] as? NSNumber)?.intValue ?? 0))
    }

    func confirmEnrolled(_ credentials: BackupCredentials, key: RecoveryKeyInput, enrollment: RecoveredEnrollment) -> Result<Void, BackupFailure> {
        let request = Self.auth(credentials, ["recovery_blob": enrollment.recoveryBlob, "recovery_version": enrollment.recoveryVersion])
        let out: UnsafeMutablePointer<CChar>?
        switch key {
        case let .words(words):
            let json = (try? JSONSerialization.data(withJSONObject: words)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
            out = request.withCString { r in json.withCString { w in whimbrel_backup_recovery_confirm_enrolled(r, w, nil, nil) } }
        case let .file(text, passphrase):
            out = request.withCString { r in text.withCString { f in passphrase.withCString { p in whimbrel_backup_recovery_confirm_enrolled(r, nil, f, p) } } }
        }
        return Self.failure(Self.takeSecret(out)).map { .failure($0) } ?? .success(())
    }

    func list(_ credentials: BackupCredentials, groupKey: Data, appVersion: String) -> Result<[RestorePickerRow], BackupFailure> {
        guard groupKey.count == 32 else { return .failure(BackupFailure(code: "invalid", message: "the sync key is not 32 bytes")) }
        let out: UnsafeMutablePointer<CChar>? = Self.auth(credentials, ["app_version": appVersion]).withCString { r in
            groupKey.withUnsafeBytes { gk in whimbrel_backup_restore_list(r, gk.bindMemory(to: UInt8.self).baseAddress, gk.count) }
        }
        let o = Self.takeSecret(out)
        if let failure = Self.failure(o) { return .failure(failure) }
        let rows = (o?["snapshots"] as? [[String: Any]] ?? []).compactMap { r -> RestorePickerRow? in
            guard let id = r["id"] as? String, let state = (r["state"] as? String).flatMap(RestorePickerRow.State.init(rawValue:)) else { return nil }
            return RestorePickerRow(
                id: id, createdAtMs: (r["created_at"] as? NSNumber)?.int64Value ?? 0, bytes: (r["bytes"] as? NSNumber)?.int64Value ?? 0,
                deviceName: r["device_name"] as? String, state: state)
        }
        return .success(rows)
    }

    private final class ProgressBox {
        let handler: @Sendable (Int64) -> Void
        init(_ handler: @escaping @Sendable (Int64) -> Void) { self.handler = handler }
    }

    private static let progressCallback: @convention(c) (UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void = { line, context in
        guard let line, let context else { return }
        let box = Unmanaged<ProgressBox>.fromOpaque(context).takeUnretainedValue()
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        if let value = try? decoder.decode(RestoreBytes.self, from: Data(String(cString: line).utf8)) { box.handler(value.bytesDone) }
    }

    func check(
        _ credentials: BackupCredentials, groupKey: Data, job: RestoreJob, cancel: BackupCancel,
        progress: @escaping @Sendable (Int64) -> Void
    ) -> Result<Void, BackupFailure> {
        guard groupKey.count == 32 else { return .failure(BackupFailure(code: "invalid", message: "the sync key is not 32 bytes")) }
        let box = ProgressBox(progress)
        let context = Unmanaged.passRetained(box).toOpaque()
        defer { Unmanaged<ProgressBox>.fromOpaque(context).release() }
        let out: UnsafeMutablePointer<CChar>? = Self.auth(credentials, Self.jobFields(job)).withCString { r in
            groupKey.withUnsafeBytes { gk in
                whimbrel_backup_restore_check(r, gk.bindMemory(to: UInt8.self).baseAddress, gk.count, cancel.flagPointer, Self.progressCallback, context)
            }
        }
        return Self.failure(Self.takeSecret(out)).map { .failure($0) } ?? .success(())
    }

    func run(
        _ credentials: BackupCredentials, groupKey: Data, newLibraryKey: Data?, job: RestoreJob, cancel: BackupCancel,
        progress: @escaping @Sendable (Int64) -> Void
    ) -> Result<Void, BackupFailure> {
        guard groupKey.count == 32 else { return .failure(BackupFailure(code: "invalid", message: "the sync key is not 32 bytes")) }
        let box = ProgressBox(progress)
        let context = Unmanaged.passRetained(box).toOpaque()
        defer { Unmanaged<ProgressBox>.fromOpaque(context).release() }
        let out: UnsafeMutablePointer<CChar>? = Self.auth(credentials, Self.jobFields(job)).withCString { r in
            groupKey.withUnsafeBytes { gk in
                CoreMemoryStore.withKeyBytes(newLibraryKey) { lk, ln in
                    whimbrel_backup_restore_run(
                        r, gk.bindMemory(to: UInt8.self).baseAddress, gk.count, lk, ln, cancel.flagPointer, Self.progressCallback, context)
                }
            }
        }
        return Self.failure(Self.takeSecret(out)).map { .failure($0) } ?? .success(())
    }

    func clearCache(_ directory: String) {
        guard let out = directory.withCString({ whimbrel_backup_restore_clear_cache($0) }) else { return }
        whimbrel_core_free_string(out)
    }
}

/// How far the embedding rebuild of a restored library is (`whimbrel_backup_restore_state`). The sweep runs after the
/// restored library is open; the line below is for the progress area once that library is the one in use (task c4).
struct RestoreIndexingProgress: Equatable {
    var done: Int64
    var total: Int64

    /// Nil when there is nothing left to build (or nothing to build), so the line is never shown for a finished index.
    var percent: Int? {
        guard total > 0, done < total else { return nil }
        return min(99, max(0, Int(Double(done) / Double(total) * 100)))
    }

    var line: String? { percent.map(LibraryRestoreCopy.indexing(percent:)) }

    static func decode(_ json: String?) -> RestoreIndexingProgress? {
        guard let json, let o = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any], o["ok"] as? Bool == true,
              let done = (o["done"] as? NSNumber)?.int64Value, let total = (o["total"] as? NSNumber)?.int64Value else { return nil }
        return RestoreIndexingProgress(done: done, total: total)
    }
}
