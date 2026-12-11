import Foundation

/// The three facts a new install adds to the update check: the week it was installed, roughly
/// how long ago, and whether it has recorded a meeting. No ID and no content. Only an install
/// whose first launch was on a build with this file is counted, only after the first-run screen
/// has shown the switch, and not while the switch is off.
enum InstallCounts {
    /// Unix seconds of the first launch; 0 for an install that already existed (never counted).
    static let installedKey = "telemetry.installedAt"
    static let enabledKey = "telemetry.installCountsEnabled"
    static let noticeSeenKey = "telemetry.installCountsNoticeSeen"
    static let recordedKey = "telemetry.hasRecordedMeeting"

    /// Call at every launch, before anything creates the database. Only the first call decides.
    static func establish(_ defaults: UserDefaults, existingInstall: Bool, now: Date = Date()) {
        guard defaults.object(forKey: installedKey) == nil else { return }
        defaults.set(existingInstall ? 0 : now.timeIntervalSince1970, forKey: installedKey)
    }

    static func isCounted(_ defaults: UserDefaults) -> Bool { defaults.double(forKey: installedKey) > 0 }

    /// On unless turned off.
    static func isEnabled(_ defaults: UserDefaults) -> Bool { defaults.object(forKey: enabledKey) as? Bool ?? true }

    static func setEnabled(_ on: Bool, _ defaults: UserDefaults) { defaults.set(on, forKey: enabledKey) }

    static func markNoticeSeen(_ defaults: UserDefaults) { defaults.set(true, forKey: noticeSeenKey) }

    static func markRecorded(_ defaults: UserDefaults) { defaults.set(true, forKey: recordedKey) }

    /// The headers for the update check; empty when nothing is to be sent.
    static func headers(_ defaults: UserDefaults, now: Date = Date()) -> [String: String] {
        guard isCounted(defaults), isEnabled(defaults), defaults.bool(forKey: noticeSeenKey) else { return [:] }
        let installed = defaults.double(forKey: installedKey)
        let days = Int(now.timeIntervalSince1970 / 86_400) - Int(installed / 86_400)
        return [
            "X-Whimbrel-Install-Week": WeeklyClientId.week(of: Date(timeIntervalSince1970: installed)),
            "X-Whimbrel-Install-Age": days >= 14 ? "14+" : days >= 7 ? "7-13" : "0-6",
            "X-Whimbrel-Recorded": defaults.bool(forKey: recordedKey) ? "yes" : "no",
        ]
    }

    static var title: String { String(localized: "Send anonymous install counts") }
    static var note: String {
        String(localized: "The update check also says which week you installed Whimbrel, roughly how long ago, and whether you have recorded a meeting, so we can tell whether new people get started. It sends nothing about the meeting. You can turn this off in Settings.")
    }
}
