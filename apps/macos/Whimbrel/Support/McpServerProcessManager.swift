import AppKit
import Foundation
import OSLog
import Security
import WhimbrelUI

/// Spawns and stops the real `whimbrel-mcp-server` binary (Task 4, `core/mcp-server/src/
/// bin/whimbrel-mcp-server.rs`, bundled into `Contents/Resources` by `project.yml` — see
/// that file's comment next to the `whimbrel-mcp-server` resource entry) as a long-lived
/// child process, driven by the "Enable MCP Server" Settings toggle.
///
/// `enabled` is persisted the same way `MeetingTriggerService.heuristicDetectionEnabled`
/// is: a `didSet`-backed `UserDefaults` write with no side effect of its own. The actual
/// start/stop side effect is wired up separately, in `AppState.init`, via
/// `mcpServerProcess.$enabled.sink` — mirroring exactly how `AppState.init` already wires
/// `meetingTrigger.$heuristicDetectionEnabled` to `meetingHeuristicDetector.start()`/
/// `stop()`. `@Published`'s projected publisher emits the current value immediately on
/// subscribe, so that sink also covers app launch: if the toggle was left on from a
/// previous session, the server resumes automatically, with no extra code needed for
/// that case (same reasoning already documented on the `heuristicDetectionEnabled` sink).
///
/// This is genuinely new precedent for this codebase: the only existing `Process()` uses
/// (`McpNodeLocator.envNodeResolves()`'s `env node --version` probe, `ModelDownloadService`'s
/// `tar` extraction) are one-shot, run-to-completion calls that never outlive the function
/// that spawned them. This one is a real persistent child process, so it needs real
/// termination handling on two distinct paths: an explicit toggle-off (`stop()`, called
/// directly) and a full app quit. For the latter, `Process()` children are NOT killed
/// automatically when their parent exits — left alone they'd be reparented to launchd as
/// orphans — so this observes `NSApplication.willTerminateNotification` (the same
/// notification-based lifecycle hook `PermissionsManager` already uses for
/// `didBecomeActiveNotification`, via its `activationObserver`) and calls `stop()` there.
/// Deliberately passes `queue: nil` (not `.main`, unlike `PermissionsManager`'s observer):
/// per `NotificationCenter.addObserver(forName:object:queue:using:)`'s own documentation,
/// `queue: nil` runs the block *synchronously on the posting thread*, whereas a non-nil
/// queue only *enqueues* it -- asynchronously, with no guarantee it runs before `terminate()`
/// finishes tearing the app down and calls `exit()`. `PermissionsManager`'s `.main` queue is
/// fine for its own use (a display refresh has no ordering requirement against app exit),
/// but that precedent does NOT transfer here: this call has to actually complete, on the
/// main thread, before the app process goes away, to avoid orphaning the child. `terminate()`
/// itself only needs to be *called* before exit (SIGTERM delivery to the child doesn't
/// require this parent process to still be alive), so no `waitUntilExit()` is needed.
@MainActor
final class McpServerProcessManager: ObservableObject {
    @Published private(set) var isRunning = false
    /// The plan the running child was started with (task 11, I3): whether it serves the local endpoint. Nil while none runs.
    @Published private(set) var runningPlan: McpServerPlan?
    /// Set on a failed `start()` (binary missing, `Process.run()` throwing) or an
    /// unexpected exit (the child died on its own, not via our own `stop()`) — surfaced
    /// in Settings the same way `MCPClientsSettingsPane.errorMessage` already is.
    @Published private(set) var lastError: String?
    @Published var enabled: Bool {
        didSet { UserDefaults.standard.set(enabled, forKey: Self.enabledDefaultsKey) }
    }
    /// The running child's admin channel (MCP relay, task 11): the loopback port it printed as
    /// `WHIMBREL_ADMIN_PORT=<n>`, and the 32-byte secret this launch wrote to its stdin. Nil until
    /// the port line arrives and after the child stops. `McpRelayController` talks to it.
    @Published private(set) var admin: McpAdminEndpoint?
    /// This launch's admin secret. Never logged, never in argv or the environment.
    private var adminSecret: Data?

    private static let enabledDefaultsKey = "com.mpointer.kestrel.mcpServerEnabled"

    private let log = Logger(subsystem: "com.mpointer.kestrel", category: "mcp-server-process")
    private var process: Process?
    private var terminationObserver: NSObjectProtocol?
    /// The database key the server needs when the store is encrypted (X4); nil while it is
    /// plain. Sent on the child's stdin at launch, never in argv or the environment.
    var databaseKey: () -> Data? = { CoreMemoryStore.databaseKey }

    init() {
        enabled = UserDefaults.standard.bool(forKey: Self.enabledDefaultsKey)
        terminationObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.stop()
            }
        }
    }

    deinit {
        if let terminationObserver {
            NotificationCenter.default.removeObserver(terminationObserver)
        }
    }

    /// Starts the child for `plan`. Without the local endpoint ("Enable MCP Server" off, cloud apps on) it gets
    /// `--no-local-endpoint`, so 127.0.0.1:4319 stays closed and only the admin channel and the relay run.
    func start(_ plan: McpServerPlan = McpServerPlan(localEnabled: true, cloudAppsEnabled: false)) {
        guard process == nil, plan.runs else { return }
        guard let binaryURL = Bundle.main.url(forResource: "whimbrel-mcp-server", withExtension: nil) else {
            lastError = "MCP server binary not found in the app bundle."
            log.error("whimbrel-mcp-server binary not found in Bundle.main resources")
            return
        }
        reapStaleInstance()
        let task = Process()
        task.executableURL = binaryURL
        task.arguments = ["--db", SpikePaths.database.path] + (EmbeddingModelLocator.modelsDirectoryPath().map { ["--models", $0] } ?? [])
            + [Self.adminFlag] + (plan.closesLocalEndpoint ? [Self.noLocalEndpointFlag] : [])
        let secret = Self.newAdminSecret()
        adminSecret = secret
        admin = nil
        // The admin port arrives as one stdout line. The pipe is read for the child's whole life, so it never fills.
        let stdout = Pipe()
        task.standardOutput = stdout
        let reader = McpAdminPortReader { [weak self] port in
            DispatchQueue.main.async {
                guard let self, self.process === task, let secret = self.adminSecret else { return }
                self.admin = McpAdminEndpoint(port: port, secret: secret)
            }
        }
        stdout.fileHandleForReading.readabilityHandler = { handle in
            let data = handle.availableData
            if data.isEmpty {
                handle.readabilityHandler = nil
                return
            }
            reader.feed(data)
        }
        task.terminationHandler = { [weak self] finishedProcess in
            DispatchQueue.main.async {
                guard let self else { return }
                // If `self.process` is still set here, this fired because the child
                // exited on its own (crash, bind failure, etc.) rather than because our
                // own `stop()` already cleared it below -- surface that distinctly rather
                // than silently leaving the toggle showing "on" for a server that's
                // actually gone.
                // Only this child's own exit counts: after a restart the old child's handler fires while the new one runs.
                guard self.process === finishedProcess else { return }
                if finishedProcess.terminationStatus != 0 {
                    self.lastError = "MCP server exited unexpectedly (status \(finishedProcess.terminationStatus))."
                    self.log.error("whimbrel-mcp-server exited unexpectedly with status \(finishedProcess.terminationStatus)")
                }
                self.admin = nil
                self.adminSecret = nil
                self.isRunning = false
                self.runningPlan = nil
                self.process = nil
            }
        }
        do {
            try Self.launch(task, sendingKey: databaseKey(), adminSecret: secret)
            process = task
            isRunning = true
            runningPlan = plan
            lastError = nil
        } catch {
            lastError = String(localized: "Failed to start the MCP server: \(error.localizedDescription)")
            log.error("Failed to start whimbrel-mcp-server: \(error.localizedDescription, privacy: .public)")
        }
    }

    enum LaunchError: Error {
        case keyNotThirtyTwoBytes
        case adminSecretNotThirtyTwoBytes
    }

    /// Turns on the admin channel; the child then reads the secret from stdin after the key.
    nonisolated static let adminFlag = "--admin-secret-on-stdin"
    /// Keeps 127.0.0.1:4319 closed while only cloud apps need the server (task 11, I3); the admin channel and the relay
    /// keep working. Only valid with `adminFlag`.
    nonisolated static let noLocalEndpointFlag = "--no-local-endpoint"

    /// 32 random bytes for one launch.
    nonisolated static func newAdminSecret() -> Data {
        var bytes = [UInt8](repeating: 0, count: 32)
        if SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) != errSecSuccess {
            var rng = SystemRandomNumberGenerator()
            bytes = (0..<32).map { _ in UInt8.random(in: .min ... .max, using: &rng) }
        }
        return Data(bytes)
    }

    /// Runs `task` with a fresh stdin pipe carrying `key` (32 bytes, X4 design 3.2), then
    /// closes it, so the child reads the key and then end of input; without a key the child
    /// sees end of input at once (`whimbrel-mcp-server` only reads stdin for an encrypted
    /// database). The key is written into the pipe before the child exists: 32 bytes fit in
    /// the pipe buffer, and with the read end still open here the write can never raise
    /// SIGPIPE, even if the child exits at once. Never put the key in `arguments` or
    /// `environment`.
    ///
    /// With `adminSecret` (32 bytes, task 11) the secret follows the key on the same pipe, in the order the binary reads
    /// them: the key first (only when there is one), then the secret. 64 bytes still fit in the pipe buffer.
    nonisolated static func launch(_ task: Process, sendingKey key: Data?, adminSecret: Data? = nil) throws {
        if let key, key.count != 32 { throw LaunchError.keyNotThirtyTwoBytes }
        if let adminSecret, adminSecret.count != 32 { throw LaunchError.adminSecretNotThirtyTwoBytes }
        let stdin = Pipe()
        task.standardInput = stdin
        defer { try? stdin.fileHandleForWriting.close() }
        if let key { try stdin.fileHandleForWriting.write(contentsOf: key) }
        if let adminSecret { try stdin.fileHandleForWriting.write(contentsOf: adminSecret) }
        try task.run()
    }

    /// The running server's process id (a restart waits for it to exit, X4).
    var processIdentifier: Int32? { process?.processIdentifier }

    func stop() {
        guard let process else { return }
        // The relay tunnel closes cleanly before the child goes (task 11): DELETE /admin/relay first, waiting at most a
        // second. This also runs on the synchronous app-quit path, so the wait is bounded and off the main queue's work.
        if let admin { McpAdminClient(endpoint: admin).stopRelayBlocking(timeout: 1) }
        process.terminate()
        self.process = nil
        admin = nil
        adminSecret = nil
        isRunning = false
        runningPlan = nil
    }

    /// Stops a child started with other flags and starts it again for `plan` (toggling the local endpoint while cloud apps
    /// are on). `start` reaps the old child first, waiting up to a second, so the local port is free again.
    func restart(_ plan: McpServerPlan) {
        stop()
        start(plan)
    }

    /// A prior run can leave an orphaned `whimbrel-mcp-server` behind if the app was
    /// killed non-gracefully -- Xcode's Stop button sends SIGKILL directly, which skips
    /// `willTerminateNotification` and the `stop()` call it triggers above -- and that
    /// orphan keeps holding `LISTEN_ADDR`, so every subsequent `start()` fails with
    /// `AddrInUse`. `self.process` is guaranteed nil by the time this runs (guarded in
    /// `start()`), so any process still named exactly "whimbrel-mcp-server" here is
    /// necessarily a stray, not ours -- safe to reap unconditionally before binding a
    /// fresh one. `pkill`/`pgrep -x` only ever runs synchronously and briefly (this is
    /// the rare stale-orphan path; the common case is `pkill` exiting 1 instantly with
    /// nothing to reap), matching the blocking `waitUntilExit()` style already used by
    /// `McpNodeLocator`'s one-shot `Process()` calls.
    private func reapStaleInstance() {
        let pkill = Process()
        pkill.executableURL = URL(fileURLWithPath: "/usr/bin/pkill")
        pkill.arguments = ["-x", "whimbrel-mcp-server"]
        pkill.standardOutput = FileHandle.nullDevice
        pkill.standardError = FileHandle.nullDevice
        guard (try? pkill.run()) != nil else { return }
        pkill.waitUntilExit()
        guard pkill.terminationStatus == 0 else { return }

        for _ in 0..<20 where isStaleInstanceStillRunning() {
            Thread.sleep(forTimeInterval: 0.05)
        }
    }

    private func isStaleInstanceStillRunning() -> Bool {
        let pgrep = Process()
        pgrep.executableURL = URL(fileURLWithPath: "/usr/bin/pgrep")
        pgrep.arguments = ["-x", "whimbrel-mcp-server"]
        pgrep.standardOutput = FileHandle.nullDevice
        pgrep.standardError = FileHandle.nullDevice
        guard (try? pgrep.run()) != nil else { return false }
        pgrep.waitUntilExit()
        return pgrep.terminationStatus == 0
    }
}

/// Where the running server's admin channel listens, and the secret it wants. Printing it shows nothing.
struct McpAdminEndpoint: Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    let port: UInt16
    let secret: Data
    var description: String { "McpAdminEndpoint(port: \(port), secret: <redacted>)" }
    var debugDescription: String { description }
    /// `Admin <64 hex>`, as `mcp_server::admin` checks it.
    var authorization: String { "Admin " + secret.map { String(format: "%02x", $0) }.joined() }
}

/// Collects the child's stdout into lines and reports the first `WHIMBREL_ADMIN_PORT=<n>`. Other lines are dropped (the
/// server prints only its port and a "listening" line). Called on the pipe's own queue, one chunk at a time.
final class McpAdminPortReader: @unchecked Sendable {
    private let lock = NSLock()
    private var buffer = Data()
    private var found = false
    private let onPort: @Sendable (UInt16) -> Void

    init(onPort: @escaping @Sendable (UInt16) -> Void) { self.onPort = onPort }

    func feed(_ data: Data) {
        lock.lock()
        defer { lock.unlock() }
        guard !found else { return }
        buffer.append(data)
        while let newline = buffer.firstIndex(of: 0x0A) {
            let line = String(decoding: buffer[buffer.startIndex..<newline], as: UTF8.self)
            buffer.removeSubrange(buffer.startIndex...newline)
            if let port = Self.port(in: line) {
                found = true
                buffer.removeAll()
                onPort(port)
                return
            }
        }
        // A line that never ends is not the port line; do not keep it.
        if buffer.count > 4096 { buffer.removeAll() }
    }

    /// The port in `WHIMBREL_ADMIN_PORT=<n>`, or nil for any other line.
    static func port(in line: String) -> UInt16? {
        let prefix = "WHIMBREL_ADMIN_PORT="
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix(prefix), let port = UInt16(trimmed.dropFirst(prefix.count)), port > 0 else { return nil }
        return port
    }
}
