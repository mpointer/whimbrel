import Foundation
import Network

/// Whether the connection is metered or in low-data mode, read from the system's path monitor.
final class MeteredConnectionMonitor: @unchecked Sendable {
    private let monitor = NWPathMonitor()
    private let lock = NSLock()
    private var metered = false

    init() {
        monitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            self.lock.lock()
            self.metered = path.isExpensive || path.isConstrained
            self.lock.unlock()
        }
        monitor.start(queue: DispatchQueue(label: "com.mpointer.kestrel.backup-path", qos: .utility))
    }

    var isMetered: Bool {
        lock.lock()
        defer { lock.unlock() }
        return metered
    }

    deinit { monitor.cancel() }
}

extension BackupScheduler {
    /// The scheduler wired to this Mac: the library, the Keychain, the signed-in account and the power and sleep state.
    /// Nothing is read until a tick asks.
    static func live(
        syncState: SyncState, store: CoreMemoryStore?, deviceId: String, isAsleep: @escaping () -> Bool
    ) -> BackupScheduler {
        let monitor = MeteredConnectionMonitor()
        let scratch = SpikePaths.root.appendingPathComponent("backup-scratch", isDirectory: true)
        let environment = Environment(
            engine: LiveBackupEngine(),
            now: { Date() },
            kvGet: { key in
                guard let store else { return nil }
                return await withCheckedContinuation { c in CoreMemoryStore.accessQueue.async { c.resume(returning: store.backupKVGet(key)) } }
            },
            kvSet: { key, value in
                guard let store else { return }
                await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
                    CoreMemoryStore.accessQueue.async {
                        store.backupKVSet(key, value)
                        c.resume()
                    }
                }
            },
            credentials: { [weak syncState] in
                guard let syncState, let base = try? SyncConfig.workerBaseURL() else { return nil }
                // The token is only used to open the session and for status; ten minutes is plenty.
                await syncState.refreshWhimbrelCredentials(minimumValidity: 10 * 60)
                guard let pair = syncState.whimbrelCredentials else { return nil }
                return BackupCredentials(baseURL: base.absoluteString, idToken: pair.idToken, devicePublicKey: pair.deviceKey)
            },
            groupKey: {
                guard let base64 = (try? SyncKeychain.loadGroupKey()) ?? nil, let key = Data(base64Encoded: base64), key.count == 32 else { return nil }
                return key
            },
            libraryKey: { CoreMemoryStore.databaseKey },
            onAC: { PowerIdleGate.currentIsOnACPower() },
            asleep: isAsleep,
            metered: { monitor.isMetered },
            freeDiskBytes: {
                let values = try? SpikePaths.root.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
                return values?.volumeAvailableCapacityForImportantUsage ?? 0
            },
            libraryPath: SpikePaths.database.path,
            scratchDirectory: scratch.path,
            deviceId: deviceId,
            deviceName: { [weak syncState] in
                let name = syncState?.deviceName.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                return name.isEmpty ? (Host.current().localizedName ?? "This Mac") : name
            },
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0")
        try? FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        return BackupScheduler(environment: environment)
    }
}
