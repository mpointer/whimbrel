import Foundation

/// What the MCP server child needs for the two switches. "Enable MCP Server" opens the local endpoint
/// (127.0.0.1:4319); cloud apps need the server too, but alone they keep the local endpoint closed (Mike, 2026-12-16), so
/// turning on cloud apps never reopens a local server the user turned off.
public struct McpServerPlan: Equatable, Sendable {
    /// The child runs at all.
    public var runs: Bool
    /// The child serves the local MCP endpoint.
    public var localEndpoint: Bool

    public init(localEnabled: Bool, cloudAppsEnabled: Bool) {
        runs = localEnabled || cloudAppsEnabled
        localEndpoint = localEnabled
    }

    /// The child must be told to keep the local endpoint closed (`--no-local-endpoint`, which the app passes).
    public var closesLocalEndpoint: Bool { runs && !localEndpoint }

    /// A running child started with other flags must be restarted to match.
    public static func needsRestart(running: McpServerPlan?, wanted: McpServerPlan) -> Bool {
        guard let running, wanted.runs else { return false }
        return running.localEndpoint != wanted.localEndpoint
    }

    /// The MCP card says "Running at …" only while a running child serves the local endpoint.
    public static func showsLocalAddress(running: McpServerPlan?) -> Bool {
        running?.localEndpoint == true
    }
}
