import Foundation

// The words of the cloud apps card and the Allow prompt (MCP relay, task 11). The English defaults are the approved copy
// (Mike, 2026-12-16); the app fills every field from its string catalog.

/// The card's words. The English defaults are the approved copy; the app fills every field from its string catalog.
public struct CloudAppsLabels: Sendable {
    public var title = "Use from claude.ai and other cloud apps (Plus)"
    public var intro = "Lets Claude on the web and Claude in Outlook read your Whimbrel memory, meetings and transcripts. Requests come to this Mac through Whimbrel's relay. They are encrypted between the cloud app and this Mac. The relay sees your address and how much data passes, not what's in it."
    public var switchLabel = "Allow cloud apps to connect"
    public var needsPlus = "Needs Whimbrel Plus."
    public var seePlans = "See plans"
    public var addressLabel = "Your address"
    public var addressHelp = "Paste this into claude.ai under Settings > Connectors > Add custom connector."
    public var connecting = "Connecting\u{2026}"
    public var connected = "Connected"
    public var offline = "Offline. Check your internet connection."
    public var certificateProblem = "Certificate problem. Whimbrel couldn't renew this Mac's certificate and will try again."
    public var plusLapsed = "Plus needed. Your plan ended, so cloud apps can't connect. Your approved apps are kept and will work again if you renew."
    public var asleepNote = "When your computer is asleep or Whimbrel is closed, cloud apps can't reach it."
    public var addApp = "Add a cloud app"
    /// The placeholder is the time left, already formatted ("10 minutes").
    public var pairingWaiting: @Sendable (String) -> String = { "Waiting for a cloud app. Add your address in the app in the next \($0)." }
    /// The time left in the pairing window, in words. The app passes a formatter in the person's language.
    public var timeLeft: @Sendable (Int) -> String = { CloudAppsLabels.englishTimeLeft($0) }
    public var cancel = "Cancel"
    public var clientsHeader = "Approved apps"
    public var clientRow: @Sendable (_ name: String, _ date: String) -> String = { "\($0) · added \($1) · can read memory, meetings and transcripts" }
    public var revoke = "Revoke"
    public var revokeNamed: @Sendable (String) -> String = { "Revoke \($0)" }
    public var clientsEmpty = "No apps approved yet."
    public var callsHeader = "Recent requests"
    public var callRow: @Sendable (_ time: String, _ client: String, _ tool: String) -> String = { "\($0) · \($1) · \($2)" }
    public var callsNote = "Shows which tool was used, not what was asked."
    // What leaves this Mac
    public var leavesTitle = "Cloud apps you approved (when turned on)"
    public var leavesSees = "What those apps ask for and Whimbrel's answers, encrypted between the app and this Mac. Whimbrel's relay sees your address and how much data passes."
    public var leavesOn = "On."
    public var leavesOff = "Off."

    public init() {}

    /// Whole minutes, rounded up, down to the last minute; then seconds.
    public static func timeLeftParts(_ seconds: Int) -> (value: Int, inMinutes: Bool) {
        let s = max(0, seconds)
        return s >= 60 ? ((s + 59) / 60, true) : (s, false)
    }

    static func englishTimeLeft(_ seconds: Int) -> String {
        let (n, minutes) = timeLeftParts(seconds)
        if minutes { return n == 1 ? "1 minute" : "\(n) minutes" }
        return n == 1 ? "1 second" : "\(n) seconds"
    }
}

/// The prompt's words. The English defaults are the approved copy; the app fills every field from its string catalog.
public struct CloudAppApprovalLabels: Sendable {
    public var title: @Sendable (String) -> String = { "Allow \($0) to read Whimbrel?" }
    public var body = "It's asking to read your memory, meetings and transcripts. It can't change anything."
    public var requestFrom: @Sendable (String) -> String = { "Request from: \($0)" }
    public var unknownHost: @Sendable (String) -> String = {
        "Whimbrel doesn't recognize \($0). Only allow this if you just added Whimbrel in a cloud app yourself."
    }
    /// The code field's label, and its accessibility label.
    public var codeLabel = "Type the code your browser shows"
    public var codeHelp = "If your browser isn't showing a code, you didn't start this. Click Deny."
    public var wrongCode = "That code doesn't match. Check your browser and try again."
    public var sendFailed = "Whimbrel couldn't send your answer. Try again."
    public var tooManyTries = "Too many wrong codes, so Whimbrel denied this request. Start again in the cloud app."
    public var othersPending = "Another app is also waiting. Type the code from your own browser."
    public var deny = "Deny"
    public var allow = "Allow"
    public init() {}
}
