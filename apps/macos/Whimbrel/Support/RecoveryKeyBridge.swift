import AppKit
import Foundation

// The account recovery key calls of core (`whimbrel_recovery_*`, `whimbrel_backup_recovery_put_first`), for the
// Recovery screen (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, task c2). The words are the key:
// every answer that holds them is freed with `whimbrel_core_free_secret_string`, which wipes it. Nothing here logs.

protocol RecoveryKeyEngine: Sendable {
    /// 24 new words, or nil if core gave none.
    func generateWords() -> [String]?
    /// Three positions (1 to 24, ascending) to type back.
    func checkPositions() -> [Int]
    /// Whether `typed` matches `words` at `positions` (case and spaces ignored).
    func check(words: [String], positions: [Int], typed: [String]) -> Bool
    /// The key sealed under a passphrase as file text, or nil (too short a passphrase).
    func sealedFile(words: [String], passphrase: String) -> String?
    /// Stores the FIRST key on the server: the group key locked under the words. Blocks: call off the main thread.
    func putFirst(_ credentials: BackupCredentials, accountId: String, words: [String], groupKey: Data) -> Result<Void, BackupFailure>
    /// The local word check, so a typing mistake never counts toward the server's five tries.
    func diagnose(words: [String]) -> WordsCheck
    /// Proves `current` is the key on file and stores `newWords` in its place; nil keeps the same key, which confirms
    /// it (issue 1383). The proof is sent once. Blocks: call off the main thread.
    func replace(
        _ credentials: BackupCredentials, accountId: String, current: RecoveryKeyInput, newWords: [String]?, groupKey: Data
    ) -> Result<Void, BackupFailure>
}

struct LiveRecoveryKeyEngine: RecoveryKeyEngine {
    private static func json(_ value: Any) -> String {
        (try? JSONSerialization.data(withJSONObject: value)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
    }

    /// Reads and wipes an answer that may hold the key.
    private static func takeSecret(_ out: UnsafeMutablePointer<CChar>?) -> [String: Any]? {
        guard let out else { return nil }
        defer { whimbrel_core_free_secret_string(out) }
        return (try? JSONSerialization.jsonObject(with: Data(String(cString: out).utf8))) as? [String: Any]
    }

    func generateWords() -> [String]? {
        guard let o = Self.takeSecret(whimbrel_recovery_key_generate()), o["ok"] as? Bool == true,
              let words = o["words"] as? [String], words.count == 24 else { return nil }
        return words
    }

    func checkPositions() -> [Int] {
        guard let out = whimbrel_recovery_check_positions() else { return [1, 12, 24] }
        defer { whimbrel_core_free_string(out) }
        let positions = (try? JSONSerialization.jsonObject(with: Data(String(cString: out).utf8))) as? [Int] ?? []
        return positions.count == 3 ? positions : [1, 12, 24]
    }

    func check(words: [String], positions: [Int], typed: [String]) -> Bool {
        guard positions.count == 3, typed.count == 3 else { return false }
        return Self.json(words).withCString { w in
            Self.json(positions).withCString { p in
                Self.json(typed).withCString { t in whimbrel_recovery_check_words(w, p, t) == 1 }
            }
        }
    }

    func sealedFile(words: [String], passphrase: String) -> String? {
        let o = Self.json(words).withCString { w in passphrase.withCString { p in Self.takeSecret(whimbrel_recovery_make_file(w, p)) } }
        guard let o, o["ok"] as? Bool == true else { return nil }
        return o["file"] as? String
    }

    func putFirst(_ credentials: BackupCredentials, accountId: String, words: [String], groupKey: Data) -> Result<Void, BackupFailure> {
        guard groupKey.count == 32 else { return .failure(BackupFailure(code: "invalid", message: "the sync key is not 32 bytes")) }
        let request = Self.json([
            "base_url": credentials.baseURL, "id_token": credentials.idToken,
            "device_public_key": credentials.devicePublicKey, "account_id": accountId,
        ])
        let out: UnsafeMutablePointer<CChar>? = request.withCString { r in
            Self.json(words).withCString { w in
                groupKey.withUnsafeBytes { gk in
                    whimbrel_backup_recovery_put_first(r, w, gk.bindMemory(to: UInt8.self).baseAddress, gk.count)
                }
            }
        }
        // The answer never holds the words, but the request did: wipe it the same way to keep one rule.
        return Self.result(out)
    }

    func diagnose(words: [String]) -> WordsCheck { LiveRestoreEngine().diagnose(words: words) }

    func replace(
        _ credentials: BackupCredentials, accountId: String, current: RecoveryKeyInput, newWords: [String]?, groupKey: Data
    ) -> Result<Void, BackupFailure> {
        guard groupKey.count == 32 else { return .failure(BackupFailure(code: "invalid", message: "the sync key is not 32 bytes")) }
        let request = Self.json([
            "base_url": credentials.baseURL, "id_token": credentials.idToken,
            "device_public_key": credentials.devicePublicKey, "account_id": accountId,
        ])
        var words: String?, file: String?, passphrase: String?
        switch current {
        case let .words(w): words = Self.json(w)
        case let .file(text, p): file = text; passphrase = p
        }
        let out: UnsafeMutablePointer<CChar>? = request.withCString { r in
            Self.withOptionalCString(words) { w in
                Self.withOptionalCString(file) { f in
                    Self.withOptionalCString(passphrase) { p in
                        Self.withOptionalCString(newWords.map { Self.json($0) }) { n in
                            groupKey.withUnsafeBytes { gk in
                                whimbrel_backup_recovery_replace(r, w, f, p, n, gk.bindMemory(to: UInt8.self).baseAddress, gk.count)
                            }
                        }
                    }
                }
            }
        }
        return Self.result(out)
    }

    private static func withOptionalCString<T>(_ s: String?, _ body: (UnsafePointer<CChar>?) -> T) -> T {
        guard let s else { return body(nil) }
        return s.withCString { body($0) }
    }

    private static func result(_ out: UnsafeMutablePointer<CChar>?) -> Result<Void, BackupFailure> {
        guard let o = takeSecret(out) else { return .failure(BackupFailure(code: "invalid", message: "the library gave no answer")) }
        if o["ok"] as? Bool == true { return .success(()) }
        return .failure(BackupFailure(
            code: o["code"] as? String ?? "invalid", message: o["message"] as? String ?? "",
            retryAfterSeconds: (o["retry_after_s"] as? NSNumber)?.intValue))
    }
}

/// "Copy words": the only way the account recovery words reach the pasteboard (contract:
/// "Copy words", announced "Copied"). Kept out of the screen's files so the library key's rule (its words are
/// never copied, `EncryptionSecretHygieneTests`) still holds for every file that handles that key. Marked concealed and transient so clipboard
/// history tools that honour the markers skip it.
enum RecoveryPasteboard {
    /// How long the words stay on the pasteboard (Mike, 2026-12-03).
    static let clearAfter: TimeInterval = 60

    /// Copies, then after `clearAfter` clears the pasteboard only if it still holds what this put there (its
    /// `changeCount` is unchanged), so anything the person copied since is left alone.
    @MainActor
    static func copy(
        _ text: String, pasteboard: NSPasteboard = .general,
        after: @escaping (TimeInterval, @escaping @MainActor () -> Void) -> Void = { delay, work in
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { MainActor.assumeIsolated { work() } }
        }
    ) {
        let concealed = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
        let transient = NSPasteboard.PasteboardType("org.nspasteboard.TransientType")
        pasteboard.clearContents()
        pasteboard.declareTypes([.string, concealed, transient], owner: nil)
        pasteboard.setString(text, forType: .string)
        pasteboard.setString("", forType: concealed)
        pasteboard.setString("", forType: transient)
        let mine = pasteboard.changeCount
        after(clearAfter) {
            if pasteboard.changeCount == mine { pasteboard.clearContents() }
        }
    }
}
