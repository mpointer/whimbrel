import Foundation

/// The launch's key store while a restored library is the live one (backups task c4). `db-key` keeps the key of the library
/// that was set aside, untouched, until the restore is kept; until then the library in use opens with the restore key
/// (`db-key-restore`). Everything else passes through to the Keychain store. After the restore is kept and its key is made
/// `db-key` (`RestoreSwapLaunch.promoteIfKept`), this store reads `db-key` like any other.
struct RestoreAwareKeys: LaunchKeyStore {
    var base: DbKeyStore
    /// What the swap marker says now. Read at each lookup, so a switch that finishes during the launch is seen.
    var state: () -> RestoreSwapState?

    func lookup() -> DbKeyLookup {
        if let s = state(), s.restoredIsLive { return base.lookupRestored() }
        return base.lookup()
    }

    func lookupPending() -> DbKeyLookup { base.lookupPending() }
    func storePending(_ key: Data) throws { try base.storePending(key) }
    func storeKey(_ key: Data) throws { try base.storeKey(key) }
    func replaceAfterRecovery(proven key: Data, replacing rejected: Data?) throws { try base.replaceAfterRecovery(proven: key, replacing: rejected) }
    func promotePendingKey(openedWith opened: Data, replacing rejected: Data?) throws { try base.promotePendingKey(openedWith: opened, replacing: rejected) }
    func deletePending() throws { try base.deletePending() }
    func migrationWrite(_ key: Data, account: String) -> OSStatus { base.migrationWrite(key, account: account) }
}
