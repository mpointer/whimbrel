import Foundation
import WhimbrelUI

/// Keeps the "How are these notes?" answers on this Mac. The log lives in the app's local settings under one key that
/// is not in settings sync's field list (`SettingsSyncCoordinator`), so it is never synced, and nothing sends it.
enum NoteFeedbackStore {
    /// No product name in the key: it is a new key, and the name check keeps the old name out of new code.
    static let key = "noteFeedback.log.v1"

    static func load(_ defaults: UserDefaults = .standard) -> WNoteFeedbackLog {
        WNoteFeedbackLog.decoded(defaults.data(forKey: key))
    }

    /// Records an answer with the meeting and the model that wrote the summary on screen.
    static func record(
        meetingId: Int64, rating: WNoteRating, summaryModel: String?, summaryProvider: String?,
        now: Date = Date(), defaults: UserDefaults = .standard
    ) {
        var log = load(defaults)
        log.record(WNoteFeedbackLog.Entry(
            meetingId: meetingId, rating: rating, summaryModel: summaryModel, summaryProvider: summaryProvider,
            atUnixMs: Int64(now.timeIntervalSince1970 * 1000)))
        save(log, defaults)
    }

    static func hide(meetingId: Int64, defaults: UserDefaults = .standard) {
        var log = load(defaults)
        log.hide(meetingId: meetingId)
        save(log, defaults)
    }

    private static func save(_ log: WNoteFeedbackLog, _ defaults: UserDefaults) {
        if let data = log.encoded() { defaults.set(data, forKey: key) }
    }
}
