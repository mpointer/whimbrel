import Foundation

/// Where this Mac stands against the one device chosen to run Away Mode.
enum AwayDeviceRole: Equatable {
    case unset, this, other(String)
}

enum AwayEnableDecision: Equatable {
    case claim
    case askToMove(fromDeviceId: String)
    case alreadyThis
}

enum AwayDevice {
    /// An empty `approved` list has not loaded yet, so it keeps the current answer; a loaded list
    /// that no longer names the chosen device means that device was removed, so the choice is unset.
    static func role(awayId: String, ownId: String, approved: Set<String>) -> AwayDeviceRole {
        let away = awayId.trimmingCharacters(in: .whitespacesAndNewlines)
        if away.isEmpty { return .unset }
        if away == ownId { return .this }
        if approved.isEmpty || approved.contains(away) { return .other(away) }
        return .unset
    }

    /// Whether Away Mode runs on this Mac. A Mac not enrolled in sync has no other device to defer to,
    /// so it runs as it did before the Away device existed. An enrolled one runs as the Away device, and
    /// also while no device holds the choice (today's behavior until the claim settles); never while
    /// another device holds it. Never on a Mac removed from sync (#1328): it can't see the other devices'
    /// choice or marks any more, and they no longer count it, so another Mac may hold the choice now.
    static func runsHere(enabled: Bool, enrolled: Bool, role: AwayDeviceRole, removed: Bool = false) -> Bool {
        enabled && !removed && (!enrolled || role == .this || role == .unset)
    }

    /// Whether this Mac writes an "attending" marker when the user is in a meeting here. Never on a Mac
    /// that runs Away Mode itself: its own Away join would mark the meeting and then stand aside for it.
    static func writesAttendingMark(runsHere: Bool, role: AwayDeviceRole) -> Bool {
        !runsHere && role != .this
    }

    /// The automatic claim: an enabled Mac takes the unset choice, but only after a settings round
    /// has completed this launch, so it never claims over a choice it has not pulled yet.
    /// Never on a Mac removed from sync: its claim could not reach the other devices.
    static func shouldClaim(enabled: Bool, roundCompleted: Bool, role: AwayDeviceRole, removed: Bool = false) -> Bool {
        enabled && !removed && roundCompleted && role == .unset
    }

    /// The "Don't join this one for me" item shows when this Mac is enrolled in sync and Away Mode is in
    /// use on some device (this one or another). A lone Mac has no other device to skip on.
    static func showsSkip(enrolled: Bool, role: AwayDeviceRole) -> Bool {
        enrolled && role != .unset
    }

    /// The meeting alert offers it only off the Away device: on the Away device the prompt appears
    /// only after it stood aside.
    static func showsSkipInAlert(enrolled: Bool, role: AwayDeviceRole) -> Bool {
        if enrolled, case .other = role { return true }
        return false
    }

    /// The menu item's words: the skip, or its undo.
    static func skipTitle(skipped: Bool) -> String {
        skipped ? String(localized: "Let Away Mode join this one") : String(localized: "Don't join this one for me")
    }

    /// A meeting that has not ended. A synced one has no real end (its end is a default), so it counts
    /// until two hours after its start, as `AwayAttendingWriter` does.
    static func skipOffered(start: Date, end: Date, synced: Bool, now: Date) -> Bool {
        now < (synced ? start.addingTimeInterval(AwayAttendingWriter.syncedLength) : end)
    }

    /// Turning Away Mode on from Settings on an enrolled Mac that has not completed a settings round this
    /// launch: pull the current choice first.
    static func pullsBeforeEnable(enrolled: Bool, roundCompleted: Bool) -> Bool {
        enrolled && !roundCompleted
    }

    /// What turning Away Mode on needs first; nil just turns it on. Not enrolled: nil. Enrolled with no round
    /// completed (the pull failed): never a claim over a choice not seen yet; it turns on and runs here
    /// meanwhile, and the automatic claim follows the first good round (`shouldClaim`).
    static func enableDecision(enrolled: Bool, roundCompleted: Bool, awayId: String, ownId: String,
                               approved: Set<String>) -> AwayEnableDecision? {
        guard enrolled else { return nil }
        let decision = onEnable(awayId: awayId, ownId: ownId, approved: approved)
        if decision == .claim, !roundCompleted { return nil }
        return decision
    }

    static func onEnable(awayId: String, ownId: String, approved: Set<String>) -> AwayEnableDecision {
        switch role(awayId: awayId, ownId: ownId, approved: approved) {
        case .unset: return .claim
        case .this: return .alreadyThis
        case let .other(id): return .askToMove(fromDeviceId: id)
        }
    }
}

/// The Away device choice and the per-device presence lists, shared through settings sync
/// (docs/superpowers/specs/2026-12-11-away-mode-multi-device-design.md). Each device writes
/// only its own `away.attending.<id>` / `away.skip.<id>` keys; other devices' keys are read-only here.
@MainActor
final class AwaySyncSettings: ObservableObject {
    nonisolated static let deviceKey = "away.deviceId"
    nonisolated static let setByKey = "away.deviceId.setBy"
    private static let deviceDefaultsKey = "com.mpointer.kestrel.awayDeviceId"
    private static let setByDefaultsKey = "com.mpointer.kestrel.awayDeviceSetBy"
    private static let marksDefaultsKey = "com.mpointer.kestrel.awayOwnMarks"
    private static let skipsDefaultsKey = "com.mpointer.kestrel.awayOwnSkips"
    private static let remoteDefaultsKey = "com.mpointer.kestrel.awayRemote"
    private let defaults: UserDefaults

    @Published private(set) var deviceId: String {
        didSet {
            defaults.set(deviceId, forKey: Self.deviceDefaultsKey)
            SettingsFieldTimestamps.touch(Self.deviceKey)
        }
    }

    @Published private(set) var setBy: String {
        didSet {
            defaults.set(setBy, forKey: Self.setByDefaultsKey)
            SettingsFieldTimestamps.touch(Self.setByKey)
        }
    }

    @Published private(set) var ownMarks: String {
        didSet { defaults.set(ownMarks, forKey: Self.marksDefaultsKey) }
    }

    @Published private(set) var ownSkips: String {
        didSet { defaults.set(ownSkips, forKey: Self.skipsDefaultsKey) }
    }

    /// Other devices' `away.attending.*` / `away.skip.*` values by full key; kept across launches.
    @Published private(set) var remote: [String: String] {
        didSet { defaults.set(remote, forKey: Self.remoteDefaultsKey) }
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        deviceId = defaults.string(forKey: Self.deviceDefaultsKey) ?? ""
        setBy = defaults.string(forKey: Self.setByDefaultsKey) ?? ""
        ownMarks = defaults.string(forKey: Self.marksDefaultsKey) ?? "[]"
        ownSkips = defaults.string(forKey: Self.skipsDefaultsKey) ?? "[]"
        remote = defaults.dictionary(forKey: Self.remoteDefaultsKey) as? [String: String] ?? [:]
    }

    /// Makes this device the Away device and records that it chose.
    func claim(by ownId: String) {
        deviceId = ownId
        setBy = ownId
    }

    func addMark(_ mark: AwayMark, ownId: String, nowMs: Int64) {
        ownMarks = AwayPresence.adding(mark, to: ownMarks, nowMs: nowMs)
        SettingsFieldTimestamps.touch(AwayPresence.attendingPrefix + ownId)
    }

    func setSkip(_ skip: AwaySkip, ownId: String, nowMs: Int64) {
        ownSkips = AwayPresence.adding(skip, to: ownSkips, nowMs: nowMs)
        SettingsFieldTimestamps.touch(AwayPresence.skipPrefix + ownId)
    }

    /// Flips the skip for one meeting and returns the new state (true: Away Mode stands aside).
    /// The undo is a newer record, so it also undoes a skip another device set.
    @discardableResult
    func toggleSkip(title: String, startMs: Int64, ownId: String, nowMs: Int64) -> Bool {
        let skip = !isSkipped(title: title, startMs: startMs, ownId: ownId, nowMs: nowMs)
        setSkip(AwaySkip(title: title, startMs: startMs, setAtMs: nowMs, skip: skip), ownId: ownId, nowMs: nowMs)
        return skip
    }

    /// What this device pushes: the choice and its own two lists, never another device's keys.
    func syncValues(ownId: String) -> [(String, String)] {
        [
            (Self.deviceKey, deviceId),
            (Self.setByKey, setBy),
            (AwayPresence.attendingPrefix + ownId, ownMarks),
            (AwayPresence.skipPrefix + ownId, ownSkips),
        ]
    }

    /// True only when a value was assigned; the caller stamps the pulled timestamp on true.
    func apply(fieldKey: String, value: String, ownId: String) -> Bool {
        switch fieldKey {
        case Self.deviceKey: deviceId = value
        case Self.setByKey: setBy = value
        case AwayPresence.attendingPrefix + ownId: ownMarks = value
        case AwayPresence.skipPrefix + ownId: ownSkips = value
        default:
            guard fieldKey.hasPrefix(AwayPresence.attendingPrefix) || fieldKey.hasPrefix(AwayPresence.skipPrefix) else {
                return false
            }
            remote[fieldKey] = value
        }
        return true
    }

    private func lists(ownId: String, prefix: String, own: String) -> [String] {
        [own] + remote.filter { $0.key.hasPrefix(prefix) && $0.key != prefix + ownId }.map(\.value)
    }

    /// The Away run's check. Other devices' markers and every skip (this device's too) count; this
    /// device's own markers never do, so an Away join that marked its own meeting never stands aside for itself.
    func standAside(title: String, startMs: Int64, ownId: String, nowMs: Int64) -> AwayStandAside? {
        AwayPresence.standAside(
            title: title, startMs: startMs,
            attending: remote.filter { $0.key.hasPrefix(AwayPresence.attendingPrefix) && $0.key != AwayPresence.attendingPrefix + ownId }.map(\.value),
            skips: lists(ownId: ownId, prefix: AwayPresence.skipPrefix, own: ownSkips),
            nowMs: nowMs
        )
    }

    /// Skip lists only: a mark on another device never makes this true.
    func isSkipped(title: String, startMs: Int64, ownId: String, nowMs: Int64) -> Bool {
        AwayPresence.standAside(
            title: title, startMs: startMs, attending: [],
            skips: lists(ownId: ownId, prefix: AwayPresence.skipPrefix, own: ownSkips),
            nowMs: nowMs
        ) == .skipped
    }
}
