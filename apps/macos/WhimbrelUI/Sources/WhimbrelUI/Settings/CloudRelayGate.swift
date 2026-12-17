import Foundation

/// Keeps a relay bring-up from outliving the switch. Turning the cloud apps switch off, or a new admin endpoint, calls
/// `invalidate()`. A bring-up captures the generation when it starts and checks it, with the switch and its task's
/// cancellation, right before each call that changes the relay and again after it returns. A PUT that lands after the
/// switch went off is withdrawn with a DELETE, so the relay never stays up once the switch is off.
@MainActor
public final class CloudRelayGate {
    public private(set) var generation: UInt64 = 0

    public init() {}

    /// The switch went off or the admin endpoint changed: every bring-up in flight is stale.
    public func invalidate() { generation &+= 1 }

    /// True while a bring-up that started at `generation` may still change the relay.
    public func isCurrent(_ started: UInt64, enabled: Bool) -> Bool {
        started == generation && enabled && !Task.isCancelled
    }

    /// Runs `change` only if the bring-up is still current. If it went stale while `change` was in flight, runs
    /// `withdraw` (also when `change` threw) and returns nil, so the caller records nothing.
    public func perform<Value>(
        started: UInt64, enabled: () -> Bool, _ change: () async throws -> Value, withdraw: () async -> Void
    ) async throws -> Value? {
        guard isCurrent(started, enabled: enabled()) else { return nil }
        let value: Value
        do {
            value = try await change()
        } catch {
            // A PUT that timed out may still have reached the server.
            if !isCurrent(started, enabled: enabled()) { await withdraw() }
            throw error
        }
        guard isCurrent(started, enabled: enabled()) else {
            await withdraw()
            return nil
        }
        return value
    }
}
