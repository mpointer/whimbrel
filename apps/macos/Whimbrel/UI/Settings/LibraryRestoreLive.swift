import AppKit
import Foundation

extension LibraryRestoreModel {
    /// Where a restore builds its files: beside the library in use, never over it.
    static var stagingRoot: URL { SpikePaths.root.appendingPathComponent("restore-staging", isDirectory: true) }

    /// The model wired to this Mac. Nothing is read until a call asks. The staged library and its key wait for the
    /// swap (task c4); "Restart now" does not switch yet.
    static func live(syncState: SyncState, onClose: @escaping () -> Void) -> LibraryRestoreModel {
        let staging = stagingRoot
        let actions = Actions(
            engine: LiveRestoreEngine(),
            credentials: { [weak syncState] in
                guard let syncState, let base = try? SyncConfig.workerBaseURL(), let pair = await syncState.recoveryCredentials() else { return nil }
                return BackupCredentials(baseURL: base.absoluteString, idToken: pair.idToken, devicePublicKey: pair.deviceKey)
            },
            beginEnrol: { [weak syncState] in syncState?.beginRecoveryEnrol() },
            endEnrolWithoutKey: { [weak syncState] in syncState?.endRecoveryEnrolWithoutKey(mayHaveEnrolled: $0) },
            saveKey: { [weak syncState] in try syncState?.saveRecoveredKey($0) },
            release: { [weak syncState] in await syncState?.releaseRecoveryHold($0) },
            startNewLibrary: { [weak syncState] in await syncState?.startFresh() },
            otherComputersSignedIn: { [weak syncState] in
                guard let syncState else { return false }
                await syncState.refreshDevices()
                let mine = syncState.ensureLocalDeviceIdentity()
                return syncState.devices.contains { $0.status == "approved" && $0.publicKey != mine && $0.platform != "cloud" }
            },
            pickFile: {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = false
                panel.allowsMultipleSelection = false
                guard panel.runModal() == .OK, let url = panel.url, (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0 < 1_000_000 else { return nil }
                return try? String(contentsOf: url, encoding: .utf8)
            },
            newLibraryKey: { try DbKeyStore().restoredKey() },
            job: { [weak syncState] id in
                guard let device = syncState?.ensureLocalDeviceIdentity(),
                      let models = EmbeddingModelLocator.modelsDirectoryPath() else { return nil }
                try? FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
                let dest = staging.appendingPathComponent("core-memory.restored.sqlite")
                // A restore builds a new file: whatever an earlier try left is removed first.
                for suffix in ["", "-wal", "-shm"] { try? FileManager.default.removeItem(atPath: dest.path + suffix) }
                return RestoreJob(
                    snapshotId: id, appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0",
                    cacheDir: staging.appendingPathComponent("cache").path, destLibrary: dest.path, modelsDir: models, newDeviceId: device)
            },
            freeDiskBytes: {
                let values = try? SpikePaths.root.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
                return values?.volumeAvailableCapacityForImportantUsage ?? 0
            },
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0",
            now: { Date() },
            restart: {})
        return LibraryRestoreModel(actions: actions, onClose: onClose)
    }
}
