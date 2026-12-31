import Foundation

// The switch onto a restored library (`whimbrel_backup_swap_*`; core/backup/src/swap.rs; backups task c4). The restore
// finishes in a staged file; the next launch moves it into place before anything opens the database. The restore key
// passes through here as bytes and is never logged or printed.

/// What core's swap marker says. A restored library is the live one while `restoredIsLive`: the shell then opens it with
/// the restore key (`RestoreAwareKeys`).
struct RestoreSwapState: Equatable {
    enum Kind: String, Equatable { case newComputer = "new_computer", goBack = "go_back" }
    enum Phase: String, Equatable { case ready, moving, active, goingBack = "going_back", wentBack = "went_back", kept, failed }

    var kind: Kind
    var phase: Phase
    var keyed: Bool
    var startedMs: Int64
    var windowEndsMs: Int64
    var promoted: Bool
    var failure: String?
    var restoredIsLive: Bool

    /// Edits stay on this computer and do not sync: a restored library on a computer that had one, until the person has
    /// kept it (or the 30 days are over).
    var syncPaused: Bool { kind == .goBack && (phase == .active || phase == .moving || phase == .goingBack) }

    static func decode(_ o: [String: Any]?) -> RestoreSwapState? {
        guard let o, let s = o["state"] as? [String: Any],
              let kind = (s["kind"] as? String).flatMap(Kind.init(rawValue:)),
              let phase = (s["phase"] as? String).flatMap(Phase.init(rawValue:)) else { return nil }
        return RestoreSwapState(
            kind: kind, phase: phase, keyed: s["keyed"] as? Bool ?? false, startedMs: (s["started_ms"] as? NSNumber)?.int64Value ?? 0,
            windowEndsMs: (s["window_ends_ms"] as? NSNumber)?.int64Value ?? 0, promoted: s["promoted"] as? Bool ?? false,
            failure: s["failure"] as? String, restoredIsLive: s["restored_is_live"] as? Bool ?? false)
    }
}

enum RestoreSwapAction: String { case keep, goBack = "go_back", promoted, clearReady = "clear_ready" }

protocol RestoreSwapEngine: Sendable {
    func status(root: URL) -> RestoreSwapState?
    /// Stages the finished library for the next launch (runs the full integrity check: call off the main thread).
    func stage(root: URL, library: String, staged: String, kind: RestoreSwapState.Kind, now: Date, key: Data?) -> Result<RestoreSwapState?, BackupFailure>
    /// Run at launch before the library opens.
    func resume(root: URL, now: Date, key: Data?) -> Result<RestoreSwapState?, BackupFailure>
    func act(root: URL, now: Date, _ action: RestoreSwapAction) -> Result<RestoreSwapState?, BackupFailure>
}

struct LiveRestoreSwapEngine: RestoreSwapEngine {
    private static func text(_ object: [String: Any]) -> String {
        (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    private static func take(_ out: UnsafeMutablePointer<CChar>?) -> [String: Any]? {
        guard let out else { return nil }
        defer { whimbrel_core_free_string(out) }
        return (try? JSONSerialization.jsonObject(with: Data(String(cString: out).utf8))) as? [String: Any]
    }

    private static func answer(_ o: [String: Any]?) -> Result<RestoreSwapState?, BackupFailure> {
        guard let o else { return .failure(BackupFailure(code: "invalid", message: "the library gave no answer")) }
        if o["ok"] as? Bool == true { return .success(RestoreSwapState.decode(o)) }
        return .failure(BackupFailure(code: o["code"] as? String ?? "invalid", message: o["message"] as? String ?? ""))
    }

    private static func now(_ date: Date) -> Int64 { Int64(date.timeIntervalSince1970 * 1000) }

    func status(root: URL) -> RestoreSwapState? {
        let o = Self.take(root.path.withCString { whimbrel_backup_swap_status($0) })
        return RestoreSwapState.decode(o)
    }

    func stage(root: URL, library: String, staged: String, kind: RestoreSwapState.Kind, now: Date, key: Data?) -> Result<RestoreSwapState?, BackupFailure> {
        let request = Self.text(["root": root.path, "library": library, "staged": staged, "kind": kind.rawValue, "now_unix_ms": Self.now(now)])
        return Self.answer(Self.take(request.withCString { r in CoreMemoryStore.withKeyBytes(key) { k, n in whimbrel_backup_swap_stage(r, k, n) } }))
    }

    func resume(root: URL, now: Date, key: Data?) -> Result<RestoreSwapState?, BackupFailure> {
        let request = Self.text(["root": root.path, "now_unix_ms": Self.now(now)])
        return Self.answer(Self.take(request.withCString { r in CoreMemoryStore.withKeyBytes(key) { k, n in whimbrel_backup_swap_resume(r, k, n) } }))
    }

    func act(root: URL, now: Date, _ action: RestoreSwapAction) -> Result<RestoreSwapState?, BackupFailure> {
        let request = Self.text(["root": root.path, "now_unix_ms": Self.now(now), "action": action.rawValue])
        return Self.answer(Self.take(request.withCString { whimbrel_backup_swap_act($0) }))
    }
}

/// The names the swap uses inside the data folder.
enum RestoreSwapPaths {
    static let library = "core-memory.sqlite"
    static let staged = "restore-staging/core-memory.restored.sqlite"
}

/// What the launch does about a restore, before the library is opened.
enum RestoreSwapLaunch {
    /// Finishes or undoes a half-done switch (core's `resume`). Returns what is on record afterwards. A restored
    /// library that needs its key but has none stored is left alone (the switch waits), never half done.
    static func resume(root: URL, engine: RestoreSwapEngine, keys: DbKeyStore, now: Date = Date()) -> RestoreSwapState? {
        let before = engine.status(root: root)
        var key: Data?
        if let before, before.keyed, before.phase == .ready || before.phase == .moving {
            guard case let .found(k) = keys.lookupRestored() else { return before }
            key = k
        }
        switch engine.resume(root: root, now: now, key: key) {
        case let .success(state): return state
        case .failure: return before
        }
    }

    /// Once the restored library is kept, its key becomes `db-key`. The key it replaces is copied to a `db-key-previous*`
    /// slot first (`DbKeyStore.replaceAfterRecovery`), so no key is lost. Safe to run again after a crash.
    static func promoteIfKept(root: URL, engine: RestoreSwapEngine, keys: DbKeyStore) {
        guard let state = engine.status(root: root), state.phase == .kept, state.keyed, !state.promoted,
              case let .found(restored) = keys.lookupRestored() else { return }
        var current: Data?
        if case let .found(k) = keys.lookup() { current = k }
        do {
            if current != restored { try keys.replaceAfterRecovery(proven: restored, replacing: current) }
            _ = engine.act(root: root, now: Date(), .promoted)
        } catch {
            // The library stays on the restore key (the marker still says so) and the next launch tries again.
        }
    }
}

/// What core says about the open library and the device key (#1510).
struct LibraryCheck: Decodable, Equatable {
    enum Decision: String, Decodable { case unchanged, record, replace }
    let decision: Decision
    let library: String

    /// The record kept beside the device key for this library under `deviceId`, as core reads it.
    func record(deviceId: String) -> String {
        let object = ["device_id": deviceId, "library": library]
        return (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]))
            .flatMap { String(data: $0, encoding: .utf8) } ?? ""
    }
}

/// The key of the ids this computer replaced, to be marked as removed on the relay (core `REPLACED_DEVICE_IDS_KEY`).
enum ReplacedDeviceIds {
    static let key = "backup:replaced_device_ids"
}

/// The key the library keeps the device ids it used to have under: rows written under them and not yet sent are sent
/// under the open id (core's push scan reads it).
enum FormerDeviceIds {
    static let key = "backup:former_device_ids"

    /// The list with `id` added (JSON array text), or nil when it is already there.
    static func adding(_ id: String, to current: String?) -> String? {
        var ids = (current.flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String] }) ?? []
        if ids.contains(id) { return nil }
        ids.append(id)
        return (try? JSONSerialization.data(withJSONObject: ids)).flatMap { String(data: $0, encoding: .utf8) }
    }
}

/// What the library knows about another computer's id (core `whimbrel_backup_device_standing`).
struct DeviceStanding: Equatable {
    /// An id this Mac had before: its meetings are still sent whole under that id.
    var former: Bool
    /// The computer the library was restored from: a changed title or summary of one of its meetings goes up as an
    /// edit under this Mac's id.
    var restoredFrom: Bool

    private static func object(_ json: String) -> [String: Any]? {
        guard let o = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any], o["ok"] as? Bool == true else { return nil }
        return o
    }

    static func decode(_ json: String) -> DeviceStanding? {
        guard let o = object(json), let former = o["former"] as? Bool, let restoredFrom = o["restored_from"] as? Bool else { return nil }
        return DeviceStanding(former: former, restoredFrom: restoredFrom)
    }

    /// The answer of `whimbrel_backup_list_kept_former_device`: whether the id was added now.
    static func listed(_ json: String) -> Bool? {
        object(json)?["listed"] as? Bool
    }
}

/// True from "Keep this library" until core has listed the id this Mac had before the restore (#1409). Read and
/// written on the main thread only.
final class KeptIdListing: @unchecked Sendable {
    var running = false
}

/// Whether a summary written on this Mac for a meeting reaches the other devices (#1445). Core sends a meeting only
/// for the computer that recorded it, so Regenerate is offered only where its result syncs, as on Windows.
enum MeetingSummaryReach {
    /// `author` recorded the meeting, `own` is this Mac's id, and `standing` is what the library knows about `author`
    /// (nil when it was not asked or gave no answer).
    static func syncs(author: String, own: String, standing: DeviceStanding?) -> Bool {
        // No identity of its own: nothing syncs from this Mac, and nothing is locked, as before.
        if own.isEmpty || own == "spike-device" { return true }
        if author == own { return true }
        guard let standing else { return false }
        return standing.former || standing.restoredFrom
    }
}

/// What the app does once the restored library of a new computer is the open one.
enum RestoreSwapAfterLaunch {
    /// A new computer has no old library to choose about: the restored library is kept at once and sync starts. The hold
    /// is released only here, after the switch, so the placeholder library never syncs; the round that follows sends the
    /// old computer's unpushed rows before anything of its own.
    /// Go back put the old library back, and it keeps the identity that was enrolled for the restore. Rows it had written
    /// under its old id and not yet sent are still sent: the id is recorded in the library, then the old secret is
    /// dropped (only the public id is kept, and no key is needed to send under the open one). `record` writes the id
    /// into the library and says whether it is there. Call before sync starts.
    @MainActor
    static func finishGoBack(root: URL, engine: RestoreSwapEngine, syncState: SyncState, record: (String) async -> Bool) async {
        guard let state = engine.status(root: root), state.kind == .goBack, state.phase == .wentBack,
              let former = syncState.previousDeviceIdentityPublicKey() else { return }
        if await record(former) { syncState.forgetPreviousDeviceIdentity() }
    }

    /// A backup restored over this Mac's own library and kept (#1409): the id the library had before goes on core's
    /// list, so edits to meetings recorded before the restore reach the other devices. Never for a new computer: the
    /// old computer can come back with that id, and rows would be lost. `list` asks core, which checks the same marker
    /// and refuses after a Start fresh. Call before sync starts, at every launch; safe to call again.
    @MainActor
    static func listKeptFormerDevice(root: URL, engine: RestoreSwapEngine, list: () async -> Bool?) async {
        guard keptOverOwnLibrary(engine.status(root: root)) else { return }
        _ = await list()
    }

    /// Whether `state` says a restore over this Mac's own library that was kept.
    static func keptOverOwnLibrary(_ state: RestoreSwapState?) -> Bool {
        state?.kind == .goBack && state?.phase == .kept
    }

    /// A restore over a library that has been switched to (or put back, or undone) has nothing left for the enrolment's
    /// hold to protect: the swap marker pauses sync by itself. The hold is saved, and left set it would keep a library
    /// begun again from ever being seen (#1510). Call at launch, before `adoptLibrary`.
    @MainActor
    static func releaseHoldOfSwitchedRestore(state: RestoreSwapState?, syncState: SyncState) {
        guard let state, state.kind == .goBack, state.phase != .ready else { return }
        syncState.endHoldOfSwitchedRestore()
    }

    @MainActor
    static func finishNewComputer(root: URL, engine: RestoreSwapEngine, keys: DbKeyStore, syncState: SyncState) async {
        guard let state = engine.status(root: root), state.kind == .newComputer, state.phase == .active || state.phase == .kept else { return }
        await syncState.releaseRecoveryHoldAfterSwap()
        if state.phase == .active { _ = engine.act(root: root, now: Date(), .keep) }
        await Task.detached { RestoreSwapLaunch.promoteIfKept(root: root, engine: engine, keys: keys) }.value
    }
}
