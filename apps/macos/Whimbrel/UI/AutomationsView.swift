import SwiftUI
import WhimbrelUI

/// Consolidates the existing RoutinesInboxView + PendingApprovalsView into one
/// outcome-centered surface — every existing field/safeguard is reused verbatim (no new
/// approval mechanism), this is a layout consolidation only. Routine settings (enable/
/// disable, auto-approve, schedule) remain in Settings → Routine Settings
/// (`AutomationsSettingsRedesign.swift`); they are NOT embedded here in
/// v0.4.0, unlike an earlier draft of this comment claimed.
struct AutomationsView: View {
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Spacing.xl) {
                PendingApprovalsView()
                // P2: the routines that are off, each with one Turn on (nothing new runs until it is turned on).
                StarterRoutinesSection()
                // Routines the person wrote, with New routine (custom routines design).
                CustomRoutinesSection()
                Divider().overlay(Color.whimbrelBorder)
                RoutinesInboxView()
            }
            .padding(Spacing.xl)
        }
        .background(Color.whimbrelBackgroundPage)
        .restyledScreen()
    }
}

/// Starter routines (P2 item 8): the built-in routines that are off, offered with one Turn on, through the same calls Settings →
/// Automations makes (and the same sync note). Away Mode's routine is not offered: it belongs to Away Mode.
struct StarterRoutinesSection: View {
    @EnvironmentObject var appState: AppState
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        StarterRoutinesBody(appState: appState, openSettings: openSettings)
    }
}

private struct StarterRoutinesBody: View {
    let appState: AppState
    let openSettings: OpenSettingsAction
    @StateObject private var runtime: AutomationsRuntime

    init(appState: AppState, openSettings: OpenSettingsAction) {
        self.appState = appState
        self.openSettings = openSettings
        _runtime = StateObject(wrappedValue: AutomationsRuntime(appState: appState))
    }

    var body: some View {
        let model = StarterRoutinesAdapter.model(runtime.routines)
        Group {
            if !model.routines.isEmpty {
                WStarterRoutines(
                    model: model,
                    turnOn: { id in
                        guard let r = runtime.routines.first(where: { String($0.id) == id }) else { return }
                        runtime.write { store in
                            _ = store.setRoutineEnabled(id: r.id, enabled: true)
                            RoutineSyncFields.noteLocalChange(template: r.template, field: .enabled)
                        }
                    },
                    manage: {
                        appState.pendingSettingsSection = .automations
                        openSettings()
                    })
                .redesignThemed()
            }
        }
        .onAppear { runtime.refresh() }
    }
}

enum StarterRoutinesAdapter {
    /// The off built-in routines, in the store's order, except Away Mode's. A custom routine is the person's own and lists
    /// under Your routines.
    static func starters(_ routines: [CoreRoutine]) -> [CoreRoutine] {
        routines.filter { !$0.enabled && $0.template != "away_follow_up" && !$0.isCustom }
    }

    /// What a routine does, as Windows words it, with the hosted model note where it calls a model.
    static func detail(template: String) -> String {
        switch template {
        case "daily_brief":
            return String(localized: "A morning summary of yesterday, and a look at today's calendar. It reads your captures and meeting summaries. Uses the AI you chose in Settings, so a hosted model sees it unless Local-only is on.", comment: "What the Daily Brief routine does, on a starter routine card in Automations.")
        case "focus_time":
            return String(localized: "Proposes a block of focus time on your calendar. Nothing is added until you approve it.", comment: "What the Focus Time routine does, on a starter routine card in Automations.")
        case "eod_recap":
            return String(localized: "Emails you a recap of your day. It reads your captures and meeting summaries. Nothing is sent until you approve it. Uses the AI you chose in Settings, so a hosted model sees it unless Local-only is on.", comment: "What the EOD Recap routine does, on a starter routine card in Automations.")
        case "weekly_digest":
            return String(localized: "Emails you a digest of your week. Nothing is sent until you approve it. Uses the AI you chose in Settings, so a hosted model sees it unless Local-only is on.", comment: "What the Weekly Digest routine does, on a starter routine card in Automations.")
        case "reply_priorities":
            return String(localized: "Ranks the email threads that are waiting for a reply from you.", comment: "What the Reply Priorities routine does, on a starter routine card in Automations.")
        case "meeting_prep":
            return String(localized: "A short brief shortly before each calendar meeting.", comment: "What the Meeting Prep routine does, on a starter routine card in Automations.")
        default:
            return ""
        }
    }

    /// "Every day at 5:30 PM", or "Before each calendar meeting" for Meeting Prep.
    static func when(template: String, scheduleHhmm: String, locale: Locale = .current) -> String {
        if template == "meeting_prep" {
            return String(localized: "Before each calendar meeting", comment: "When Meeting Prep runs, on its starter routine card.")
        }
        let parts = scheduleHhmm.split(separator: ":").compactMap { Int($0) }
        var time = scheduleHhmm
        if parts.count == 2, let date = Calendar.current.date(bySettingHour: parts[0], minute: parts[1], second: 0, of: Date()) {
            time = date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale))
        }
        return String(localized: "Every day at \(time)", comment: "When a daily routine runs, on its starter routine card. The placeholder is a time, for example 5:30 PM.")
    }

    @MainActor
    static func model(_ routines: [CoreRoutine]) -> WStarterRoutinesModel {
        WStarterRoutinesModel(
            title: String(localized: "Start a routine", comment: "Heading of the starter routine cards in Automations."),
            intro: String(localized: "Turn one on here. You can change its time and model in Settings.", comment: "Under the Start a routine heading in Automations."),
            turnOnTitle: String(localized: "Turn on", comment: "Button that turns something on: Memory in Settings, or a starter routine on Automations."),
            turnOnName: { name in String(localized: "Turn on \(name)", comment: "Spoken name of a starter routine's Turn on button. The placeholder is the routine's name.") },
            manageTitle: String(localized: "All routines and settings", comment: "Button under the starter routine cards: opens Settings, Automations."),
            routines: starters(routines).map {
                WStarterRoutine(id: String($0.id), name: $0.name, when: when(template: $0.template, scheduleHhmm: $0.scheduleHhmm), detail: detail(template: $0.template))
            })
    }
}
