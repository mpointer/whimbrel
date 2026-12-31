import AppKit
import AuthenticationServices
import Foundation
import OSLog
import SystemConfiguration

enum SyncStatus: Equatable {
    case notSignedIn
    case signingIn
    case waitingForApproval
    /// The account is approved but no group key is held yet — either the
    /// 5-minute handoff TTL expired before this device polled again, or
    /// (defensively) the device that approved us couldn't be identified
    /// among the account's current devices. The user needs to have
    /// another already-approved device re-approve this one.
    case waitingForGroupKey
    /// The free plan's one computer / one phone are taken; `holders` are the devices
    /// holding that slot. Nothing was enrolled.
    case deviceLimit(kind: String, holders: [LimitHolder])
    /// Too many sign-in attempts; transient.
    case rateLimited
    case ready(tursoToken: String, tursoDatabaseUrl: String)
    case error(String)
}

extension SyncStatus: CustomStringConvertible {
    /// Without this, `\(status)`/`String(describing: status)` (e.g. in a log line) dumps
    /// `.ready`'s raw associated values — a live Turso bearer token and the account's
    /// database URL — in cleartext into the system log. Every case name is safe to log;
    /// only `.ready`'s payload needs redacting.
    var description: String {
        switch self {
        case .notSignedIn: return "notSignedIn"
        case .signingIn: return "signingIn"
        case .waitingForApproval: return "waitingForApproval"
        case .waitingForGroupKey: return "waitingForGroupKey"
        case .deviceLimit(let kind, _): return "deviceLimit(\(kind))"
        case .rateLimited: return "rateLimited"
        case .ready: return "ready"
        case .error(let message): return "error(\(message))"
        }
    }
}

extension SyncStatus {
    /// A stop that signing in again quietly can end (#590): a refused renewal (`.error`) or a
    /// device limit that has since lifted. The rest wait on the user (signed out, approval,
    /// group key) or on `enableSync`'s own retry (`rateLimited`), or already work.
    var isResumable: Bool {
        switch self {
        case .error, .deviceLimit: return true
        case .notSignedIn, .signingIn, .waitingForApproval, .waitingForGroupKey, .rateLimited, .ready: return false
        }
    }

    /// Whether "sync hasn't worked since" can apply: sync is running, or stopped and trying again.
    /// Signed out or waiting on approval is not a stall.
    var canBeStale: Bool {
        if case .ready = self { return true }
        return isResumable
    }
}

/// Orchestrates device enrollment/pairing end to end: the device keypair
/// and group key (Keychain, via `SyncKeychain`), Google Sign-In (via a
/// `GoogleOAuthHelper` scoped to `openid email` — a different scope and
/// Keychain account than the already-shipped Calendar connector's own
/// instance), and the sync auth Worker's three routes (via `SyncClient`).
/// Held on `AppState` as a `let`, matching `routing`/`retention`'s own
/// pattern.
@MainActor
final class SyncState: ObservableObject {
    @Published private(set) var status: SyncStatus = .notSignedIn
    @Published private(set) var devices: [SyncDeviceRecord] = []
    /// True once a device list has been read this session, so an empty `devices` can be told from "not read yet".
    @Published private(set) var devicesLoaded = false
    /// Error from a Devices-panel action (`approve`) that failed, kept
    /// separate from `status` so a transient failure re-approving/
    /// re-sending a key to one peer doesn't blow away an otherwise-healthy
    /// `.ready` state and its device list.
    @Published private(set) var actionError: String?
    /// Why Upgrade or Manage subscription didn't open Stripe; shown under those buttons.
    @Published private(set) var billingError: String?
    /// The account's plan (`POST /v1/account/plan`); nil until the first read succeeds, and
    /// kept as it was when a later read fails.
    @Published private(set) var plan: AccountPlan?
    /// The Whimbrel AI credit (`POST /v1/ai/balance`); nil until the first read succeeds,
    /// and cleared when sync leaves `.ready`.
    @Published private(set) var aiBalance: AIBalance?
    /// Why Add $10 or Add $25 didn't open Stripe; shown under those buttons.
    @Published private(set) var aiBillingError: String?
    /// The sync account's Google ID token and this device's public key, for Whimbrel AI.
    /// Refreshed every `whimbrelCredentialsMaxAge` while sync is `.ready`, and before an
    /// Ask once older than that; nil whenever sync isn't `.ready`. Read synchronously by
    /// `RoutingSettings.routingConfig`. Never logged.
    private(set) var whimbrelCredentials: (idToken: String, deviceKey: String)?
    private var whimbrelCredentialsAt: Date?
    /// The cached ID token's `exp`; nil when unknown, which counts as about to expire.
    private var whimbrelCredentialsExpiry: Date?
    private var whimbrelRefreshTask: Task<Void, Never>?
    private var aiBalancePollTask: Task<Void, Never>?
    static let whimbrelCredentialsMaxAge: TimeInterval = 30 * 60
    /// An Ask reuses the cached token only with more than this left.
    nonisolated static let whimbrelAskMinimumValidity: TimeInterval = 5 * 60
    /// The background refresher replaces the token once less than this is left, so
    /// background calls (routines, titles), which read the cache, never send a dead one.
    nonisolated static let whimbrelBackgroundMinimumValidity: TimeInterval = 10 * 60
    /// The last plan read failed while no plan is held: the limit screen says so instead of
    /// showing nothing.
    @Published private(set) var planReadFailed = false
    /// Retries of a failed first plan read on the devices-poll tick, capped at `planReadMaxRetries`.
    private var planReadRetries = 0
    static let planReadMaxRetries = 10
    /// This device's own locally-editable name draft, persisted so it
    /// survives relaunch — separate from whatever's actually saved
    /// server-side (`SyncDeviceRecord.name`, read via `devices`), since
    /// this is what the Settings text field is bound to before "Save" is
    /// pressed. Loaded from UserDefaults on first access, matching this
    /// app's existing simple-local-setting patterns.
    @Published var deviceName: String = UserDefaults.standard.string(forKey: "com.mpointer.kestrel.deviceName") ?? "" {
        didSet {
            UserDefaults.standard.set(deviceName, forKey: "com.mpointer.kestrel.deviceName")
        }
    }

    /// While this computer is a pending swap: the name of the computer it replaces, so the
    /// waiting screen can offer the fresh start. Persisted: a pending device's auth says only
    /// "pending", so after a relaunch nothing else knows this is a swap.
    @Published private(set) var swapHolderName: String? {
        didSet { defaults.set(swapHolderName, forKey: Self.swapHolderNameKey) }
    }
    /// Sets the sync push cursor to 0 and the skin re-push flag, on the store queue; false if
    /// the write failed. AppState wires it to the core store; after a fresh start or a deletion
    /// the next sync database is empty, so everything local goes up again.
    var resetPushCursor: () async -> Bool = { true }
    /// This computer signed in again against a different sync database than the one it last used (another computer
    /// did "Start fresh with this library"). Merge, delete nothing: re-send this library's own rows and pull every
    /// peer again from the start. AppState wires it to the core store; false if the local write failed.
    var rejoinNewSyncCopy: () async -> Bool = { true }
    private static let lastSyncDatabaseUrlKey = "com.mpointer.kestrel.lastSyncDatabaseUrl"
    /// Set just before the reset call and kept until its cleanup is done: a reset whose reply was
    /// lost can still be approved later (by the poll or a relaunch), and that approval must
    /// still drop the old key and reset the cursor.
    private var freshStartPending: Bool {
        get { defaults.bool(forKey: Self.freshStartPendingKey) }
        set { defaults.set(newValue, forKey: Self.freshStartPendingKey) }
    }
    /// Set when a delete's reply was lost and a probe couldn't tell whether the account is gone.
    /// Until a probe settles it, nothing calls `/v1/auth/google`: that call would make a new
    /// account with this Mac as its first device, on the old key.
    private var deletePending: Bool {
        get { defaults.bool(forKey: Self.deletePendingKey) }
        set { defaults.set(newValue, forKey: Self.deletePendingKey) }
    }
    /// While `startFresh` runs, the waiting poll stays out: its auth result could reach the
    /// first-device path alongside the fresh start's and make a second group key. Not private
    /// only so a test can hold it while a poll result arrives.
    var freshStartInFlight = false
    /// While the delete call runs, resume and renew stay out: a renew's probe could find the
    /// account still there and clear `deletePending` just before the reply is lost.
    private var deleteInFlight = false
    /// A swap's call is running (`swap(replacing:)`), so a background resume stays out.
    private var swapInFlight = false
    /// `enableSync` is between its start and end.
    private var signInInFlight = false
    /// Called after a deletion has wiped this Mac's sync state, so the sync history it kept can go too.
    var onSyncReset: (() -> Void)?
    /// A sign-in, device swap, fresh start or deletion is running in this process, or a swap is
    /// waiting to be approved. Not the persisted `freshStartPending`: if its reply was lost and
    /// the follow-up failed it stays set, and the resume is how a fresh start gets settled.
    var interactiveFlowActive: Bool {
        signInInFlight || swapInFlight || freshStartInFlight || deleteInFlight || swapHolderName != nil
            || recoveryEnrolInFlight || recoveryRestoreHold
    }
    /// A recovery enrolment (restore on a new computer) is being sent. The waiting poll stays out for the same
    /// reason as in a fresh start: its auth answer would reach the first-device path and make a second group key.
    private var recoveryEnrolInFlight = false
    /// Set just before a recovery enrolment is sent and kept until the sync key it returned is saved. After the
    /// enrolment the server answers "approved" with no wrapped key and no other approved computer, which
    /// `resolveGroupKey` reads as "first computer, make a key". A crash between the enrolment and the save would
    /// leave exactly that, so while this is set no key is ever made: the computer waits and the person restores again.
    private var recoveryEnrolPending: Bool {
        get { defaults.bool(forKey: Self.recoveryEnrolPendingKey) }
        set { defaults.set(newValue, forKey: Self.recoveryEnrolPendingKey) }
    }
    /// True from a good enrolment until the person has chosen (no backups and Continue, a backup restored and
    /// kept, or a new library). Sync does not start on the placeholder library meanwhile: the old computer's
    /// unpushed rows must go up from the restored library first (core/backup dedup.rs).
    private(set) var recoveryRestoreHold: Bool {
        get { defaults.bool(forKey: Self.recoveryRestoreHoldKey) }
        set { defaults.set(newValue, forKey: Self.recoveryRestoreHoldKey) }
    }
    /// The sync server answered "device revoked": this Mac was removed from sync on another device (#1328). Saved, so a
    /// relaunch knows before the server answers again. Cleared when sync is ready again (signed in and approved anew)
    /// or the account is gone. Away Mode reads it; sync, sign-in and the group key do not.
    /// Why the last "Ask to Join Again" did not go through, shown under the removed state (#1339). Nil before a press,
    /// while one runs, after a cancel, and once sync is ready.
    @Published private(set) var requestAgainFailure: String?
    /// The server still refused this Mac's key: the request did not reach the other devices (an older server, or a
    /// refusal it keeps). Not the core "sign in again" text, which is what was just tried.
    static let requestAgainRefusedMessage = String(
        localized: "The sync server didn't take the request yet. Try again later.",
        comment: "Settings, Sync & Devices: under the removed state when Ask to Join Again was refused.")
    @Published private(set) var removedFromSync: Bool {
        didSet { if removedFromSync != oldValue { defaults.set(removedFromSync, forKey: Self.removedFromSyncKey) } }
    }
    /// True while a restored library on a computer that had one waits for the person's choice (backups task c4): the
    /// sync rounds do not run, and the library's edits stay here and go up after "Keep this library". The answer is the
    /// restore marker in the data folder, so a crash can never leave a restored library syncing by mistake. The app
    /// sets the reader at start; nothing is paused when there is none.
    var restorePause: () -> Bool = { false }
    var syncPausedForRestore: Bool { restorePause() }
    /// Whether the waiting poll is running (for tests).
    var isWaitingPollRunning: Bool { waitingPollTask != nil }

    private let signIn: SyncSignIn?
    private let syncClient: SyncWorker?
    private let billing: SyncBilling?
    /// True once the plan was read for this sign-in on reaching `.ready` (see `setStatus`).
    private var planReadAtReady = false
    private let keys: SyncKeyStore
    private let defaults: UserDefaults
    private let configError: String?
    private static let swapHolderNameKey = "com.mpointer.kestrel.syncSwapHolderName"
    private static let freshStartPendingKey = "com.mpointer.kestrel.syncFreshStartPending"
    private static let deletePendingKey = "com.mpointer.kestrel.syncDeletePending"
    private static let recoveryEnrolPendingKey = "com.mpointer.kestrel.syncRecoveryEnrolPending"
    private static let recoveryRestoreHoldKey = "com.mpointer.kestrel.syncRecoveryRestoreHold"
    private static let removedFromSyncKey = "whimbrel.syncDeviceRemoved"
    private let log = Logger(subsystem: "com.mpointer.kestrel", category: "sync-state")

    private var waitingPollTask: Task<Void, Never>?
    /// The name has been sent while waiting for approval (once per wait).
    private var namedWhilePending = false
    private var devicesPollTask: Task<Void, Never>?
    private var planPollTask: Task<Void, Never>?
    /// Wall-clock times (not uptime) so a Mac that slept through the Turso token's
    /// expiry still sees it as due on the first tick after waking.
    private var lastAuthAt: Date?
    private var lastRenewAttemptAt: Date?


    /// How often the waiting screen re-polls `POST /v1/auth/google` while
    /// this device's own status is still `pending`, absent any failures.
    static let waitingPollIntervalSeconds: UInt64 = 3
    /// Ceiling for the waiting poll's backoff (see `startWaitingPollIfNeeded`)
    /// after repeated transient failures — caps it around 120 requests/hour
    /// per pending device instead of ~1,200 at the un-backed-off interval.
    static let waitingPollMaxIntervalSeconds: UInt64 = 30
    /// How often the Devices panel re-polls `POST /v1/devices` while open.
    static let devicesPollIntervalSeconds: UInt64 = 5
    /// After opening Stripe: how often, and for how long, the plan is re-read.
    static let planPollIntervalSeconds: UInt64 = 15
    static let planPollDuration: TimeInterval = 15 * 60

    convenience init() {
        do {
            let clientId = try SyncConfig.googleOAuthClientId()
            let clientSecret = try SyncConfig.googleOAuthClientSecret()
            let baseURL = try SyncConfig.workerBaseURL()
            self.init(
                signIn: GoogleOAuthHelper(clientId: clientId, clientSecret: clientSecret, scope: "openid email", keychainAccount: "google-sync"),
                worker: SyncClient(baseURL: baseURL, platform: "mac"),
                billing: SyncBillingClient(baseURL: baseURL)
            )
        } catch {
            // Missing Secrets.xcconfig (e.g. a fresh checkout that hasn't
            // copied Secrets.xcconfig.example yet) is expected and should
            // degrade gracefully — sync is simply unavailable, not a crash.
            self.init(signIn: nil, worker: nil, configError: String(localized: "Sync isn't configured in this build. See apps/macos/README.md to set up Secrets.xcconfig."))
        }
    }

    /// Tests pass fakes; the app uses `init()`.
    init(signIn: SyncSignIn?, worker: SyncWorker?, keys: SyncKeyStore = SyncKeychainStore(), defaults: UserDefaults = .standard, configError: String? = nil, billing: SyncBilling? = nil) {
        self.signIn = signIn
        self.syncClient = worker
        self.billing = billing
        self.keys = keys
        self.defaults = defaults
        self.configError = configError
        swapHolderName = defaults.string(forKey: Self.swapHolderNameKey)
        removedFromSync = defaults.bool(forKey: Self.removedFromSyncKey)
    }

    /// Notes a "device revoked" answer from the Worker (`removedFromSync`). Any other error leaves the flag as it is.
    private func noteIfRemoved(_ error: Error) {
        guard let apiError = error as? SyncAPIError, CoreMemoryStore.syncWorkerErrorCode(apiError) == "device_revoked" else { return }
        if !removedFromSync {
            log.notice("sync: this device was revoked on another device; Away Mode pauses here")
            removedFromSync = true
        }
    }

    /// The "Enable Sync" action: ensures a device keypair exists, runs the
    /// interactive Google Sign-In flow, and calls `POST /v1/auth/google`.
    /// Also the re-entry point for an already-`waitingForApproval`/
    /// `waitingForGroupKey` device to check again immediately rather than
    /// wait for the next poll tick.
    /// `requestAgain`: "Ask to Join Again" on a Mac removed from sync (#1339); the Worker enrols this key again, pending
    /// approval on another device. Only ever from that button.
    func enableSync(presentationContextProvider: ASWebAuthenticationPresentationContextProviding, requestAgain: Bool = false) async {
        guard let signIn, let syncClient else {
            setStatus(.error(configError ?? String(localized: "Sync is not configured")))
            return
        }
        if requestAgainFailure != nil { requestAgainFailure = nil }
        setStatus(.signingIn)
        signInInFlight = true
        defer { signInInFlight = false }
        do {
            _ = try ensureDeviceKeypair()
            try await signIn.authorize(presentationContextProvider: presentationContextProvider)
            // A delete whose reply was lost is settled with the fresh sign-in before any auth.
            if deletePending {
                switch await settlePendingDelete(keepSignIn: true) {
                case .exists, .gone: break
                case .unknown, .needsSignIn: return
                }
            }
            // A library begun again: its old identity is handed over before the new one signs in (#1510).
            guard await finishIdentityHandover(asked: requestAgain) else {
                if requestAgain { requestAgainFailure = handoverFailure.map { userMessage(for: $0) } }
                if case .signingIn = status {
                    setStatus(handoverFailure.map { .error(userMessage(for: $0)) } ?? .notSignedIn)
                }
                return
            }
            // The key may be another than the one this began with.
            let devicePublicKeyBase64 = try ensureDeviceKeypair()
            let idToken = try await signIn.validIdToken()
            let result = requestAgain
                ? try await syncClient.authenticateGoogleRequestAgain(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
                : try await syncClient.authenticateGoogleStartFresh(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
            try await handle(result: result, devicePublicKeyBase64: devicePublicKeyBase64)
        } catch {
            // A deliberate cancel isn't a failure worth alarming the user
            // over — just drop back to the pre-sign-in state so "Enable
            // Sync" is immediately available again, rather than showing a
            // red error for closing a window on purpose.
            noteIfRemoved(error)
            if requestAgain {
                if case GoogleOAuthError.signInCancelled = error {
                    // A deliberate cancel says nothing.
                } else if let apiError = error as? SyncAPIError, CoreMemoryStore.syncWorkerErrorCode(apiError) == "device_revoked" {
                    requestAgainFailure = Self.requestAgainRefusedMessage
                } else {
                    requestAgainFailure = userMessage(for: error)
                }
            }
            if case GoogleOAuthError.signInCancelled = error {
                setStatus(.notSignedIn)
            } else if case SyncAPIError.httpError(429, _) = error {
                setStatus(.rateLimited)
            } else {
                setStatus(.error(userMessage(for: error)))
            }
        }
    }

    /// Ensures this device has a persisted keypair, generating one on first call if
    /// needed, and returns its public key — usable as a stable per-device identity for
    /// local row provenance (`meeting.device_id`, `capture_item.device_id`) even before
    /// the user ever enables sync. Purely local (Keychain + crypto), no network. Returns
    /// nil only if Keychain access itself fails (e.g. denied), which should be treated
    /// as "no stable identity available yet" by callers, not a crash.
    func ensureLocalDeviceIdentity() -> String? {
        try? ensureDeviceKeypair()
    }

    /// Attempts a fully silent re-check on app launch (and on each token renewal, see
    /// `renewIfDue`), if a device keypair
    /// already exists (meaning this device signed in before) — no
    /// interactive consent screen, since `GoogleOAuthHelper.validIdToken()`
    /// refreshes silently via the stored refresh token.
    func silentResumeIfPossible() async {
        guard let signIn, let syncClient else {
            log.log("silentResumeIfPossible: no signIn/syncClient (config error?)")
            return
        }
        guard !deleteInFlight else { return }
        if deletePending {
            guard await settlePendingDelete() == .exists else { return }
        }
        guard await finishIdentityHandover() else { return }
        let devicePublicKeyBase64: String
        do {
            guard let loaded = try loadExistingDevicePublicKey() else {
                log.log("silentResumeIfPossible: no existing device keypair in Keychain — nothing to resume")
                return
            }
            devicePublicKeyBase64 = loaded
        } catch {
            log.log("silentResumeIfPossible: reading device keypair from Keychain threw \(String(describing: error), privacy: .public)")
            return
        }
        do {
            let idToken = try await signIn.validIdToken()
            let result = try await syncClient.authenticateGoogle(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
            // `handle` starts the waiting poll itself for the pending states.
            try await handle(result: result, devicePublicKeyBase64: devicePublicKeyBase64)
            log.log("silentResumeIfPossible: succeeded, status=\(String(describing: self.status), privacy: .public)")
        } catch {
            // Silent resume failing (e.g. GoogleOAuthError.notAuthorized —
            // never actually signed in, only a stray keypair on disk) just
            // means the user sees the normal "not signed in" state; not a
            // user-facing error.
            log.log("silentResumeIfPossible: failed with \(String(describing: error), privacy: .public)")
            noteIfRemoved(error)
            // A renewal that the Worker refuses outright (device revoked, email no
            // longer allowed) leaves the old token to expire; say so instead of
            // showing "ready" while every sync round fails.
            if Self.isAccountDeleted(error) {
                await signOutOfDeletedAccount(error)
            } else if case .ready = status, isPermanentFailure(error) {
                setStatus(.error(userMessage(for: error)))
            }
        }
    }

    /// Renews the Turso token before it expires. Content sync calls this before each
    /// round, and with `afterFailure` after a failed one: the core reports only
    /// success or failure, so a failed round is the only hint the token was refused
    /// early (a revoke rotates every device's token).
    func renewIfDue(afterFailure: Bool = false) async {
        guard case .ready = status, !deleteInFlight else { return }
        let now = Date()
        guard SyncTiming.renewalDue(now: now, lastAuthAt: lastAuthAt, lastAttemptAt: lastRenewAttemptAt, afterFailure: afterFailure) else { return }
        lastRenewAttemptAt = now
        log.log("renewIfDue: renewing the sync token (afterFailure=\(afterFailure, privacy: .public))")
        await silentResumeIfPossible()
    }

    /// Bumped when Start fresh hands this computer new credentials: a sign-in that began before it must not put the old
    /// copy's credentials back when it finishes.
    private var credentialsEpoch = 0

    private func handle(result: GoogleAuthResult, devicePublicKeyBase64: String) async throws {
        let epoch = credentialsEpoch
        switch result {
        case .pending:
            setStatus(.waitingForApproval)
            startWaitingPollIfNeeded(devicePublicKeyBase64: devicePublicKeyBase64)
            if !namedWhilePending {
                namedWhilePending = true
                await sendNameWhilePending(devicePublicKeyBase64: devicePublicKeyBase64)
            }
        case let .deviceLimit(kind, holders):
            waitingPollTask?.cancel()
            waitingPollTask = nil
            freshStartPending = false
            setStatus(.deviceLimit(kind: kind, holders: holders))
        case let .approved(tursoToken, tursoDatabaseUrl, wrappedGroupKey):
            if freshStartPending {
                if wrappedGroupKey == nil {
                    // The reset went through: a new, empty database and no key yet.
                    try keys.deleteGroupKey()
                    guard await resetPushCursor() else { throw SyncStateError.localResetFailed }
                }
                // With a wrapped key, the old computer or the phone approved the swap instead.
                freshStartPending = false
            }
            // A restore on a new computer is waiting for the person's choice: nothing starts yet.
            if recoveryRestoreHold { return }
            try await resolveGroupKey(wrappedGroupKey: wrappedGroupKey, devicePublicKeyBase64: devicePublicKeyBase64)
            if epoch != credentialsEpoch { return }
            if try keys.loadGroupKey() != nil {
                if let lastUrl = defaults.string(forKey: Self.lastSyncDatabaseUrlKey), lastUrl != tursoDatabaseUrl {
                    guard await rejoinNewSyncCopy() else { throw SyncStateError.localResetFailed }
                }
                defaults.set(tursoDatabaseUrl, forKey: Self.lastSyncDatabaseUrlKey)
                setStatus(.ready(tursoToken: tursoToken, tursoDatabaseUrl: tursoDatabaseUrl))
                // Also starts the retry floor, so a sync round failing right after
                // sign-in doesn't immediately re-authenticate.
                lastAuthAt = Date()
                lastRenewAttemptAt = lastAuthAt
                // Only cancel the waiting poll now that we're fully done —
                // nothing below this point awaits, so cancelling here (even
                // when this call is itself running inside that very poll
                // task) can't cause a spurious cancellation error the way
                // cancelling BEFORE the resolveGroupKey/listDevices await
                // above did.
                waitingPollTask?.cancel()
                waitingPollTask = nil
            } else {
                setStatus(.waitingForGroupKey)
                startWaitingPollIfNeeded(devicePublicKeyBase64: devicePublicKeyBase64)
            }
        }
    }

    /// Resolves this device's group key from an `authenticateGoogle`
    /// result.
    /// - `wrappedGroupKey` present: unwrap and persist.
    /// - `wrappedGroupKey` nil, we already hold a local group key: no-op,
    ///   routine re-auth.
    /// - `wrappedGroupKey` nil, no local key: ambiguous between "we are
    ///   the account's first device" (safe to generate our own key) and
    ///   "we are an Nth device whose handoff TTL expired before we could
    ///   consume it" (must NOT generate a divergent key). Resolved by
    ///   checking whether any OTHER already-`approved` device exists on
    ///   the account: if yes, the TTL expired — leave no key stored so
    ///   the caller ends up in `.waitingForGroupKey`; if no other
    ///   approved device exists, we truly are first, safe to generate.
    private func resolveGroupKey(wrappedGroupKey: String?, devicePublicKeyBase64: String) async throws {
        let localKeyHeld = try keys.loadGroupKey() != nil
        // The decision table lives in core/api::sync_ops::enrollment (M3.0 Task 11);
        // the "is there another approved device" question is only asked when it
        // matters, as before.
        switch CoreMemoryStore.syncGroupKeyDecision(wrappedKeyPresent: wrappedGroupKey != nil, localKeyHeld: localKeyHeld, anotherApprovedDeviceExists: false) {
        case .unwrap:
            try await unwrapAndPersist(wrappedGroupKey: wrappedGroupKey ?? "", devicePublicKeyBase64: devicePublicKeyBase64)
        case .keep, .waitForHandoff:
            return
        case .generate:
            // A recovery enrolment may have gone through without its key being saved: never make a second key.
            guard !recoveryEnrolPending else { return }
            guard let syncClient, let signIn else { return }
            let idToken = try await signIn.validIdToken()
            let otherDevices = try await syncClient.listDevices(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
            // Whimbrel Cloud never hands the group key on: a first computer must not wait for it.
            let anotherApprovedDeviceExists = otherDevices.contains { $0.publicKey != devicePublicKeyBase64 && $0.status == "approved" && $0.platform != "cloud" }
            guard CoreMemoryStore.syncGroupKeyDecision(wrappedKeyPresent: false, localKeyHeld: false, anotherApprovedDeviceExists: anotherApprovedDeviceExists) == .generate else {
                return
            }
            guard let groupKey = CoreMemoryStore.generateSyncGroupKey() else {
                throw SyncStateError.cryptoFailed
            }
            try keys.saveGroupKey(groupKey)
        }
    }

    private func unwrapAndPersist(wrappedGroupKey: String, devicePublicKeyBase64: String) async throws {
        guard let syncClient, let signIn else { return }
        let deviceSecretKeyBase64 = try loadOrThrowDeviceSecretKey()
        let idToken = try await signIn.validIdToken()
        let candidates = try await syncClient.listDevices(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
        for candidate in candidates where candidate.publicKey != devicePublicKeyBase64 && candidate.status == "approved" {
            if let groupKey = CoreMemoryStore.unwrapSyncGroupKey(
                recipientSecretKeyBase64: deviceSecretKeyBase64,
                senderPublicKeyBase64: candidate.publicKey,
                wrappedGroupKeyBase64: wrappedGroupKey
            ) {
                try keys.saveGroupKey(groupKey)
                return
            }
        }
        // None of the current approved devices' public keys successfully
        // unwrapped it — leave no group key stored; the caller sees
        // `.waitingForGroupKey` and the polling loop will retry.
    }

    // MARK: - A library begun again gets a new identity (#1510)

    /// The open library's epoch, as core read it at launch. It does not change while the app runs.
    private var openLibrary: String?
    private var handoverInFlight = false
    private var handoverFailure: Error?
    /// The old id and the new one, when the identity is replaced: the app moves what names this computer.
    var onIdentityReplaced: ((_ old: String, _ new: String) -> Void)?
    /// Puts a replaced id on record in the library, to be marked as removed on the relay. False: try again later.
    var recordReplacedDevice: ((_ old: String) async -> Bool)?

    /// Once per launch, after the database opens and before anything is stamped with a device id. A library begun again
    /// under this key (Delete everything, the data folder removed by hand) gets a new key; the old one is kept aside for
    /// `finishIdentityHandover`. `read` is core `library_identity`. No network.
    func adoptLibrary(read: (_ recorded: String?, _ deviceId: String, _ restoreUnsettled: Bool) -> LibraryCheck?) {
        do {
            let deviceId = try ensureDeviceKeypair()
            // A record that cannot be read is not the same as none: nothing is decided.
            let recorded = try keys.loadLibraryRecord()
            let unsettled = syncPausedForRestore || recoveryRestoreHold || recoveryEnrolPending
            guard let check = read(recorded, deviceId, unsettled) else { return }
            openLibrary = check.library
            switch check.decision {
            case .unchanged: return
            case .record: try keys.saveLibraryRecord(check.record(deviceId: deviceId))
            case .replace: try replaceIdentity(deviceId, library: check.library)
            }
        } catch {
            log.error("checking the library's identity failed: \(String(describing: error), privacy: .public)")
        }
    }

    /// A restore's hold is over with the open library staying: it is the key's library from here.
    private func recordOpenLibrary() {
        guard let openLibrary, let deviceId = (try? loadExistingDevicePublicKey()) ?? nil else { return }
        try? keys.saveLibraryRecord(LibraryCheck(decision: .record, library: openLibrary).record(deviceId: deviceId))
    }

    /// Each step leaves a state the next launch reads right: the old key is aside before the new one is current, and a
    /// record that was not written names a key that is no longer current, so nothing is replaced twice.
    private func replaceIdentity(_ old: String, library: String) throws {
        guard let current = try keys.loadDeviceSecretKey(), let generated = CoreMemoryStore.generateSyncDeviceKeypair() else {
            throw SyncStateError.cryptoFailed
        }
        // A removed computer keeps the old key even with no group key: it is what says the new one may not ask (#1339).
        if try keys.loadGroupKey() == nil, !removedFromSync {
            // Sync was never set up here, or the account is gone: there is nothing to hand over.
            try keys.deleteReplacedDeviceSecretKey()
        } else if try keys.loadReplacedDeviceSecretKey() == nil {
            // One already aside is the identity the account last approved: it stays.
            try keys.saveReplacedDeviceSecretKey(current)
        }
        try keys.saveDeviceSecretKey(generated.secretKeyBase64)
        log.notice("sync: the library was begun again; this computer has a new sync identity")
        onIdentityReplaced?(old, generated.publicKeyBase64)
        try keys.saveLibraryRecord(LibraryCheck(decision: .record, library: library).record(deviceId: generated.publicKeyBase64))
    }

    private func replacedDevicePublicKey() throws -> String? {
        try keys.loadReplacedDeviceSecretKey().flatMap { CoreMemoryStore.syncDevicePublicKey(secretKeyBase64: $0) }
    }

    /// Hands a replaced identity over: the new key asks to replace the old entry, the old key approves it (which removes
    /// the old entry), and the old key is dropped. Every step can be done again after a stop at any point. True when
    /// nothing stands in the way of signing in with the current key; while false, nothing syncs.
    ///
    /// The old key signs in first. A new key has no account to the server when the account was deleted from another
    /// computer, and would be given a new one.
    ///
    /// A computer that was removed from sync does not ask to join by itself (#1339): while its old key answers
    /// "revoked", it stays removed and the new key is not sent. `asked` is the "Ask to Join Again" button.
    func finishIdentityHandover(asked: Bool = false) async -> Bool {
        handoverFailure = nil
        let oldSecret: String
        do {
            guard let kept = try keys.loadReplacedDeviceSecretKey() else { return true }
            oldSecret = kept
        } catch {
            handoverFailure = error
            return false
        }
        // A restore's enrolment decides for itself: it signs out every earlier identity.
        if recoveryRestoreHold || recoveryEnrolPending { return true }
        guard !handoverInFlight, let signIn, let syncClient else { return false }
        handoverInFlight = true
        defer { handoverInFlight = false }
        do {
            guard let oldKey = CoreMemoryStore.syncDevicePublicKey(secretKeyBase64: oldSecret) else { throw SyncStateError.cryptoFailed }
            let newKey = try loadOrThrowDevicePublicKey()
            // The new key was never saved: nothing was replaced, and this entry is the one in use. Revoke nothing.
            if newKey == oldKey {
                try keys.deleteReplacedDeviceSecretKey()
                return true
            }
            let heldGroupKey = try keys.loadGroupKey()
            if heldGroupKey == nil, !removedFromSync { return await retireReplacedIdentity(oldKey) }
            let idToken = try await signIn.validIdToken()
            // The old entry is not approved (removed elsewhere, or never approved): the new key asks to join as any
            // new computer does, and waits for approval.
            do {
                guard case .approved = try await syncClient.authenticateGoogle(idToken: idToken, devicePublicKey: oldKey) else {
                    return await retireReplacedIdentity(oldKey)
                }
            } catch where Self.isAccountDeleted(error) {
                await signOutOfDeletedAccount(error)
                return false
            } catch where Self.isRevoked(error) {
                // Revoked by this handover's own approval, stopped before the old key was dropped? Listing answers
                // only to an approved key and enrols nothing.
                if try await isApproved(newKey, idToken: idToken) { return await retireReplacedIdentity(oldKey) }
                if asked { return await retireReplacedIdentity(oldKey) }
                removedFromSync = true
                return false
            }
            guard let groupKey = heldGroupKey else { return await retireReplacedIdentity(oldKey) }
            var devices = try await syncClient.listDevices(idToken: idToken, devicePublicKey: oldKey)
            guard let old = devices.first(where: { $0.publicKey == oldKey }) else { throw SyncAPIError.malformedResponse }
            if devices.first(where: { $0.publicKey == newKey })?.status != "approved" {
                try await syncClient.swapDevice(idToken: idToken, devicePublicKey: newKey, replaceDeviceId: old.id)
                if let name = old.name, !name.isEmpty {
                    try? await syncClient.setDeviceName(idToken: idToken, devicePublicKey: newKey, name: name)
                }
                devices = try await syncClient.listDevices(idToken: idToken, devicePublicKey: oldKey)
                guard let new = devices.first(where: { $0.publicKey == newKey }),
                      let wrapped = CoreMemoryStore.wrapSyncGroupKey(
                          senderSecretKeyBase64: oldSecret, recipientPublicKeyBase64: newKey, groupKeyBase64: groupKey)
                else { throw SyncStateError.cryptoFailed }
                try await syncClient.approveDevice(idToken: idToken, devicePublicKey: oldKey, targetDeviceId: new.id, wrappedGroupKey: wrapped)
            }
            guard case .approved = try await syncClient.authenticateGoogle(idToken: idToken, devicePublicKey: newKey) else {
                throw SyncAPIError.malformedResponse
            }
            // The approval removes the old entry. If that part failed, remove it now.
            devices = try await syncClient.listDevices(idToken: idToken, devicePublicKey: newKey)
            if let left = devices.first(where: { $0.publicKey == oldKey }), left.status != "revoked" {
                try await syncClient.revoke(idToken: idToken, devicePublicKey: newKey, targetDeviceId: left.id)
            }
            return await retireReplacedIdentity(oldKey)
        } catch {
            handoverFailure = error
            log.log("sync: handing over to the new identity will be tried again: \(String(describing: error), privacy: .public)")
            return false
        }
    }

    /// False when the server refuses the key; any other failure is thrown.
    private func isApproved(_ key: String, idToken: String) async throws -> Bool {
        guard let syncClient else { return false }
        do {
            _ = try await syncClient.listDevices(idToken: idToken, devicePublicKey: key)
            return true
        } catch SyncAPIError.httpError(403, _) {
            return false
        }
    }

    private func retireReplacedIdentity(_ oldKey: String) async -> Bool {
        if let recordReplacedDevice, !(await recordReplacedDevice(oldKey)) { return false }
        do {
            try keys.deleteReplacedDeviceSecretKey()
            return true
        } catch {
            handoverFailure = error
            return false
        }
    }

    private static func isRevoked(_ error: Error) -> Bool {
        guard let apiError = error as? SyncAPIError else { return false }
        return CoreMemoryStore.syncWorkerErrorCode(apiError) == "device_revoked"
    }

    // MARK: - Restore on a new computer (recovery enrolment, backups task c3)

    /// A fresh ID token and this computer's device key for the restore calls. Works while this computer is not
    /// approved (the recovery routes take the Google token only). Nil when signed out or there is no device key.
    func recoveryCredentials() async -> (idToken: String, deviceKey: String)? {
        guard let signIn, let key = (try? loadExistingDevicePublicKey()) ?? nil else { return nil }
        guard let token = try? await signIn.validIdToken() else { return nil }
        return (token, key)
    }

    /// Call just before the enrolment is sent: the waiting poll stops and the unsaved-key marker is set.
    func beginRecoveryEnrol() {
        // The restored library is another one by design, not one begun again.
        try? keys.deleteLibraryRecord()
        stopWaitingPoll()
        recoveryEnrolInFlight = true
        recoveryEnrolPending = true
    }

    /// The enrolment did not go through (`mayHaveEnrolled` false: the server refused it, so nothing changed) or its
    /// answer is unknown (true: the marker stays, so no key is made until the person restores again).
    func endRecoveryEnrolWithoutKey(mayHaveEnrolled: Bool) {
        recoveryEnrolInFlight = false
        if !mayHaveEnrolled {
            recoveryEnrolPending = false
            // Nothing was restored: the open library is still the key's.
            if !recoveryRestoreHold { recordOpenLibrary() }
        }
    }

    /// Saves the sync key the enrolment returned, before anything else can run, and holds sync until the person has
    /// chosen. Throws (and keeps the marker) if the Keychain refuses the key.
    func saveRecoveredKey(_ enrollment: RecoveredEnrollment) throws {
        try keys.saveGroupKey(enrollment.groupKey.base64EncodedString())
        // The database this computer starts on: a later sign-in to a different one (after another computer started fresh)
        // is then a rejoin. Without it a restored computer would never notice.
        if defaults.string(forKey: Self.lastSyncDatabaseUrlKey) == nil {
            defaults.set(enrollment.tursoDatabaseUrl, forKey: Self.lastSyncDatabaseUrlKey)
        }
        // The enrolment signed out every earlier device, a replaced identity included.
        try keys.deleteLibraryRecord()
        try keys.deleteReplacedDeviceSecretKey()
        recoveryRestoreHold = true
        recoveryEnrolPending = false
        recoveryEnrolInFlight = false
    }

    /// The person has chosen (no backups, Cancel at the picker, or a restored library kept): sync starts as for any
    /// signed-in computer, with the token the enrolment returned.
    func releaseRecoveryHold(_ enrollment: RecoveredEnrollment) async {
        recoveryRestoreHold = false
        recordOpenLibrary()
        guard let key = (try? loadExistingDevicePublicKey()) ?? nil else { return }
        try? await handle(result: .approved(tursoToken: enrollment.tursoToken, tursoDatabaseUrl: enrollment.tursoDatabaseUrl, wrappedGroupKey: nil), devicePublicKeyBase64: key)
    }

    /// See `RestoreSwapAfterLaunch.releaseHoldOfSwitchedRestore`.
    func endHoldOfSwitchedRestore() {
        recoveryRestoreHold = false
    }

    // MARK: - A restore over a library this computer already has (backups c4, spec 9.3)

    /// The restored library gets a new device identity: a new keypair, enrolled with the recovery key (which signs out
    /// every earlier device, this computer's old identity included). The old secret goes to a separate Keychain slot
    /// first, and is never overwritten while it is the only copy. Call just before the enrolment is sent.
    func rotateDeviceIdentityForRestore() throws {
        if let current = try keys.loadDeviceSecretKey(), try keys.loadPreviousDeviceSecretKey() == nil {
            try keys.savePreviousDeviceSecretKey(current)
        }
        guard let generated = CoreMemoryStore.generateSyncDeviceKeypair() else { throw SyncStateError.cryptoFailed }
        try keys.saveDeviceSecretKey(generated.secretKeyBase64)
    }

    /// The enrolment certainly did not go through: the old identity is this computer's identity again.
    func rollbackDeviceIdentityForRestore() throws {
        guard let previous = try keys.loadPreviousDeviceSecretKey() else { return }
        try keys.saveDeviceSecretKey(previous)
        try keys.deletePreviousDeviceSecretKey()
    }

    /// The device id (public key) this computer had before a restore over its library, while its secret is still kept.
    func previousDeviceIdentityPublicKey() -> String? {
        guard let secret = (try? keys.loadPreviousDeviceSecretKey()) ?? nil else { return nil }
        return CoreMemoryStore.syncDevicePublicKey(secretKeyBase64: secret)
    }

    /// The 30 days are over, or the restored library was kept: the old secret is no longer needed.
    func forgetPreviousDeviceIdentity() {
        try? keys.deletePreviousDeviceSecretKey()
    }

    /// After Start fresh: the server made a new, empty sync database and this computer keeps its group key. Sync goes on
    /// against the new database with the credentials the server just gave. Nothing is signed in again.
    func adoptFreshDatabase(tursoToken: String, tursoDatabaseUrl: String) {
        credentialsEpoch += 1
        defaults.set(tursoDatabaseUrl, forKey: Self.lastSyncDatabaseUrlKey)
        setStatus(.ready(tursoToken: tursoToken, tursoDatabaseUrl: tursoDatabaseUrl))
        lastAuthAt = Date()
        lastRenewAttemptAt = lastAuthAt
        waitingPollTask?.cancel()
        waitingPollTask = nil
    }

    /// The restored library is now the open one (the next launch after "Restart now"): sync starts as for any signed-in
    /// computer. The first round sends the old computer's unpushed rows from this library before it pushes anything of
    /// its own (sync-engine `restore_flush`, which runs first in every round and stops the round if it fails).
    func releaseRecoveryHoldAfterSwap() async {
        guard recoveryRestoreHold else { return }
        recoveryRestoreHold = false
        recordOpenLibrary()
        await silentResumeIfPossible()
    }

    /// The Devices panel's "Approve" action: wraps this device's group
    /// key for `device`'s public key and pushes it via
    /// `POST /v1/devices/:id/approve`.
    func approve(_ device: SyncDeviceRecord) async {
        guard let signIn, let syncClient else { return }
        actionError = nil
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let deviceSecretKeyBase64 = try loadOrThrowDeviceSecretKey()
            let groupKeyBase64 = try loadOrThrowGroupKey()
            guard let wrapped = CoreMemoryStore.wrapSyncGroupKey(
                senderSecretKeyBase64: deviceSecretKeyBase64,
                recipientPublicKeyBase64: device.publicKey,
                groupKeyBase64: groupKeyBase64
            ) else {
                actionError = String(localized: "Failed to wrap the group key for the new device.")
                return
            }
            let idToken = try await signIn.validIdToken()
            try await syncClient.approveDevice(idToken: idToken, devicePublicKey: devicePublicKeyBase64, targetDeviceId: device.id, wrappedGroupKey: wrapped)
            await refreshDevices()
        } catch {
            // Deliberately not `status = .error(...)` here — a failure
            // approving/re-sending a key to one peer shouldn't blow away
            // this device's own working `.ready` state and device list.
            actionError = userMessage(for: error)
        }
    }

    /// The Devices panel's "Revoke" action: removes `device`'s access via
    /// `POST /v1/devices/:id/revoke`. Works on this device's own row too
    /// (self-revocation) — no special-casing, matching the design's
    /// explicit decision.
    func revoke(_ device: SyncDeviceRecord) async {
        guard let signIn, let syncClient else { return }
        actionError = nil
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            try await syncClient.revoke(idToken: idToken, devicePublicKey: devicePublicKeyBase64, targetDeviceId: device.id)
            await refreshDevices()
        } catch {
            // Deliberately not `status = .error(...)` — matches `approve(_:)`'s
            // own reasoning: a failure revoking one peer shouldn't blow away
            // this device's own working `.ready` state and device list.
            actionError = userMessage(for: error)
        }
    }

    /// Settings → Devices → "Add Whimbrel Cloud": registers the cloud runner whose public key `whimbrel-cloud-runner
    /// init` printed, approved by this Mac with its own key and the group key. On success the provision values for the
    /// runner's host (shown once: the bundle carries the group key wrapped to the runner; never logged or stored).
    func registerRunner(publicKey: String) async -> Result<RunnerProvision, RunnerRegistrationError> {
        guard let signIn, let syncClient else { return .failure(.message(String(localized: "Turn on sync on this Mac first."))) }
        let key = publicKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return .failure(.notAKey) }
        do {
            let secret = try loadOrThrowDeviceSecretKey()
            let groupKey = try loadOrThrowGroupKey()
            let idToken = try await signIn.validIdToken()
            let provision = try await syncClient.registerRunner(
                idToken: idToken, deviceSecretKey: secret, runnerPublicKey: key, name: CloudRoutineCopy.runnerName, groupKey: groupKey
            )
            await refreshDevices()
            return .success(provision)
        } catch SyncAPIError.malformedResponse {
            return .failure(.notAKey)
        } catch let SyncAPIError.httpError(status, _) where status == 400 {
            return .failure(.notAKey)
        } catch let SyncAPIError.httpError(status, body) where status == 403 && body.contains("not available") {
            // The route's own 403 ("cloud routines are not available for this account"): this Mac stays signed in.
            return .failure(.message(String(localized: "Whimbrel Cloud is not available for this account yet.")))
        } catch let SyncAPIError.httpError(status, _) where status == 409 {
            return .failure(.message(String(localized: "This Whimbrel Cloud is already on your account. To add it again, remove it from the list, run its setup again and paste the new key.")))
        } catch {
            return .failure(.message(userMessage(for: error)))
        }
    }

    /// The Worker URL the runner's host needs (`RUNNER_WORKER_URL`).
    var workerURL: String { syncClient?.workerURL ?? "" }

    /// The name a Mac waiting for approval gives its row: the name saved in Settings, else the computer's name (as set in System
    /// Settings, e.g. "Mike's MacBook Pro"), at most 64 characters. With a name, approving this Mac removes the entry an earlier
    /// install of it left behind (#1279).
    nonisolated static func nameWhilePending(saved: String, hostName: String?) -> String? {
        let candidates = [saved, hostName ?? ""].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        guard let name = candidates.first(where: { !$0.isEmpty }) else { return nil }
        return String(name.prefix(64))
    }

    /// Best effort: a failure only means the approving device shows this Mac unnamed and its old entry stays.
    private func sendNameWhilePending(devicePublicKeyBase64: String) async {
        guard let signIn, let syncClient, let name = Self.nameWhilePending(saved: deviceName, hostName: SCDynamicStoreCopyComputerName(nil, nil) as String?) else {
            return
        }
        do {
            let idToken = try await signIn.validIdToken()
            try await syncClient.setDeviceName(idToken: idToken, devicePublicKey: devicePublicKeyBase64, name: name)
        } catch {
            log.log("naming this Mac while it waits for approval failed: \(error.localizedDescription, privacy: .public)")
        }
    }

    /// The Devices panel's "Save" action for this device's own name.
    /// Pushes `deviceName`'s current value via `POST /v1/devices/name`,
    /// then refreshes `devices` so the Devices panel (and, indirectly,
    /// Timeline's device-attribution labels) pick up the change without
    /// waiting for the next 5-second poll tick.
    func saveDeviceName() async {
        guard let signIn, let syncClient else { return }
        let trimmed = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        actionError = nil
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            try await syncClient.setDeviceName(idToken: idToken, devicePublicKey: devicePublicKeyBase64, name: trimmed)
            await refreshDevices()
        } catch {
            actionError = userMessage(for: error)
        }
    }

    // MARK: - The device limit: swap, waitlist, fresh start; and deleting the account

    /// The waitlist's checkboxes, in order, with the Worker's exact `wants` strings.
    static let waitlistOptions: [(label: String, want: String)] = [
        ("More devices", "more_devices"),
        ("Routines that run while my computer is closed", "routines_while_closed"),
        ("Notifications on my phone", "phone_notifications"),
        ("Backups", "backups"),
    ]

    /// The holder's name; without one, "your other computer" (or "Your…" to start a sentence).
    static func holderDisplayName(_ holder: LimitHolder?, kind: String, sentenceStart: Bool = false) -> String {
        if let name = holder?.name { return name }
        let fallback = kind == "phone" ? "your other phone" : "your other computer"
        return sentenceStart ? fallback.prefix(1).uppercased() + fallback.dropFirst() : fallback
    }

    /// `holderName` to start a sentence: only the fallback is capitalised, never a real name ("iMac").
    static func holderAtSentenceStart(_ holderName: String) -> String {
        ["your other computer", "your other phone"].contains(holderName) ? holderName.prefix(1).uppercased() + holderName.dropFirst() : holderName
    }

    static func limitMessage(kind: String, holders: [LimitHolder]) -> String {
        "Whimbrel's free sync includes one computer and one phone. \(holderDisplayName(holders.first, kind: kind, sentenceStart: true)) is your synced \(kind == "phone" ? "phone" : "computer")."
    }

    static func swapWaitingMessage(holderName: String) -> String {
        "Approve this computer on \(holderName) or on your phone."
    }

    static func freshStartWarning(holderName: String) -> String {
        "No other device can unlock your synced data. Starting fresh makes a new encryption key and clears the copy on the sync server. This computer uploads what it has; anything that was only on \(holderName) or only on the server will not come back. Nothing on any of your devices is deleted."
    }

    /// "Use this computer instead": this computer becomes a pending swap for `holder`, which keeps
    /// syncing until it (or the phone) approves this one.
    func swap(replacing holder: LimitHolder) async {
        guard let signIn, let syncClient else { return }
        actionError = nil
        swapInFlight = true
        defer { swapInFlight = false }
        guard await finishIdentityHandover() else { return }
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            try await syncClient.swapDevice(idToken: idToken, devicePublicKey: devicePublicKeyBase64, replaceDeviceId: holder.id)
            setStatus(.waitingForApproval)
            swapHolderName = Self.holderDisplayName(holder, kind: "computer")
            startWaitingPollIfNeeded(devicePublicKeyBase64: devicePublicKeyBase64)
        } catch {
            actionError = userMessage(for: error)
        }
    }

    /// "Join the waitlist" with the checked `wants` (unknown values are dropped). False, and
    /// nothing sent, when none is checked or the call fails (`actionError` says why).
    func joinWaitlist(wants: Set<String>) async -> Bool {
        let sent = Self.waitlistOptions.map(\.want).filter(wants.contains)
        guard !sent.isEmpty, let signIn, let syncClient else { return false }
        actionError = nil
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            try await syncClient.joinWaitlist(idToken: idToken, devicePublicKey: devicePublicKeyBase64, wants: sent)
            return true
        } catch {
            actionError = userMessage(for: error)
            return false
        }
    }

    /// The fresh start, from a pending swap whose old computer isn't available: the Worker makes
    /// a new, empty sync database and approves this computer with no key. Then, in order: the old
    /// group key goes, the push cursor goes to 0 (so everything local uploads), and the usual
    /// first-device path makes a new key, never while another approved device exists.
    func startFresh() async {
        guard let signIn, let syncClient else { return }
        actionError = nil
        freshStartInFlight = true
        defer { freshStartInFlight = false }
        stopWaitingPoll()
        guard await finishIdentityHandover() else { return }
        // A new library has a new key: a half-finished recovery restore no longer applies.
        recoveryEnrolPending = false
        recoveryRestoreHold = false
        var devicePublicKeyBase64: String?
        do {
            let publicKey = try loadOrThrowDevicePublicKey()
            devicePublicKeyBase64 = publicKey
            let idToken = try await signIn.validIdToken()
            var result: GoogleAuthResult
            freshStartPending = true
            do {
                result = try await syncClient.resetAccount(idToken: idToken, devicePublicKey: publicKey)
            } catch where Self.resetMayHaveSucceeded(error) {
                // The reset may have gone through with the reply lost: auth says which. If it
                // says pending, the flag stays set so a later approval still cleans up.
                result = try await syncClient.authenticateGoogle(idToken: idToken, devicePublicKey: publicKey)
            } catch {
                if case let SyncAPIError.httpError(status, _) = error, (400...499).contains(status), status != 409 {
                    freshStartPending = false
                }
                throw error
            }
            // `handle` drops the old key and resets the cursor (`freshStartPending`), then makes
            // the new key on the first-device path.
            try await handle(result: result, devicePublicKeyBase64: publicKey)
        } catch {
            actionError = userMessage(for: error)
        }
        freshStartInFlight = false
        switch status {
        case .waitingForApproval, .waitingForGroupKey:
            if let devicePublicKeyBase64 { startWaitingPollIfNeeded(devicePublicKeyBase64: devicePublicKeyBase64) }
        default: break
        }
    }

    /// A lost reply or a 5xx after the Worker may have switched databases; 503 `account_deleting`
    /// is a definite refusal.
    private static func resetMayHaveSucceeded(_ error: Error) -> Bool {
        switch error as? SyncAPIError {
        case .networkError, .malformedResponse: return true
        case let .httpError(status, body): return (500...599).contains(status) && !body.contains("account_deleting")
        case nil: return false
        }
    }

    /// "Delete my sync account…": the Worker deletes the sync database and every device's access.
    /// Locally the group key and the Google sign-in go; the device keypair stays (it is this
    /// Mac's identity on its own rows), and the push cursor goes to 0 so a later sign-in uploads
    /// everything to the new account. 503 `account_deleting` reads as "try again later".
    func deleteSyncAccount() async {
        guard let signIn, let syncClient else { return }
        actionError = nil
        // The account knows the replaced key until it is handed over (#1510).
        guard await finishIdentityHandover() else {
            actionError = handoverFailure.map { userMessage(for: $0) }
            return
        }
        // Set before the call, like `freshStartPending`: if the app dies with the call in
        // flight, the next launch still probes before any auth.
        deletePending = true
        deleteInFlight = true
        defer { deleteInFlight = false }
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            try await syncClient.deleteAccount(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
        } catch where Self.resetMayHaveSucceeded(error) {
            deletePending = true
            // The reply was lost: the account may be gone. Until that is known, nothing may call
            // auth, which would make a new account on the old key.
            _ = await settlePendingDelete()
            return
        } catch {
            deletePending = false
            actionError = userMessage(for: error)
            return
        }
        await clearAfterDeletion()
    }

    enum PendingDeleteOutcome { case exists, gone, unknown, needsSignIn }

    /// Asks the Worker whether the account still exists (an approved device can list devices).
    /// - exists: the flag clears and the caller may go on.
    /// - gone (403, or no device keypair, so nothing can prove otherwise): the local cleanup runs
    ///   and the flag clears; the old group key is deleted, so a later enrolment starts fresh.
    /// - needsSignIn: the stored Google sign-in is dead; the status goes to `.notSignedIn` so
    ///   Enable Sync (interactive) can settle it.
    /// - unknown: an error status that says so.
    /// `keepSignIn` (from Enable Sync) keeps the sign-in it just made and its status.
    private func settlePendingDelete(keepSignIn: Bool = false) async -> PendingDeleteOutcome {
        guard let signIn, let syncClient else { return .unknown }
        do {
            // With a handover owed, the account knows the replaced key, not this one (#1510).
            let devicePublicKeyBase64 = try replacedDevicePublicKey() ?? loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            _ = try await syncClient.listDevices(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
            deletePending = false
            actionError = String(localized: "Your sync account wasn't deleted. Try again.")
            return .exists
        } catch let SyncAPIError.httpError(403, body) where body.contains("device not approved") {
            // The Worker's answer for an account (or device) that no longer exists.
            await clearAfterDeletion(keepSignIn: keepSignIn)
            return .gone
        } catch let SyncAPIError.httpError(403, body) {
            // "email not allowed" and the like: no answer about the account; the flag stays.
            setStatus(.error(userMessage(for: SyncAPIError.httpError(status: 403, body: body))))
            return .unknown
        } catch SyncStateError.noDeviceKeypair {
            await clearAfterDeletion(keepSignIn: keepSignIn)
            return .gone
        } catch GoogleOAuthError.notAuthorized, GoogleOAuthError.refreshTokenRevoked {
            setStatus(.notSignedIn)
            return .needsSignIn
        } catch {
            setStatus(.error("Whimbrel couldn't confirm that your sync account was deleted. It will check again the next time it opens, or when you click Try Again."))
            return .unknown
        }
    }

    private static func isAccountDeleted(_ error: Error) -> Bool {
        if case let SyncAPIError.httpError(403, body) = error { return body.contains("account_deleted") }
        return false
    }

    /// Deleted from another device: sign out of sync and drop the key. Meetings and notes on this Mac stay.
    private func signOutOfDeletedAccount(_ error: Error) async {
        await clearAfterDeletion()
        setStatus(.error(userMessage(for: error)))
    }

    private func clearAfterDeletion(keepSignIn: Bool = false) async {
        stopWaitingPoll()
        try? keys.deleteGroupKey()
        // No account, so no old entry to remove.
        try? keys.deleteReplacedDeviceSecretKey()
        // No account left to be removed from.
        removedFromSync = false
        if !keepSignIn { signIn?.deleteStoredTokens() }
        if !(await resetPushCursor()) {
            log.error("deleteSyncAccount: resetting the push cursor failed; a later account starts from the old cursor")
        }
        deletePending = false
        freshStartPending = false
        actionError = nil
        lastAuthAt = nil
        lastRenewAttemptAt = nil
        setDevices([])
        devicesLoaded = false
        planPollTask?.cancel()
        planPollTask = nil
        plan = nil
        PlusCopy.isPlusAccount.isOn = false
        planReadFailed = false
        if !keepSignIn { setStatus(.notSignedIn) }
        onSyncReset?()
    }

    func stopWaitingPoll() {
        waitingPollTask?.cancel()
        waitingPollTask = nil
    }

    func startDevicesPolling() {
        stopDevicesPolling()
        planReadRetries = 0
        devicesPollTask = Task { [weak self] in
            while !Task.isCancelled {
                await self?.refreshDevices()
                await self?.retryPlanReadIfNeeded()
                try? await Task.sleep(nanoseconds: Self.devicesPollIntervalSeconds * 1_000_000_000)
            }
        }
    }

    func stopDevicesPolling() {
        devicesPollTask?.cancel()
        devicesPollTask = nil
    }

    func refreshDevices() async {
        guard let signIn, let syncClient else { return }
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            let fetched = try await syncClient.listDevices(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
            setDevices(fetched)
        } catch {
            noteIfRemoved(error)
            // A transient poll failure shouldn't blow away the last-known
            // device list or surface as a hard error — just skip this tick.
        }
    }

    // MARK: - Cloud plan: Upgrade (Stripe Checkout) and Manage (Stripe portal)

    func refreshPlan() async {
        guard let signIn, let billing else {
            // Unconfigured build: no read can ever happen, so say so instead of staying on "Checking your plan…".
            if plan == nil, !planReadFailed { planReadFailed = true }
            return
        }
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            let fetched = try await billing.accountPlan(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
            if plan != fetched { plan = fetched }
            PlusCopy.isPlusAccount.isOn = fetched.isPlus
            planReadRetries = 0
            if planReadFailed { planReadFailed = false }
            // Cloud lifts the device limit, even when it lands after the plan poll ended.
            if fetched.isCloud, case .deviceLimit = status {
                await silentResumeIfPossible()
            }
        } catch {
            // Keep the last plan; the next open or poll tick tries again.
            if plan == nil, !planReadFailed { planReadFailed = true }
        }
    }

    /// While no plan is held at `.ready` or the device limit, re-reads it on the devices-poll
    /// tick, up to `planReadMaxRetries` times per Settings visit.
    private func retryPlanReadIfNeeded() async {
        guard plan == nil, planReadRetries < Self.planReadMaxRetries else { return }
        switch status {
        case .ready, .deviceLimit: break
        default: return
        }
        planReadRetries += 1
        await refreshPlan()
    }

    /// Opens Stripe Checkout for `interval` ("month" or "year") in the browser. `plan` is "plus"
    /// for Plus and nil for Cloud.
    func upgrade(interval: String, plan: String? = nil) async {
        await openBilling(plus: plan == "plus") { billing, idToken, key in
            try await billing.checkoutURL(idToken: idToken, devicePublicKey: key, interval: interval, plan: plan)
        }
    }

    /// Opens the Stripe customer portal in the browser.
    func manageSubscription() async {
        await openBilling { billing, idToken, key in
            try await billing.portalURL(idToken: idToken, devicePublicKey: key)
        }
    }

    private func openBilling(plus: Bool = false, _ fetchURL: (SyncBilling, String, String) async throws -> URL) async {
        guard let signIn, let billing else { return }
        billingError = nil
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            let url = try await fetchURL(billing, idToken, devicePublicKeyBase64)
            NSWorkspace.shared.open(url)
            startPlanPoll()
        } catch let SyncAPIError.httpError(status, body)
            where status == 409 && body.contains("already_cloud") {
            // The error code keeps its old name; it means any paid plan, Cloud or Plus.
            billingError = String(localized: "You already have a paid plan.")
            await refreshPlan()
        } catch let SyncAPIError.httpError(status, body)
            where plus && status == 503 && body.contains("billing_unavailable") {
            billingError = String(localized: "Plus isn't available yet. Try again later.")
            await refreshPlan()  // a stale plus_available hides the Plus buttons
        } catch let SyncAPIError.httpError(status, body)
            where (status == 409 && body.contains("no_subscription"))
            || (status == 503 && body.contains("billing_unavailable")) {
            // The plan here was stale (already Cloud, no longer Cloud, or billing off): show the
            // server's, which moves or hides the buttons.
            await refreshPlan()
        } catch SyncAPIError.httpError(502, _) {
            billingError = String(localized: "Couldn't reach Stripe. Try again in a minute.")
        } catch SyncAPIError.httpError(429, _) {
            billingError = String(localized: "Too many tries. Try again in a few minutes.")
        } catch {
            billingError = userMessage(for: error)
        }
    }

    /// After Stripe opens in the browser: re-reads the plan every few seconds and whenever
    /// Whimbrel comes back to the front, until it changes or 15 minutes pass. Becoming Cloud at
    /// the device limit retries the sign-in, which now enrolls this computer.
    private func startPlanPoll() {
        planPollTask?.cancel()
        planPollTask = Task { [weak self] in
            guard let self else { return }
            if self.plan == nil { await self.refreshPlan() }
            let start = self.plan
            let activation = NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in await self?.refreshPlan() }
            }
            defer { NotificationCenter.default.removeObserver(activation) }
            let deadline = Date().addingTimeInterval(Self.planPollDuration)
            while !Task.isCancelled, Date() < deadline {
                try? await Task.sleep(nanoseconds: Self.planPollIntervalSeconds * 1_000_000_000)
                guard !Task.isCancelled else { return }
                await self.refreshPlan()
                // Without a starting plan, only Cloud counts as a change.
                let changed = start == nil ? self.plan?.isCloud == true : self.plan != start
                // refreshPlan already resumed past the device limit if the plan is Cloud.
                guard changed else { continue }
                break
            }
            // A cancelled task's slot may already hold its successor.
            if !Task.isCancelled { self.planPollTask = nil }
        }
    }

    /// Polls `POST /v1/auth/google` while this device is `waitingForApproval`/
    /// `waitingForGroupKey`. Backs off (doubling, capped at
    /// `waitingPollMaxIntervalSeconds`) after each transient failure and
    /// resets to the baseline interval after any successful tick, so a
    /// prolonged outage doesn't hammer the Worker at the base cadence
    /// indefinitely.
    private func startWaitingPollIfNeeded(devicePublicKeyBase64: String) {
        guard waitingPollTask == nil, !freshStartInFlight else { return }
        waitingPollTask = Task { [weak self] in
            guard let self else { return }
            var intervalSeconds = Self.waitingPollIntervalSeconds
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: intervalSeconds * 1_000_000_000)
                guard !Task.isCancelled, let signIn = self.signIn, let syncClient = self.syncClient else { return }
                do {
                    let idToken = try await signIn.validIdToken()
                    let result = try await syncClient.authenticateGoogle(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
                    // Stopped while the call was in flight (a fresh start took over): a stale result.
                    guard !Task.isCancelled, !self.freshStartInFlight else {
                        // Stopped by a fresh start: let a later start run (a cancelled task's
                        // slot may already hold its successor, so leave that alone).
                        if !Task.isCancelled { self.waitingPollTask = nil }
                        return
                    }
                    try await self.handle(result: result, devicePublicKeyBase64: devicePublicKeyBase64)
                    if case .ready = self.status {
                        return
                    }
                    intervalSeconds = Self.waitingPollIntervalSeconds
                } catch {
                    guard !Task.isCancelled, !self.freshStartInFlight else {
                        // Stopped by a fresh start: let a later start run (a cancelled task's
                        // slot may already hold its successor, so leave that alone).
                        if !Task.isCancelled { self.waitingPollTask = nil }
                        return
                    }
                    self.noteIfRemoved(error)
                    if Self.isAccountDeleted(error) {
                        self.waitingPollTask = nil
                        await self.signOutOfDeletedAccount(error)
                        return
                    }
                    if self.isPermanentFailure(error) {
                        self.setStatus(.error(self.userMessage(for: error)))
                        self.waitingPollTask = nil
                        return
                    }
                    // transient failure (network blip, 502, etc.) — keep
                    // polling, back off instead of hammering, don't surface
                    // an error on every missed tick
                    intervalSeconds = min(intervalSeconds * 2, Self.waitingPollMaxIntervalSeconds)
                }
            }
        }
    }

    /// `@Published` fires `objectWillChange` on every assignment regardless
    /// of equality, and `AppState` merges `syncState.objectWillChange` into
    /// its own app-wide publisher — so an unguarded `status =`/`devices =`
    /// on every poll tick (every 3-5s while a device is pending, or the
    /// Devices panel is open) would re-render the whole app that often,
    /// Settings open or not. Guarding on equality here keeps polling from
    /// being observable at all when nothing actually changed.
    private func setStatus(_ newValue: SyncStatus) {
        switch newValue {
        // The swap is over (approved, abandoned or failed).
        case .ready, .notSignedIn, .deviceLimit, .error: if swapHolderName != nil { swapHolderName = nil }
        default: break
        }
        // Approved again: the server took this device back (`removedFromSync`).
        if case .ready = newValue, removedFromSync { removedFromSync = false }
        if case .ready = newValue, requestAgainFailure != nil { requestAgainFailure = nil }
        guard status != newValue else { return }
        if case .notSignedIn = newValue {
            PlusCopy.isPlusAccount.isOn = false
            planReadAtReady = false
        }
        status = newValue
        updateWhimbrelCredentialsRefresh()
        // Once per sign-in, as soon as sync is ready: a Plus plan bought elsewhere (website,
        // Windows, another Mac) reaches the one-time "Use Whimbrel AI?" prompt without a
        // visit to Settings. Not polled, and later status changes do not read again.
        if case .ready = newValue, !planReadAtReady {
            planReadAtReady = true
            Task { [weak self] in await self?.refreshPlan() }
        }
    }

    // MARK: - Whimbrel AI: credentials and credit

    /// While `.ready`: keeps `whimbrelCredentials` fresh. It refreshes every 30 minutes, and
    /// sooner whenever less than 10 minutes of the token are left. Otherwise: clears them
    /// and the balance.
    private func updateWhimbrelCredentialsRefresh() {
        if case .ready = status {
            guard whimbrelRefreshTask == nil else { return }
            whimbrelRefreshTask = Task { [weak self] in
                while !Task.isCancelled {
                    guard let self else { return }
                    if self.whimbrelBackgroundRefreshDue {
                        await self.refreshWhimbrelCredentials(minimumValidity: Self.whimbrelBackgroundMinimumValidity)
                    }
                    try? await Task.sleep(for: .seconds(self.whimbrelNextRefreshDelay))
                }
            }
        } else {
            whimbrelRefreshTask?.cancel()
            whimbrelRefreshTask = nil
            aiBalancePollTask?.cancel()
            aiBalancePollTask = nil
            whimbrelCredentials = nil
            whimbrelCredentialsAt = nil
            whimbrelCredentialsExpiry = nil
            if aiBalance != nil { aiBalance = nil }
        }
    }

    /// Seconds until the cached token's `exp`; 0 when there is none or it is unknown.
    private var whimbrelSecondsLeft: TimeInterval {
        guard whimbrelCredentials != nil, let expiry = whimbrelCredentialsExpiry else { return 0 }
        return expiry.timeIntervalSinceNow
    }

    private var whimbrelBackgroundRefreshDue: Bool {
        guard let at = whimbrelCredentialsAt else { return true }
        return Date().timeIntervalSince(at) >= Self.whimbrelCredentialsMaxAge
            || whimbrelSecondsLeft < Self.whimbrelBackgroundMinimumValidity
    }

    /// Until the next background check: 30 minutes, or until 10 minutes before `exp` if
    /// that is sooner; at least 30 seconds, so a failing refresh doesn't spin.
    private var whimbrelNextRefreshDelay: TimeInterval {
        let untilLow = whimbrelSecondsLeft - Self.whimbrelBackgroundMinimumValidity
        return max(30, min(Self.whimbrelCredentialsMaxAge, untilLow))
    }

    /// Reads an ID token with more than `minimumValidity` seconds left (refreshed when not)
    /// and the device key. A failure keeps the last pair; the next tick or Ask tries again.
    func refreshWhimbrelCredentials(minimumValidity: TimeInterval = SyncState.whimbrelAskMinimumValidity) async {
        guard let signIn, case .ready = status else { return }
        do {
            let deviceKey = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken(minimumValidity: minimumValidity)
            // Signed out while the token was being read.
            guard case .ready = status else { return }
            // Not @Published (a tuple): views that ask `hasKey(for: .whimbrel)` redraw on this.
            if whimbrelCredentials == nil { objectWillChange.send() }
            whimbrelCredentials = (idToken, deviceKey)
            whimbrelCredentialsAt = Date()
            whimbrelCredentialsExpiry = JWTExpiry.date(of: idToken)
        } catch {
            log.log("refreshWhimbrelCredentials: failed (\(String(describing: type(of: error)), privacy: .public))")
        }
    }

    /// Whether a Whimbrel request must refresh the credentials first: signed in, and none
    /// cached or 5 minutes or less left on the token. Checked before every Ask.
    var whimbrelCredentialsNeedRefresh: Bool {
        guard case .ready = status else { return false }
        return whimbrelSecondsLeft <= Self.whimbrelAskMinimumValidity
    }

    /// The account-deletion line for unspent Whimbrel AI credit, which deletion forfeits;
    /// nil when the last balance read is $0 or there is none.
    var aiCreditForfeitNote: String? {
        guard let micros = aiBalance?.balanceMicros, micros > 0 else { return nil }
        let amount = AIProvidersSettingsPane.dollars(micros: micros)
        return String(localized: "Your Whimbrel AI credit of \(amount) will be lost.")
    }

    func refreshAIBalance() async {
        guard let signIn, let billing, case .ready = status else { return }
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            let fetched = try await billing.aiBalance(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
            guard case .ready = status else { return }
            if aiBalance != fetched { aiBalance = fetched }
            if fetched.planTier != nil { PlusCopy.isPlusAccount.isOn = fetched.isPlus }
        } catch {
            // Keep the last balance; the next open or poll tick tries again.
        }
    }

    /// The models Whimbrel AI offers (`POST /v1/ai/models`), newest first. Throws when sync
    /// isn't `.ready` or the read fails; `RoutingSettings` then keeps its built-in list.
    func fetchAIModels() async throws -> [String] {
        guard let signIn, let billing, case .ready = status else { throw SyncAPIError.malformedResponse }
        let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
        let idToken = try await signIn.validIdToken()
        return try await billing.aiModels(idToken: idToken, devicePublicKey: devicePublicKeyBase64)
    }

    /// Opens Stripe Checkout for a Whimbrel AI credit pack ("10" or "25") in the browser,
    /// then re-reads the balance as Upgrade re-reads the plan.
    func buyAICredit(pack: String) async {
        guard let signIn, let billing else { return }
        aiBillingError = nil
        do {
            let devicePublicKeyBase64 = try loadOrThrowDevicePublicKey()
            let idToken = try await signIn.validIdToken()
            let url = try await billing.aiCheckoutURL(idToken: idToken, devicePublicKey: devicePublicKeyBase64, pack: pack)
            NSWorkspace.shared.open(url)
            startAIBalancePoll()
        } catch SyncAPIError.httpError(502, _) {
            aiBillingError = String(localized: "Couldn't reach Stripe. Try again in a minute.")
        } catch SyncAPIError.httpError(429, _) {
            aiBillingError = String(localized: "Too many tries. Try again in a few minutes.")
        } catch {
            aiBillingError = userMessage(for: error)
        }
    }

    /// After Checkout opens: re-reads the balance every 15 seconds and whenever Whimbrel comes
    /// back to the front, until it changes or 15 minutes pass (60 reads, inside the server's
    /// 120 an hour).
    private func startAIBalancePoll() {
        aiBalancePollTask?.cancel()
        aiBalancePollTask = Task { [weak self] in
            guard let self else { return }
            if self.aiBalance == nil { await self.refreshAIBalance() }
            let start = self.aiBalance
            let activation = NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in await self?.refreshAIBalance() }
            }
            defer { NotificationCenter.default.removeObserver(activation) }
            let deadline = Date().addingTimeInterval(Self.planPollDuration)
            while !Task.isCancelled, Date() < deadline {
                try? await Task.sleep(nanoseconds: Self.planPollIntervalSeconds * 1_000_000_000)
                guard !Task.isCancelled else { return }
                await self.refreshAIBalance()
                // Only the purchase counts: Whimbrel calls meanwhile lower the balance.
                if let now = self.aiBalance, let start,
                   now.balanceMicros <= start.balanceMicros, now.lastPurchaseMicros == start.lastPurchaseMicros { continue }
                if self.aiBalance != nil { break }
            }
            if !Task.isCancelled { self.aiBalancePollTask = nil }
        }
    }

    private func setDevices(_ newValue: [SyncDeviceRecord]) {
        if !devicesLoaded { devicesLoaded = true }
        guard devices != newValue else { return }
        devices = newValue
    }

    /// 401/403 are permanent for this device/account (bad token, email
    /// not allowed, device revoked) — retrying won't help, so polling
    /// should stop rather than hammering the server forever.
    private func isPermanentFailure(_ error: Error) -> Bool {
        guard let apiError = error as? SyncAPIError else { return false }
        return CoreMemoryStore.syncWorkerErrorIsPermanent(apiError)
    }

    private func userMessage(for error: Error) -> String {
        // Worker failures are worded by core/api::sync_ops::enrollment so every shell
        // says the same thing; the OAuth/Keychain cases below describe Swift types.
        if let apiError = error as? SyncAPIError, let message = CoreMemoryStore.syncWorkerErrorMessage(apiError) {
            return message
        }
        switch error {
        case GoogleOAuthError.notAuthorized, GoogleOAuthError.refreshTokenRevoked:
            return "You're not signed in. Click Enable Sync to sign in."
        case GoogleOAuthError.signInCancelled:
            return "Sign-in was cancelled."
        case GoogleOAuthError.timedOut:
            return "Sign-in timed out. Try again."
        case let GoogleOAuthError.authorizationDenied(reason):
            return String(localized: "Google sign-in was denied (\(reason)).")
        case GoogleOAuthError.tokenExchangeFailed, GoogleOAuthError.tokenRefreshFailed:
            return "Couldn't complete Google sign-in. Try again."
        case GoogleOAuthError.noRefreshTokenReturned, GoogleOAuthError.noIdTokenReturned:
            return String(localized: "Google didn't return the credentials sync needs. Try signing in again.")
        case GoogleOAuthError.keychainReadFailed, GoogleOAuthError.keychainWriteFailed:
            return "Couldn't access the Keychain. Check Keychain access for Whimbrel and try again."
        case GoogleOAuthError.loopbackListenerFailed:
            return "Couldn't start the local sign-in listener. Try again."
        case GoogleOAuthError.randomGenerationFailed:
            return "A system security check failed. Try again."
        case GoogleOAuthError.stateMismatch:
            return "Sign-in response didn't match this request. Try again."
        case SyncStateError.localResetFailed:
            return "Couldn't get this computer's data ready to upload. Whimbrel will try again shortly."
        case SyncStateError.cryptoFailed:
            return "A local encryption operation failed. Try again."
        case SyncStateError.noDeviceKeypair, SyncStateError.noGroupKey:
            return String(localized: "This device isn't fully set up for sync yet. Try Enable Sync again.")
        case SyncKeychainError.readFailed, SyncKeychainError.writeFailed:
            return "Couldn't access the Keychain. Check Keychain access for Whimbrel and try again."
        case is URLError:
            return "Couldn't reach the sync server. Check your connection and try again."
        default:
            return String(localized: "Something went wrong. Try again.")
        }
    }

    private func ensureDeviceKeypair() throws -> String {
        if let existing = try loadExistingDevicePublicKey() {
            return existing
        }
        guard let generated = CoreMemoryStore.generateSyncDeviceKeypair() else {
            throw SyncStateError.cryptoFailed
        }
        try keys.saveDeviceSecretKey(generated.secretKeyBase64)
        return generated.publicKeyBase64
    }

    private func loadExistingDevicePublicKey() throws -> String? {
        guard let secretKeyBase64 = try keys.loadDeviceSecretKey() else {
            return nil
        }
        return CoreMemoryStore.syncDevicePublicKey(secretKeyBase64: secretKeyBase64)
    }

    private func loadOrThrowDevicePublicKey() throws -> String {
        guard let publicKey = try loadExistingDevicePublicKey() else {
            throw SyncStateError.noDeviceKeypair
        }
        return publicKey
    }

    /// This device's secret key (base64), for the MCP relay calls only: core opens the Worker's device challenge with
    /// it so each relay call proves this Mac holds the device key. Nil when there is none or it cannot be read.
    func deviceSecretKeyForRelay() -> String? {
        try? keys.loadDeviceSecretKey()
    }

    private func loadOrThrowDeviceSecretKey() throws -> String {
        guard let secretKey = try keys.loadDeviceSecretKey() else {
            throw SyncStateError.noDeviceKeypair
        }
        return secretKey
    }

    private func loadOrThrowGroupKey() throws -> String {
        guard let groupKey = try keys.loadGroupKey() else {
            throw SyncStateError.noGroupKey
        }
        return groupKey
    }

    /// The current device's own public key, exposed for UI use (e.g.
    /// excluding this device's own row from device-management actions).
    /// `nil` if no device keypair exists yet.
    var currentDevicePublicKeyBase64: String? {
        try? loadExistingDevicePublicKey()
    }
}

/// The Google sign-in `SyncState` uses: `GoogleOAuthHelper` in the app, a fake in tests.
protocol SyncSignIn: AnyObject {
    func authorize(presentationContextProvider: ASWebAuthenticationPresentationContextProviding) async throws
    func validIdToken() async throws -> String
    /// An ID token whose `exp` is more than `minimumValidity` seconds away, refreshing if not.
    func validIdToken(minimumValidity: TimeInterval) async throws -> String
    func deleteStoredTokens()
}

extension SyncSignIn {
    /// Fakes that don't model expiry return their one token.
    func validIdToken(minimumValidity: TimeInterval) async throws -> String { try await validIdToken() }
}

extension GoogleOAuthHelper: SyncSignIn {}

/// The `exp` claim of a JWT as a date: an unverified, read-only decode of the payload,
/// used only to know when a cached ID token must be replaced. Nil if it has none.
enum JWTExpiry {
    static func date(of jwt: String) -> Date? {
        guard let exp = CoreMemoryStore.oauthJwtClaims(jwt)?["exp"] as? NSNumber else { return nil }
        return Date(timeIntervalSince1970: exp.doubleValue)
    }
}

/// Where `SyncState` keeps the device secret key and group key: the Keychain in the app.
protocol SyncKeyStore {
    func loadDeviceSecretKey() throws -> String?
    func saveDeviceSecretKey(_ base64: String) throws
    func loadGroupKey() throws -> String?
    func saveGroupKey(_ base64: String) throws
    func deleteGroupKey() throws
    /// The identity this computer had before a restore over its library (backups c4). Stores that do not keep one say so.
    func loadPreviousDeviceSecretKey() throws -> String?
    func savePreviousDeviceSecretKey(_ base64: String) throws
    func deletePreviousDeviceSecretKey() throws
    /// A library begun again (#1510): the identity it replaced, and the record of the library under the device key.
    func loadReplacedDeviceSecretKey() throws -> String?
    func saveReplacedDeviceSecretKey(_ base64: String) throws
    func deleteReplacedDeviceSecretKey() throws
    func loadLibraryRecord() throws -> String?
    func saveLibraryRecord(_ record: String) throws
    func deleteLibraryRecord() throws
}

extension SyncKeyStore {
    func loadPreviousDeviceSecretKey() throws -> String? { nil }
    func savePreviousDeviceSecretKey(_ base64: String) throws { throw SyncStateError.cryptoFailed }
    func deletePreviousDeviceSecretKey() throws {}
    func loadReplacedDeviceSecretKey() throws -> String? { nil }
    func saveReplacedDeviceSecretKey(_ base64: String) throws { throw SyncStateError.cryptoFailed }
    func deleteReplacedDeviceSecretKey() throws {}
    func loadLibraryRecord() throws -> String? { nil }
    func saveLibraryRecord(_ record: String) throws {}
    func deleteLibraryRecord() throws {}
}

struct SyncKeychainStore: SyncKeyStore {
    func loadDeviceSecretKey() throws -> String? { try SyncKeychain.loadDeviceSecretKey() }
    func saveDeviceSecretKey(_ base64: String) throws { try SyncKeychain.saveDeviceSecretKey(base64) }
    func loadGroupKey() throws -> String? { try SyncKeychain.loadGroupKey() }
    func saveGroupKey(_ base64: String) throws { try SyncKeychain.saveGroupKey(base64) }
    func deleteGroupKey() throws { try SyncKeychain.deleteGroupKey() }
    func loadPreviousDeviceSecretKey() throws -> String? { try SyncKeychain.loadPreviousDeviceSecretKey() }
    func savePreviousDeviceSecretKey(_ base64: String) throws { try SyncKeychain.savePreviousDeviceSecretKey(base64) }
    func deletePreviousDeviceSecretKey() throws { try SyncKeychain.deletePreviousDeviceSecretKey() }
    func loadReplacedDeviceSecretKey() throws -> String? { try SyncKeychain.loadReplacedDeviceSecretKey() }
    func saveReplacedDeviceSecretKey(_ base64: String) throws { try SyncKeychain.saveReplacedDeviceSecretKey(base64) }
    func deleteReplacedDeviceSecretKey() throws { try SyncKeychain.deleteReplacedDeviceSecretKey() }
    func loadLibraryRecord() throws -> String? { try SyncKeychain.loadLibraryRecord() }
    func saveLibraryRecord(_ record: String) throws { try SyncKeychain.saveLibraryRecord(record) }
    func deleteLibraryRecord() throws { try SyncKeychain.deleteLibraryRecord() }
}

enum SyncStateError: Error {
    case cryptoFailed
    case noDeviceKeypair
    case noGroupKey
    case localResetFailed
}

/// Why "Add Whimbrel Cloud" did not register the runner.
enum RunnerRegistrationError: Error, Equatable {
    /// What was pasted is not a runner public key (nothing was sent, or the Worker refused it).
    case notAKey
    case message(String)

    var text: String {
        switch self {
        case .notAKey: String(localized: "That is not a Whimbrel Cloud key. Paste the one line that whimbrel-cloud-runner init printed.")
        case .message(let m): m
        }
    }
}
