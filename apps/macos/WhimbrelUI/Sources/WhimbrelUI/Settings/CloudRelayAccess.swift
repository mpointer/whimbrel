import Foundation

/// Whether the Worker lets this account use cloud apps at all (its `MCP_RELAY_EMAILS` allow-list), as last heard. Phase 1
/// is for allow-listed accounts only, so the card stays hidden and the relay never runs until the Worker has said yes.
/// The answer is kept in UserDefaults (under a key the app owns), so a relaunch shows the card at once without waiting for
/// the Worker.
public struct CloudRelayAccess: Equatable, Sendable {
    /// The error code the Worker's refusal comes back as (`whimbrel_mcp_relay_*`).
    public static let notEnabledCode = "relay_not_enabled"

    /// nil until the first answer.
    public var allowed: Bool?

    public init(allowed: Bool? = nil) {
        self.allowed = allowed
    }

    public static func load(_ defaults: UserDefaults, key: String) -> CloudRelayAccess {
        CloudRelayAccess(allowed: defaults.object(forKey: key) as? Bool)
    }

    public func save(_ defaults: UserDefaults, key: String) {
        if let allowed {
            defaults.set(allowed, forKey: key)
        } else {
            defaults.removeObject(forKey: key)
        }
    }

    /// The card shows only once the Worker said yes.
    public var showsCard: Bool { allowed == true }

    /// The relay runs only while the switch is on and the Worker said yes.
    public func runs(switchOn: Bool) -> Bool { switchOn && allowed == true }

    /// A status answer: `{"enabled": Bool}` sets the answer.
    public mutating func apply(enabled: Bool) {
        allowed = enabled
    }

    /// A failed call. Only the Worker's own refusal is an answer (no); any other failure leaves the last answer as it was.
    /// Returns true when it was the refusal.
    @discardableResult
    public mutating func apply(errorCode: String) -> Bool {
        guard errorCode == Self.notEnabledCode else { return false }
        allowed = false
        return true
    }
}

/// When the next "may this account use cloud apps" check is due. It runs only while the plan includes cloud apps, at once
/// when that turns true, and at once after each launch (this lives in memory only). After an answer (yes, or
/// relay_not_enabled) it waits an hour; after a Worker with no relay routes (404) a day; after any other failure (offline,
/// not signed in, a device not approved) 10 minutes; with no credentials yet, a minute.
public struct CloudRelayAccessSchedule: Equatable, Sendable {
    public enum Outcome: Equatable, Sendable {
        case answered, notFound, failed, noCredentials
    }

    public static let afterAnswer: TimeInterval = 60 * 60
    public static let afterNotFound: TimeInterval = 24 * 60 * 60
    public static let afterFailure: TimeInterval = 10 * 60
    public static let afterNoCredentials: TimeInterval = 60
    /// The FFI code for a Worker without the relay routes.
    public static let notFoundCode = "not_found"

    public private(set) var next = Date.distantPast
    public private(set) var onPlan = false

    public init() {}

    public func isDue(_ now: Date) -> Bool { onPlan && now >= next }

    /// The plan changed. Turning on makes a check due at once.
    public mutating func setOnPlan(_ value: Bool) {
        if value && !onPlan { next = .distantPast }
        onPlan = value
    }

    public mutating func record(_ outcome: Outcome, now: Date) {
        let wait: TimeInterval
        switch outcome {
        case .answered: wait = Self.afterAnswer
        case .notFound: wait = Self.afterNotFound
        case .failed: wait = Self.afterFailure
        case .noCredentials: wait = Self.afterNoCredentials
        }
        next = now.addingTimeInterval(wait)
    }

    /// The outcome of a failed status call, from its error code.
    public static func outcome(errorCode: String) -> Outcome {
        errorCode == notFoundCode ? .notFound : .failed
    }
}

/// When the next label, ticket and certificate round is due, on the wall clock. A wake from sleep makes it due at once,
/// so a tunnel that died while the Mac slept is replaced on the next tick and not after the rest of the ticket's hour. A
/// wake during a round is kept and applied when that round ends.
public struct CloudRelaySchedule: Equatable, Sendable {
    public private(set) var next = Date.distantPast
    public private(set) var running = false
    private var wokeWhileRunning = false

    public init() {}

    public func isDue(_ now: Date) -> Bool { !running && now >= next }

    public mutating func begin() {
        running = true
        wokeWhileRunning = false
    }

    /// The round ended; the next one is `wait` from `now`, or at once when the Mac woke meanwhile.
    public mutating func end(now: Date, wait: TimeInterval) {
        next = wokeWhileRunning ? .distantPast : now.addingTimeInterval(wait)
        running = false
        wokeWhileRunning = false
    }

    /// The Mac woke from sleep.
    public mutating func wake() {
        if running {
            wokeWhileRunning = true
        } else {
            next = .distantPast
        }
    }
}

/// One certificate issuance at a time. A second request for the same key while one runs waits for that one and gets its
/// result; a request for another key waits for the running one to end, then runs its own. The running task belongs to
/// this object, not to the caller, so it survives the caller's task being cancelled (a server restart mid-issuance), and
/// the next bring-up joins it instead of starting a second ACME order for the same name.
@MainActor
public final class CloudRelaySingleFlight<Key: Equatable & Sendable, Value: Sendable> {
    private var current: (key: Key, task: Task<Value, Never>)?

    public init() {}

    public var isRunning: Bool { current != nil }

    public func run(_ key: Key, _ operation: @escaping @Sendable () async -> Value) async -> Value {
        while let running = current {
            if running.key == key { return await running.task.value }
            _ = await running.task.value
            if current?.task == running.task { current = nil }
        }
        let task = Task.detached(operation: operation)
        current = (key, task)
        let value = await task.value
        if current?.task == task { current = nil }
        return value
    }
}

/// Whether the certificate in the Keychain can be used. It must name this label and come from the ACME directory in use:
/// a Let's Encrypt staging certificate is never served once the app uses production (claude.ai would refuse it). A
/// certificate saved before the directory was recorded has none, so it is issued again once.
public enum CloudRelayCertificateRule {
    /// Good for more than `renewBefore`, with this directory recorded: no new issuance this round.
    public static func reusable(
        certLabel: String, certDirectory: String?, notAfterUnix: Int64, label: String, directory: String, nowUnix: Int64, renewBefore: TimeInterval
    ) -> Bool {
        certLabel == label && certDirectory == directory && Double(notAfterUnix - nowUnix) > renewBefore
    }

    /// Can be served at all (after a failed renewal, until it expires). A certificate with no directory recorded was saved
    /// before the directory was kept; it is still served while the app uses `untaggedDirectory` (production Let's Encrypt,
    /// which every such certificate came from unless a developer set staging), so a failed forced re-issue does not take the
    /// relay down. `reusable` still says no for it, so the re-issue is tried again on the next round.
    public static func usable(
        certLabel: String, certDirectory: String?, notAfterUnix: Int64, label: String, directory: String, nowUnix: Int64, untaggedDirectory: String
    ) -> Bool {
        let sameDirectory = certDirectory == directory || (certDirectory == nil && directory == untaggedDirectory)
        return certLabel == label && sameDirectory && notAfterUnix > nowUnix
    }
}
