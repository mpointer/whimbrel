import AppKit
import Foundation
import OSLog
import Security
import SwiftUI
import UserNotifications
import WhimbrelUI

// "Use from claude.ai and other cloud apps (Plus)" (MCP relay, docs/superpowers/specs/2026-12-15-mcp-relay-design.md, task
// 11). The app, not whimbrel-mcp-server, talks to the Worker (only the app can refresh the Google ID token): it gets this
// Mac's label and a tunnel ticket, issues the certificate for <label>.mcp.whimbrelapp.com, keeps the key in the Keychain,
// and hands all of it to the running server over its admin channel (`PUT /admin/relay`). It opens and answers the pairing
// window ("Add a cloud app" and the Allow prompt), and reads the approved apps and recent requests for the card.
//
// Nothing here logs or prints a token, the ticket, the private key or the admin secret.

/// The card's word for where the relay stands.
typealias RelayStatus = CloudRelayStatus

// MARK: Admin channel shapes (core/mcp-server/src/admin.rs)

/// A sign-in waiting in the open pairing window: what the Allow prompt shows, and no more. There is no code: the user
/// types the one their browser shows, and the server checks it.
struct PendingAuth: Decodable, Equatable, Identifiable {
    /// A string: the server's u64 does not fit a JavaScript number.
    let id: String
    let clientName: String
    let redirectHost: String
    let knownHost: Bool
    let othersPending: Bool
    let expiresAtUnix: Int64

    enum CodingKeys: String, CodingKey {
        case id
        case clientName = "client_name"
        case redirectHost = "redirect_host"
        case knownHost = "known_host"
        case othersPending = "others_pending"
        case expiresAtUnix = "expires_at_unix"
    }
}

struct McpPairingState: Decodable, Equatable {
    let openUntilUnix: Int64?
    let pending: [PendingAuth]

    enum CodingKeys: String, CodingKey {
        case openUntilUnix = "open_until_unix"
        case pending
    }
}

/// `GET /admin/relay`: `{status: {state, reason?}, address, expires_at_unix_ms}`.
struct McpRelayView: Decodable, Equatable {
    struct Status: Decodable, Equatable {
        let state: String
    }
    let status: Status
    let address: String?
    let expiresAtUnixMs: Int64?

    enum CodingKeys: String, CodingKey {
        case status, address
        case expiresAtUnixMs = "expires_at_unix_ms"
    }
}

/// One recent cloud request: when, who and which tool. There is no field for arguments.
struct McpRemoteCall: Decodable, Equatable {
    let atUnixMs: Int64
    let clientName: String
    let tool: String

    enum CodingKeys: String, CodingKey {
        case atUnixMs = "at_unix_ms"
        case clientName = "client_name"
        case tool
    }
}

enum McpAdminError: Error, Equatable {
    case status(Int)
    case unreadable
}

/// The running server's admin channel on `127.0.0.1:<port>`. Every request carries `Authorization: Admin <hex>` and no
/// `Origin` (the server refuses one); `Host` is the loopback address URLSession puts there.
struct McpAdminClient {
    let endpoint: McpAdminEndpoint

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.httpShouldSetCookies = false
        config.connectionProxyDictionary = [:]
        config.timeoutIntervalForRequest = 15
        return URLSession(configuration: config)
    }()

    private func request(_ method: String, _ path: String, body: Data? = nil) -> URLRequest {
        var request = URLRequest(url: URL(string: "http://127.0.0.1:\(endpoint.port)\(path)")!)
        request.httpMethod = method
        request.setValue(endpoint.authorization, forHTTPHeaderField: "Authorization")
        request.cachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    private func send(_ method: String, _ path: String, body: Data? = nil) async throws -> Data {
        let (status, data) = try await sendAny(method, path, body: body)
        guard (200..<300).contains(status) else { throw McpAdminError.status(status) }
        return data
    }

    /// The status and the body, whatever the status.
    private func sendAny(_ method: String, _ path: String, body: Data? = nil) async throws -> (Int, Data) {
        let (data, response) = try await Self.session.data(for: request(method, path, body: body))
        guard let http = response as? HTTPURLResponse else { throw McpAdminError.unreadable }
        return (http.statusCode, data)
    }

    private func decode<T: Decodable>(_ type: T.Type, _ data: Data) throws -> T {
        guard let value = try? JSONDecoder().decode(T.self, from: data) else { throw McpAdminError.unreadable }
        return value
    }

    /// Starts the tunnel, or updates it (same label). The body holds the private key and the ticket.
    func putRelay(_ body: Data) async throws -> McpRelayView { try decode(McpRelayView.self, await send("PUT", "/admin/relay", body: body)) }
    func deleteRelay() async throws { _ = try await send("DELETE", "/admin/relay") }
    func relay() async throws -> McpRelayView { try decode(McpRelayView.self, await send("GET", "/admin/relay")) }
    func pairing() async throws -> McpPairingState { try decode(McpPairingState.self, await send("GET", "/admin/pairing")) }
    func openPairing() async throws -> McpPairingState { try decode(McpPairingState.self, await send("POST", "/admin/pairing/open")) }
    func cancelPairing() async throws -> McpPairingState { try decode(McpPairingState.self, await send("POST", "/admin/pairing/cancel")) }

    /// Phase 1 is read only: the server grants `read` whatever is sent, and the app asks for nothing more. Allow carries the
    /// code the user typed; the server checks it and answers `result` (wrong_code, too_many_tries, ...) with a 4xx status
    /// too, so the body is read whatever the status. The pairing state comes back with allowed and denied.
    func decide(id: String, decision: CloudAppDecision) async -> (CloudAppDecideResult, McpPairingState?) {
        var fields: [String: Any] = ["id": id, "scopes": ["read"]]
        switch decision {
        case .allow(let code):
            fields["allow"] = true
            fields["code"] = code
        case .deny:
            fields["allow"] = false
        }
        guard let body = try? JSONSerialization.data(withJSONObject: fields),
              let response = try? await sendAny("POST", "/admin/pairing/decide", body: body) else { return (.failed, nil) }
        let data = response.1
        return (CloudAppDecideResult.from(body: data), try? JSONDecoder().decode(McpPairingState.self, from: data))
    }

    func remoteCalls(limit: Int) async throws -> [McpRemoteCall] {
        try decode([McpRemoteCall].self, await send("GET", "/admin/remote-calls?limit=\(limit)"))
    }

    /// `DELETE /admin/relay`, waiting at most `timeout` seconds: the tunnel closes cleanly before the child is stopped. Runs
    /// on the app-quit path too, so it never waits longer and never needs the main queue (the session answers on its own).
    func stopRelayBlocking(timeout: TimeInterval) {
        var delete = self.request("DELETE", "/admin/relay")
        delete.timeoutInterval = timeout
        let done = DispatchSemaphore(value: 0)
        let task = Self.session.dataTask(with: delete) { _, _, _ in done.signal() }
        task.resume()
        if done.wait(timeout: .now() + timeout) == .timedOut { task.cancel() }
    }
}

// MARK: Worker calls (core/ffi whimbrel_mcp_relay_*)

/// What a relay call to the Worker needs, passed for one call and never kept. Printing it shows nothing.
/// `deviceSecretKey` is this Mac's sync device secret: core uses it to answer the Worker's device challenge and never
/// sends it.
struct McpRelayCredentials: CustomStringConvertible, CustomDebugStringConvertible {
    let baseURL: String
    let idToken: String
    let devicePublicKey: String
    let deviceSecretKey: String
    var description: String { "McpRelayCredentials(<redacted>)" }
    var debugDescription: String { description }
}

/// `{"error": code}`: plus_required, not_signed_in, network, acme_failed, dns_timeout, bad_request, relay_not_enabled or not_found.
struct McpRelayFailure: Error, Equatable {
    let code: String
}

struct McpRelayTicket: CustomStringConvertible {
    let ticket: String
    let expUnix: UInt64
    var description: String { "McpRelayTicket(<redacted>, exp: \(expUnix))" }
}

/// This Mac's certificate and its key, as the Keychain keeps them. `directoryURL` is the ACME directory that issued it (nil
/// in an item saved before it was recorded: such a certificate is issued again once, see `CloudRelayCertificateRule`).
struct McpRelayCertificate: Codable, Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    let label: String
    let certChainPem: String
    let keyPem: String
    let notAfterUnix: Int64
    var directoryURL: String?
    var description: String { "McpRelayCertificate(label: \(label), notAfter: \(notAfterUnix), directory: \(directoryURL ?? "none"), key: <redacted>)" }
    var debugDescription: String { description }
}

protocol McpRelayEngine: Sendable {
    /// Whether the Worker lets this account use the relay (its allow-list). Makes no label.
    func status(_ credentials: McpRelayCredentials) -> Result<Bool, McpRelayFailure>
    func label(_ credentials: McpRelayCredentials) -> Result<String, McpRelayFailure>
    func ticket(_ credentials: McpRelayCredentials) -> Result<McpRelayTicket, McpRelayFailure>
    /// Blocking; can take a few minutes (DNS-01).
    func issueCertificate(_ credentials: McpRelayCredentials, label: String, directoryURL: String) -> Result<McpRelayCertificate, McpRelayFailure>
}

struct LiveMcpRelayEngine: McpRelayEngine {
    private static func request(_ c: McpRelayCredentials, _ extra: [String: Any] = [:]) -> String {
        var fields: [String: Any] = [
            "base_url": c.baseURL, "id_token": c.idToken, "device_public_key": c.devicePublicKey, "device_secret_key": c.deviceSecretKey,
        ]
        fields.merge(extra) { _, new in new }
        let data = (try? JSONSerialization.data(withJSONObject: fields)) ?? Data("{}".utf8)
        return String(decoding: data, as: UTF8.self)
    }

    /// Reads an answer and frees it; `secret` answers (ticket, certificate) are wiped as they are freed.
    private static func take(_ out: UnsafeMutablePointer<CChar>?, secret: Bool) -> Result<[String: Any], McpRelayFailure> {
        guard let out else { return .failure(McpRelayFailure(code: "network")) }
        defer {
            if secret { whimbrel_core_free_secret_string(out) } else { whimbrel_core_free_string(out) }
        }
        guard let object = (try? JSONSerialization.jsonObject(with: Data(String(cString: out).utf8))) as? [String: Any] else {
            return .failure(McpRelayFailure(code: "network"))
        }
        if let code = object["error"] as? String { return .failure(McpRelayFailure(code: code)) }
        return .success(object)
    }

    func status(_ credentials: McpRelayCredentials) -> Result<Bool, McpRelayFailure> {
        let out = Self.request(credentials).withCString { whimbrel_mcp_relay_status($0) }
        return Self.take(out, secret: false).flatMap { object -> Result<Bool, McpRelayFailure> in
            guard let enabled = object["enabled"] as? Bool else { return .failure(McpRelayFailure(code: "bad_request")) }
            return .success(enabled)
        }
    }

    func label(_ credentials: McpRelayCredentials) -> Result<String, McpRelayFailure> {
        let out = Self.request(credentials).withCString { whimbrel_mcp_relay_label($0) }
        return Self.take(out, secret: false).flatMap { object -> Result<String, McpRelayFailure> in
            // Used exactly as given: the ticket and the certificate name this label.
            guard let label = object["label"] as? String, !label.isEmpty else { return .failure(McpRelayFailure(code: "bad_request")) }
            return .success(label)
        }
    }

    func ticket(_ credentials: McpRelayCredentials) -> Result<McpRelayTicket, McpRelayFailure> {
        let out = Self.request(credentials).withCString { whimbrel_mcp_relay_ticket($0) }
        return Self.take(out, secret: true).flatMap { object -> Result<McpRelayTicket, McpRelayFailure> in
            guard let ticket = object["ticket"] as? String, let exp = (object["exp_unix"] as? NSNumber)?.uint64Value else {
                return .failure(McpRelayFailure(code: "bad_request"))
            }
            return .success(McpRelayTicket(ticket: ticket, expUnix: exp))
        }
    }

    func issueCertificate(_ credentials: McpRelayCredentials, label: String, directoryURL: String) -> Result<McpRelayCertificate, McpRelayFailure> {
        let out = Self.request(credentials, ["label": label, "directory_url": directoryURL]).withCString { whimbrel_mcp_relay_issue_cert($0) }
        return Self.take(out, secret: true).flatMap { object -> Result<McpRelayCertificate, McpRelayFailure> in
            guard let chain = object["cert_chain_pem"] as? String, let key = object["key_pem"] as? String,
                  let notAfter = (object["not_after_unix"] as? NSNumber)?.int64Value
            else { return .failure(McpRelayFailure(code: "acme_failed")) }
            return .success(McpRelayCertificate(label: label, certChainPem: chain, keyPem: key, notAfterUnix: notAfter, directoryURL: directoryURL))
        }
    }
}

// MARK: Keychain

/// The certificate and its private key, in one generic-password item that stays on this Mac (after first unlock, this
/// device only). Through `KeychainAccess`, as every Keychain call in the app.
enum McpRelayKeychain {
    static let service = "com.mpointer.whimbrel.mcp-relay"
    static let account = "certificate"

    private static var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
    }

    static func load() -> McpRelayCertificate? {
        var q = query
        q[kSecReturnData as String] = true
        var result: AnyObject?
        guard KeychainAccess.copyMatching(q as CFDictionary, &result) == errSecSuccess, let data = result as? Data else { return nil }
        return try? JSONDecoder().decode(McpRelayCertificate.self, from: data)
    }

    @discardableResult
    static func save(_ certificate: McpRelayCertificate) -> Bool {
        guard let data = try? JSONEncoder().encode(certificate) else { return false }
        let status = KeychainAccess.upsert(
            query, data: data, addAttributes: [kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly])
        return status == errSecSuccess
    }
}

// MARK: The controller

@MainActor
final class McpRelayController: ObservableObject {
    /// Tickets last about an hour; a new one is fetched every 50 minutes.
    static let ticketRenewal: TimeInterval = 50 * 60
    /// After a network failure or before sign-in, the next try.
    static let retrySoon: TimeInterval = 60
    /// After a certificate failure. Each try is a new ACME account and order, so this stays well under Let's Encrypt's
    /// limits (accounts per IP, failed validations per name).
    static let retryCertificate: TimeInterval = 30 * 60
    /// How often the renewal deadline is checked against the wall clock: a sleeping Mac does not count down a timer, so a
    /// long sleep is noticed within this after waking.
    static let renewalTick: TimeInterval = 30
    /// The certificate is renewed 30 days before it expires.
    static let certificateRenewBefore: TimeInterval = 30 * 24 * 60 * 60
    /// While a pairing window is open, it is read every second (the countdown and the Allow prompt).
    static let pairingPoll: TimeInterval = 1
    /// The relay state, the approved apps and the recent requests, while the switch is on.
    static let statusPoll: TimeInterval = 15
    /// The control address of Whimbrel's relay (task 12 deploys it). `WHIMBREL_MCP_RELAY_CONTROL` overrides it for a
    /// self-hosted or local relay.
    static var controlAddress: String {
        ProcessInfo.processInfo.environment["WHIMBREL_MCP_RELAY_CONTROL"].flatMap { $0.isEmpty ? nil : $0 } ?? "relay.whimbrelapp.com:8443"
    }
    /// Let's Encrypt production: the directory of every certificate saved before the directory was recorded.
    static let letsEncryptProduction = "https://acme-v02.api.letsencrypt.org/directory"
    /// Let's Encrypt production. `WHIMBREL_ACME_DIRECTORY` overrides it (staging while developing).
    static var directoryURL: String {
        ProcessInfo.processInfo.environment["WHIMBREL_ACME_DIRECTORY"].flatMap { $0.isEmpty ? nil : $0 } ?? letsEncryptProduction
    }
    /// How often the access schedule is looked at (no network unless a check is due).
    static let accessTick: TimeInterval = 5

    private static let enabledKey = "com.mpointer.whimbrel.mcpRelayEnabled"
    /// The Worker's last answer to "may this account use cloud apps" (`CloudRelayAccess`).
    private static let accessKey = "com.mpointer.whimbrel.mcpRelayAllowed"

    /// The card's switch, as the user left it. Off by default. The relay runs only while `active`.
    @Published var enabled: Bool {
        didSet {
            UserDefaults.standard.set(enabled, forKey: Self.enabledKey)
            updateActive()
        }
    }
    /// Whether the Worker lets this account use cloud apps (its allow-list), as last heard and kept across launches. The
    /// card is hidden, and the relay never runs, until the Worker has said yes.
    @Published private(set) var access: CloudRelayAccess {
        didSet {
            access.save(.standard, key: Self.accessKey)
            updateActive()
        }
    }
    /// The switch is on and the Worker said yes: the relay runs (and the server runs for it). AppState's server plan reads
    /// this, never `enabled`.
    @Published private(set) var active: Bool {
        didSet { if active != oldValue { activeChanged() } }
    }
    /// The account is on Plus. AppState keeps it in step with the plan.
    @Published var onPlus = false {
        didSet { accessSchedule.setOnPlan(onPlus) }
    }
    /// When the next allow-list check is due: only while the plan includes cloud apps (see `CloudRelayAccessSchedule`).
    private var accessSchedule = CloudRelayAccessSchedule()
    @Published private(set) var address: String?
    @Published private(set) var status: RelayStatus = .off
    @Published private(set) var pairingOpenUntil: Date?
    @Published private(set) var pending: [PendingAuth] = []
    @Published private(set) var clients: [CoreRemoteMcpClient] = []
    @Published private(set) var recentCalls: [McpRemoteCall] = []
    /// Ticks every second while a window is open, so the countdown redraws.
    @Published private(set) var now = Date()

    private let log = Logger(subsystem: "com.mpointer.whimbrel", category: "mcp-relay")
    private let credentials: () async -> McpRelayCredentials?
    private let engine: McpRelayEngine
    private let store: () -> CoreMemoryStore?
    private var endpoint: McpAdminEndpoint?
    private var admin: McpAdminClient? { endpoint.map(McpAdminClient.init) }
    private var renewTask: Task<Void, Never>?
    private var statusTask: Task<Void, Never>?
    private var pairingTask: Task<Void, Never>?
    /// The label the running server serves; a new one means stop the relay, then start it again.
    private var servedLabel: String?
    /// Bumped when the switch goes off or the admin endpoint changes, so a bring-up in flight cannot leave the relay up.
    private let gate = CloudRelayGate()
    /// A Worker refusal that outlasts the server's own state (Plus needed, a certificate that could not be renewed),
    /// until the next renewal works.
    private var sticky: RelayStatus?
    private var prompted: Set<String> = []
    /// When the next label, ticket and certificate round is due (wall clock); a wake from sleep makes it due at once.
    private var schedule = CloudRelaySchedule()
    /// One certificate issuance at a time, for a label and ACME directory. It outlives `stopLoops()`, so a server restart
    /// mid-issuance joins the running one instead of starting a second order for the same name.
    private let issuance = CloudRelaySingleFlight<[String], Result<McpRelayCertificate, McpRelayFailure>>()
    private var accessTask: Task<Void, Never>?
    private var wakeObserver: NSObjectProtocol?
    private lazy var approval = CloudAppApprovalPresenter { [weak self] id, decision in
        await self?.decide(id: id, decision: decision) ?? .failed
    }

    init(credentials: @escaping () async -> McpRelayCredentials?, engine: McpRelayEngine = LiveMcpRelayEngine(), store: @escaping () -> CoreMemoryStore?) {
        self.credentials = credentials
        self.engine = engine
        self.store = store
        let enabled = UserDefaults.standard.bool(forKey: Self.enabledKey)
        let access = CloudRelayAccess.load(.standard, key: Self.accessKey)
        self.enabled = enabled
        self.access = access
        active = access.runs(switchOn: enabled)
        // With the switch already on at launch, the card says Connecting at once, not nothing until the first round ends.
        status = active ? .connecting : .off
        // The controller lives as long as the app (AppState holds it), so the observer is never removed.
        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.schedule.wake() }
        }
        startAccessChecks()
    }

    private func updateActive() {
        let runs = access.runs(switchOn: enabled)
        if runs != active { active = runs }
    }

    // MARK: Is the account allowed (the Worker's allow-list)

    /// Asks the Worker whatever the switch says (the card cannot show until there is an answer, so this cannot wait for
    /// the switch), but only while the plan includes cloud apps: at once when that turns true and after each launch, then
    /// as `CloudRelayAccessSchedule` says (an hour after an answer, a day after a Worker with no relay routes).
    private func startAccessChecks() {
        accessTask = Task { [weak self] in
            while !Task.isCancelled {
                guard let due = self?.accessSchedule.isDue(Date()) else { return }
                if due, let outcome = await self?.checkAccess() {
                    self?.accessSchedule.record(outcome, now: Date())
                }
                try? await Task.sleep(nanoseconds: UInt64(Self.accessTick * 1_000_000_000))
            }
        }
    }

    /// One status call.
    private func checkAccess() async -> CloudRelayAccessSchedule.Outcome {
        guard let creds = await credentials() else { return .noCredentials }
        let engine = self.engine
        switch await Task.detached(operation: { engine.status(creds) }).value {
        case .success(let enabled):
            if access.allowed != enabled { access.apply(enabled: enabled) }
            return .answered
        case .failure(let failure):
            log.notice("Relay status call failed: \(failure.code, privacy: .public)")
            return CloudRelayAccessSchedule.outcome(errorCode: failure.code)
        }
    }

    /// The running server's admin channel, or nil while none runs. AppState passes `McpServerProcessManager.admin`.
    func setAdmin(_ endpoint: McpAdminEndpoint?) {
        guard endpoint != self.endpoint else { return }
        gate.invalidate()
        self.endpoint = endpoint
        servedLabel = nil
        stopLoops()
        // A new server (or none): it has no relay yet and no pairing window, so a countdown or prompt left from the old
        // process is cleared, and the card says Connecting while the first round runs.
        status = active ? .connecting : .off
        pairingOpenUntil = nil
        pending = []
        prompted.removeAll()
        approval.closeAll()
        if endpoint != nil, active { startLoops() }
        refreshClients()
    }

    /// The switch went on or off, or the Worker's answer changed.
    private func activeChanged() {
        gate.invalidate()
        if active {
            status = .connecting
            if endpoint != nil { startLoops() }
        } else {
            stopLoops()
            if let admin {
                Task {
                    _ = try? await admin.cancelPairing()
                    try? await admin.deleteRelay()
                }
            }
            servedLabel = nil
            sticky = nil
            status = .off
            pairingOpenUntil = nil
            pending = []
            approval.closeAll()
        }
    }

    private func startLoops() {
        stopLoops()
        schedule = CloudRelaySchedule()
        renewTask = Task { [weak self] in
            while !Task.isCancelled {
                if let self, self.schedule.isDue(Date()) {
                    self.schedule.begin()
                    let wait = await self.bringUp()
                    // A cancelled loop's round must not touch the schedule of the loop that replaced it.
                    if !Task.isCancelled { self.schedule.end(now: Date(), wait: wait) }
                }
                try? await Task.sleep(nanoseconds: UInt64(Self.renewalTick * 1_000_000_000))
            }
        }
        statusTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(Self.statusPoll * 1_000_000_000))
                await self?.refreshStatus()
            }
        }
    }

    private func stopLoops() {
        renewTask?.cancel()
        statusTask?.cancel()
        pairingTask?.cancel()
        renewTask = nil
        statusTask = nil
        pairingTask = nil
    }

    // MARK: Ticket, certificate, PUT /admin/relay

    /// Label, ticket and (when due) certificate from the Worker, then `PUT /admin/relay`. Runs at start and every 50
    /// minutes, sooner after a failure. Returns how long to wait before the next round.
    private func bringUp() async -> TimeInterval {
        guard active, let admin else { return Self.retrySoon }
        let started = gate.generation
        guard let creds = await credentials() else {
            if gate.isCurrent(started, enabled: active) { status = .offline }
            return Self.retrySoon
        }
        let engine = self.engine
        let label: String
        switch await Task.detached(operation: { engine.label(creds) }).value {
        case .success(let value): label = value
        case .failure(let failure): return gate.isCurrent(started, enabled: active) ? fail(failure) : Self.retrySoon
        }
        let ticket: McpRelayTicket
        switch await Task.detached(operation: { engine.ticket(creds) }).value {
        case .success(let value): ticket = value
        case .failure(let failure): return gate.isCurrent(started, enabled: active) ? fail(failure) : Self.retrySoon
        }
        var certificate = McpRelayKeychain.load()
        var renewalFailed = false
        let nowUnix = Int64(Date().timeIntervalSince1970)
        let directory = Self.directoryURL
        if let current = certificate, CloudRelayCertificateRule.reusable(
            certLabel: current.label, certDirectory: current.directoryURL, notAfterUnix: current.notAfterUnix, label: label,
            directory: directory, nowUnix: nowUnix, renewBefore: Self.certificateRenewBefore) {
            // Still good for more than 30 days, from the same ACME directory.
        } else {
            // Joins an issuance still running for this label and directory (a server restart mid-issuance) instead of
            // starting a second one, which would fight it over the same _acme-challenge record.
            switch await issuance.run([label, directory], { engine.issueCertificate(creds, label: label, directoryURL: directory) }) {
            case .success(let fresh):
                if !McpRelayKeychain.save(fresh) { log.error("The relay certificate could not be saved in the Keychain.") }
                certificate = fresh
            case .failure(let failure):
                log.error("Certificate issuance failed: \(failure.code, privacy: .public)")
                renewalFailed = true
            }
        }
        guard gate.isCurrent(started, enabled: active) else { return Self.retrySoon }
        guard let certificate, CloudRelayCertificateRule.usable(
            certLabel: certificate.label, certDirectory: certificate.directoryURL, notAfterUnix: certificate.notAfterUnix, label: label,
            directory: directory, nowUnix: nowUnix, untaggedDirectory: Self.letsEncryptProduction) else {
            sticky = .certificateProblem
            status = .certificateProblem
            return Self.retryCertificate
        }
        if let served = servedLabel, served != label {
            guard gate.isCurrent(started, enabled: active) else { return Self.retrySoon }
            try? await admin.deleteRelay()
        }
        let body: [String: Any] = [
            "control_addr": Self.controlAddress, "label": label, "cert_chain_pem": certificate.certChainPem, "key_pem": certificate.keyPem,
            "ticket": ticket.ticket, "ticket_exp_unix": ticket.expUnix,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: body) else { return Self.retrySoon }
        do {
            // A PUT that lands after the switch went off (or the endpoint changed) is withdrawn with a DELETE on the
            // same server, and nothing is recorded.
            guard let view = try await gate.perform(started: started, enabled: { self.active }, { try await admin.putRelay(data) },
                                                    withdraw: { try? await admin.deleteRelay() }) else { return Self.retrySoon }
            servedLabel = label
            address = view.address
            sticky = renewalFailed ? .certificateProblem : nil
            status = sticky ?? CloudRelayStatus.from(adminState: view.status.state)
        } catch {
            if gate.isCurrent(started, enabled: active) { status = .offline }
            return Self.retrySoon
        }
        if renewalFailed { return Self.retryCertificate }
        // Renew well before the ticket runs out, whatever its lifetime.
        let ticketLeft = TimeInterval(Int64(ticket.expUnix) - nowUnix)
        return max(Self.retrySoon, min(Self.ticketRenewal, ticketLeft - 10 * 60))
    }

    /// The card's state for a refusal, and when to try again.
    private func fail(_ failure: McpRelayFailure) -> TimeInterval {
        log.notice("Relay call refused: \(failure.code, privacy: .public)")
        // Taken off the Worker's allow-list: the relay stops (`active` goes false) and the card hides.
        var refused = access
        if refused.apply(errorCode: failure.code) {
            access = refused
            return Self.retrySoon
        }
        let mapped = CloudRelayStatus.from(errorCode: failure.code)
        if mapped == .plusLapsed { sticky = .plusLapsed }
        status = mapped
        switch mapped {
        case .plusLapsed: return Self.ticketRenewal
        case .certificateProblem: return Self.retryCertificate
        default: return Self.retrySoon
        }
    }

    private func refreshStatus() async {
        guard active, let admin else { return }
        let started = gate.generation
        if let view = try? await admin.relay(), gate.isCurrent(started, enabled: active) {
            address = view.address ?? address
            status = sticky ?? CloudRelayStatus.from(adminState: view.status.state)
        }
        if let calls = try? await admin.remoteCalls(limit: 20), gate.isCurrent(started, enabled: active) { recentCalls = calls }
        refreshClients()
    }

    // MARK: Pairing and the Allow prompt

    func addCloudApp() {
        guard active, let admin else { return }
        Task {
            if let state = try? await admin.openPairing() { apply(state) }
        }
    }

    func cancelPairing() {
        guard let admin else { return }
        Task {
            if let state = try? await admin.cancelPairing() { apply(state) }
        }
    }

    /// Sends the answer and returns what the server said, so the prompt can show a wrong code.
    func decide(id: String, decision: CloudAppDecision) async -> CloudAppDecideResult {
        guard let admin else { return .failed }
        let (result, state) = await admin.decide(id: id, decision: decision)
        if let state, result == .allowed || result == .denied { apply(state) }
        refreshClients()
        return result
    }

    private func apply(_ state: McpPairingState) {
        pairingOpenUntil = state.openUntilUnix.map { Date(timeIntervalSince1970: TimeInterval($0)) }
        pending = state.pending
        now = Date()
        let fresh = state.pending.filter { !prompted.contains($0.id) }
        for request in fresh {
            prompted.insert(request.id)
            Self.notify(id: request.id)
        }
        approval.show(state.pending)
        if pairingOpenUntil != nil || !state.pending.isEmpty {
            startPairingPoll()
        } else {
            pairingTask?.cancel()
            pairingTask = nil
            prompted.removeAll()
        }
    }

    /// Every second while a window is open or a request waits; `apply` stops it once neither is true.
    private func startPairingPoll() {
        guard pairingTask == nil else { return }
        pairingTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(Self.pairingPoll * 1_000_000_000))
                guard let self, !Task.isCancelled else { return }
                self.now = Date()
                if let admin = self.admin, let state = try? await admin.pairing(), !Task.isCancelled { self.apply(state) }
            }
        }
    }

    /// A notification that opens the app; the prompt itself is in its own window.
    private static func notify(id: String) {
        let content = UNMutableNotificationContent()
        content.body = String(localized: "A cloud app wants to read Whimbrel. Open Whimbrel to allow or deny it.", comment: "Notification when a cloud app such as claude.ai asks to connect during an open pairing window.")
        content.sound = .default
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "mcp-relay-\(id)", content: content, trigger: nil))
    }

    // MARK: Approved apps

    func refreshClients() {
        guard let store = store() else { return }
        CoreMemoryStore.accessQueue.async {
            let list = store.listRemoteMcpClients() ?? []
            DispatchQueue.main.async { self.clients = list }
        }
    }

    /// Deletes the client's row and its tokens: its next request gets 401.
    func revoke(_ id: String) {
        guard let store = store(), let numeric = Int64(id) else { return }
        clients.removeAll { $0.id == numeric }
        CoreMemoryStore.accessQueue.async {
            store.revokeMcpClientToken(id: numeric)
            DispatchQueue.main.async { self.refreshClients() }
        }
    }

    /// Seconds left in the open window, for the countdown.
    var pairingSecondsLeft: Int? {
        pairingOpenUntil.map { max(0, Int($0.timeIntervalSince(now).rounded(.up))) }
    }
}

// MARK: The Allow prompt's window

/// Shows the first pending request in its own small window, above other windows, and closes it when the request is gone.
/// Closing the window denies the request. Allow waits for the server, which checks the typed code: a wrong code keeps the
/// prompt open with a message; too many wrong codes keep it open with that message until the user dismisses it.
@MainActor
final class CloudAppApprovalPresenter: NSObject, NSWindowDelegate {
    private var window: NSWindow?
    /// The request on screen and the ones answered here.
    private var queue = CloudAppPromptQueue()
    /// The open prompt's typed code and message, kept across redraws of the same request.
    private var state: CloudAppApprovalState?
    private let decide: (String, CloudAppDecision) async -> CloudAppDecideResult

    init(decide: @escaping (String, CloudAppDecision) async -> CloudAppDecideResult) {
        self.decide = decide
    }

    static func labels() -> CloudAppApprovalLabels {
        var l = CloudAppApprovalLabels()
        l.title = { String(localized: "Allow \($0) to read Whimbrel?", comment: "Title of the prompt when a cloud app asks to connect. The placeholder is the name the app gave itself, shown as plain text.") }
        l.body = String(localized: "It's asking to read your memory, meetings and transcripts. It can't change anything.", comment: "Body of the prompt when a cloud app asks to connect.")
        l.requestFrom = { String(localized: "Request from: \($0)", comment: "Prompt when a cloud app asks to connect. The placeholder is the web address it returns to, such as claude.ai.") }
        l.unknownHost = { String(localized: "Whimbrel doesn't recognize \($0). Only allow this if you just added Whimbrel in a cloud app yourself.", comment: "Warning in the prompt when a cloud app returns to a web address Whimbrel does not know. The placeholder is that address.") }
        l.codeLabel = String(localized: "Type the code your browser shows", comment: "Label (and accessibility label) of the field in the prompt when a cloud app asks to connect. The user types the six-digit code the browser page shows.")
        l.codeHelp = String(localized: "If your browser isn't showing a code, you didn't start this. Click Deny.", comment: "Help under the code field in the prompt when a cloud app asks to connect. Deny is the button.")
        l.wrongCode = String(localized: "That code doesn't match. Check your browser and try again.", comment: "Prompt when a cloud app asks to connect, after the user typed a code that is not the one the browser shows.")
        l.sendFailed = String(localized: "Whimbrel couldn't send your answer. Try again.", comment: "Prompt when a cloud app asks to connect, when the answer could not reach Whimbrel's server. The typed code is kept.")
        l.tooManyTries = String(localized: "Too many wrong codes, so Whimbrel denied this request. Start again in the cloud app.", comment: "Prompt when a cloud app asks to connect, after three wrong codes. Whimbrel has denied the request.")
        l.othersPending = String(localized: "Another app is also waiting. Type the code from your own browser.", comment: "Prompt when a cloud app asks to connect while another request is waiting.")
        l.deny = String(localized: "Deny", comment: "Button that refuses a cloud app's request to connect. Escape and closing the prompt also deny; Return allows once six digits are typed.")
        l.allow = String(localized: "Allow")
        return l
    }

    /// Shows the first request not yet answered, redraws it when the server changes a field (others_pending), or closes
    /// the window when there is none.
    func show(_ pending: [PendingAuth]) {
        let requests = pending.map {
            CloudAppPromptRequest(
                id: $0.id, clientName: $0.clientName, redirectHost: $0.redirectHost, knownHost: $0.knownHost,
                othersPending: $0.othersPending)
        }
        switch queue.next(requests) {
        case .none:
            return
        case .close:
            closeWindow()
        case .present(let request):
            render(request, bringForward: true)
        case .update(let request):
            render(request, bringForward: false)
        }
    }

    private func render(_ request: CloudAppPromptRequest, bringForward: Bool) {
        let model = CloudAppApprovalModel(
            id: request.id, clientName: request.clientName, redirectHost: request.redirectHost, knownHost: request.knownHost,
            othersPending: request.othersPending, labels: Self.labels())
        // The same request redrawn (others_pending changed): keep the window's view and what was typed.
        if let state, state.model.id == request.id, window != nil {
            state.model = model
            return
        }
        let state = CloudAppApprovalState(model: model)
        self.state = state
        let root = ThemedRoot {
            CloudAppApprovalView(state: state) { [weak self] decision in self?.answer(request.id, decision) }.redesignThemed()
        }
        let window = self.window ?? {
            let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 440, height: 300), styleMask: [.titled, .closable], backing: .buffered, defer: false)
            w.isReleasedWhenClosed = false
            w.level = .floating
            w.delegate = self
            return w
        }()
        window.contentViewController = NSHostingController(rootView: root)
        self.window = window
        guard bringForward else { return }
        window.center()
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }

    private func answer(_ id: String, _ decision: CloudAppDecision) {
        switch decision {
        case .deny:
            dismiss(id)
        case .allow:
            // The prompt stays up until the server has checked the code; polls wait for the answer.
            queue.startChecking(id)
            Task { @MainActor [weak self] in
                guard let self else { return }
                let result = await self.decide(id, decision)
                self.queue.doneChecking(id)
                guard let state = self.state, state.model.id == id else { return }
                if state.apply(result) {
                    self.queue.answer(id)
                    self.closeWindow()
                } else if result == .tooManyTries {
                    self.queue.hold(id)
                }
            }
        }
    }

    /// Cloud apps were turned off or the server went away: close any prompt, a held too-many one included. Nothing is sent
    /// (turning off cancels the window on the server; a server that went away cannot be told).
    func closeAll() {
        queue.reset()
        closeWindow()
    }

    /// Deny, Escape or closing. A request the server already denied (too many wrong codes) is only dismissed.
    private func dismiss(_ id: String) {
        // Escape can reach both Deny's shortcut and onExitCommand: the second is a no-op.
        guard state?.model.id == id || queue.shown?.id == id else { return }
        let alreadyDenied = queue.held == id
        queue.answer(id)
        closeWindow()
        if !alreadyDenied { Task { _ = await decide(id, .deny) } }
    }

    private func closeWindow() {
        window?.delegate = nil
        window?.close()
        window = nil
        state = nil
    }

    func windowWillClose(_ notification: Notification) {
        window?.delegate = nil
        window = nil
        guard let id = queue.shown?.id else { return }
        dismiss(id)
    }
}
