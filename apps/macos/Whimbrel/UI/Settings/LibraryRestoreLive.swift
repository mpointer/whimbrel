import AppKit
import Foundation

extension LibraryRestoreModel {
    /// Where a restore builds its files: beside the library in use, never over it.
    static var stagingRoot: URL { SpikePaths.root.appendingPathComponent("restore-staging", isDirectory: true) }

    /// How "Restart now" quits and opens Whimbrel again, after this process and the MCP server have exited. The app sets
    /// it once it knows the MCP process.
    static var restartHook: () -> Void = { AppRestart.relaunchAfterExit(waitingAlsoFor: nil) }

    /// The model wired to this Mac. Nothing is read until a call asks. The finished staged library and its key wait for
    /// the switch (`RestoreSwapLaunch`, at the next launch); "Restart now" quits so that launch comes.
    ///
    /// `scheduler` is given for a computer that already has a library (spec 9.3): the person enters the recovery key as on
    /// a new computer, the restored library gets a new device identity, what they have now is backed up first (a failure
    /// stops the restore), and the switch pauses sync until "Keep this library" (`RestoredLibraryBannerModel`).
    static func live(
        syncState: SyncState, onClose: @escaping () -> Void, swap: RestoreSwapEngine = LiveRestoreSwapEngine(),
        scheduler: BackupScheduler? = nil, canRestart: @escaping () -> Bool = { true }
    ) -> LibraryRestoreModel {
        let staging = stagingRoot
        let root = SpikePaths.root
        let existing = scheduler != nil
        let actions = Actions(
            engine: LiveRestoreEngine(),
            credentials: { [weak syncState] in
                guard let syncState, let base = try? SyncConfig.workerBaseURL(), let pair = await syncState.recoveryCredentials() else { return nil }
                return BackupCredentials(baseURL: base.absoluteString, idToken: pair.idToken, devicePublicKey: pair.deviceKey)
            },
            beginEnrol: { [weak syncState] in
                syncState?.beginRecoveryEnrol()
                // On a computer that has a library the restored one gets a new identity, made here, before the enrolment.
                if existing { try? syncState?.rotateDeviceIdentityForRestore() }
            },
            endEnrolWithoutKey: { [weak syncState] in
                syncState?.endRecoveryEnrolWithoutKey(mayHaveEnrolled: $0)
                // The server refused the enrolment: nothing changed there, so the old identity is this computer's again.
                if existing, !$0 { try? syncState?.rollbackDeviceIdentityForRestore() }
            },
            saveKey: { [weak syncState] in try syncState?.saveRecoveredKey($0) },
            release: { [weak syncState] in await syncState?.releaseRecoveryHold($0) },
            startNewLibrary: { [weak syncState] in await syncState?.startFresh() },
            otherComputersSignedIn: { [weak syncState] in
                guard let syncState, !existing else { return false }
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
            // A library that is encrypted is replaced by an encrypted one; a plain one by a plain one, so no key changes meaning.
            newLibraryKey: {
                if existing, case .absent = DbKeyStore().lookup() { return nil }
                return try DbKeyStore().restoredKey()
            },
            job: { [weak syncState] id in
                guard let device = syncState?.ensureLocalDeviceIdentity(),
                      let models = EmbeddingModelLocator.modelsDirectoryPath() else { return nil }
                // A staged library that was marked ready is being replaced: the record goes before the file does.
                _ = swap.act(root: root, now: Date(), .clearReady)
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
            stageSwap: {
                // A plain library is replaced by a plain one (no key); an encrypted one by an encrypted one.
                var key: Data?
                if case .absent = DbKeyStore().lookup(), existing {
                    key = nil
                } else if case let .found(k) = DbKeyStore().lookupRestored() {
                    key = k
                } else {
                    return false
                }
                let kind: RestoreSwapState.Kind = existing ? .goBack : .newComputer
                let result = await Task.detached {
                    swap.stage(root: root, library: RestoreSwapPaths.library, staged: RestoreSwapPaths.staged, kind: kind, now: Date(), key: key)
                }.value
                if case .success = result { return true }
                return false
            },
            swapIsReady: { swap.status(root: root)?.phase == .ready },
            takeSwapFailure: {
                guard let state = swap.status(root: root), state.phase == .failed else { return false }
                _ = swap.act(root: root, now: Date(), .clearReady)
                return true
            },
            restart: { LibraryRestoreModel.restartHook() },
            canRestart: { canRestart() },
            snapshotCurrent: {
                // What the person has now is backed up first, under the new identity (the old one is signed out by the
                // enrolment). The library is also kept whole in the set-aside folder. Only a finished, verified backup passes.
                guard let scheduler else { return true }
                return await scheduler.backUpBeforeRestore()
            })
        return LibraryRestoreModel(actions: actions, mode: existing ? .existingLibrary : .newComputer, onClose: onClose)
    }
}
