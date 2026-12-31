import SwiftUI
import WhimbrelUI

/// Custom routines on the Mac (docs/superpowers/specs/2026-11-29-custom-routines-design.md): the words from the string catalog,
/// core's routine as the sheet's draft and back, Run now, and the Automations section. The sheet and its rules are
/// WhimbrelUI's `WCustomRoutineSheet` and `WCustomRoutineRules`.

// MARK: Adapter (pure)

enum CustomRoutineAdapter {
    static func labels(locale: Locale = .current, calendar: Calendar = .current) -> WCustomRoutineLabels {
        var l = WCustomRoutineLabels()
        l.newRoutine = String(localized: "New routine", comment: "Automations: button that opens the sheet to write a routine; also the sheet's title.")
        l.editRoutine = String(localized: "Edit routine", comment: "Title of the sheet that edits a custom routine.")
        l.name = String(localized: "Name", comment: "Custom routine sheet: the routine's name.")
        l.instructions = String(localized: "Instructions", comment: "Custom routine sheet: what the routine should produce, in the person's words.")
        l.instructionsPlaceholder = String(localized: "For example: list every task I agreed to do this week, with who asked and when it is due.", comment: "Custom routine sheet: an example under Instructions.")
        l.whenItRuns = String(localized: "When it runs", comment: "Custom routine sheet: heading and picker for the routine's schedule.")
        l.everyDay = String(localized: "Every day", comment: "Custom routine sheet: runs every day.")
        l.onChosenDays = String(localized: "On chosen days", comment: "Custom routine sheet: runs on the weekdays the person picks.")
        l.onceAWeek = String(localized: "Once a week", comment: "Custom routine sheet: runs once a week.")
        l.afterEachMeeting = String(localized: "After each meeting", comment: "Custom routine sheet: runs once after each meeting ends; also its schedule line.")
        l.days = String(localized: "Days", comment: "Custom routine sheet: the weekdays it runs on.")
        l.day = String(localized: "Day", comment: "Custom routine sheet: the weekday a weekly routine runs on.")
        l.at = String(localized: "At", comment: "Custom routine sheet: the time of day it runs.")
        l.timePlaceholder = String(localized: "HH:MM")
        l.whatItReads = String(localized: "What it reads", comment: "Custom routine sheet: heading of the sources it reads.")
        l.meetings = String(localized: "Meetings and their summaries", comment: "Custom routine sheet: a source it can read.")
        l.transcripts = String(localized: "Transcripts", comment: "Custom routine sheet: a source it can read.")
        l.calendar = String(localized: "Calendar events", comment: "Custom routine sheet: a source it can read.")
        l.routineResults = String(localized: "Past routine results", comment: "Custom routine sheet: a source it can read.")
        l.capturedNotes = String(localized: "Captured notes (screen activity)", comment: "Custom routine sheet: a source it can read.")
        l.gmail = String(localized: "Gmail threads", comment: "Custom routine sheet: a source it can read, shown when Gmail is connected.")
        l.howFarBack = String(localized: "How far back", comment: "Custom routine sheet: how far back each run reads.")
        l.sinceLastRun = String(localized: "Since the last run", comment: "Custom routine sheet: reads since its last run.")
        l.lastDay = String(localized: "The last day", comment: "Custom routine sheet: reads the last day.")
        l.lastWeek = String(localized: "The last 7 days", comment: "Custom routine sheet: reads the last 7 days.")
        l.readsThatMeetingOnly = String(localized: "Reads that meeting only.", comment: "Custom routine sheet: an after-meeting routine reads only the meeting that ended.")
        l.notify = String(localized: "Notify me when it runs", comment: "Custom routine sheet: post a notification for each result.")
        l.proposeDraft = String(localized: "Propose an email draft", comment: "Custom routine sheet: the routine may propose an email the person opens in Gmail.")
        l.proposeDraftNote = String(localized: "Each draft waits in Pending Approvals. You open it in Gmail and send it yourself. Whimbrel never sends it.", comment: "Custom routine sheet: under Propose an email draft when it is on.")
        l.cancel = String(localized: "Cancel")
        l.save = String(localized: "Save routine", comment: "Custom routine sheet: saves the routine.")
        l.pickSource = String(localized: "Pick at least one thing to read.", comment: "Custom routine sheet: nothing to read is chosen.")
        l.nameEmpty = String(localized: "Give the routine a name.", comment: "Custom routine sheet: the name is empty.")
        l.nameTooLong = String(localized: "Use a shorter name.", comment: "Custom routine sheet: the name is too long.")
        l.instructionsEmpty = String(localized: "Say what the routine should do.", comment: "Custom routine sheet: the instructions are empty.")
        l.instructionsTooLong = String(localized: "Use shorter instructions.", comment: "Custom routine sheet: the instructions are too long.")
        l.badTime = String(localized: "Use a time like 08:30.", comment: "Custom routine sheet: the time is not HH:MM.")
        l.badDays = String(localized: "Pick at least one day.", comment: "Custom routine sheet: no weekday is chosen.")
        l.sourceInList = { source in
            switch source {
            case .meetings: String(localized: "meetings and their summaries", comment: "Custom routine: a source in the line that lists what each run reads.")
            case .transcripts: String(localized: "transcripts", comment: "Custom routine: a source in the line that lists what each run reads.")
            case .calendar: String(localized: "calendar events", comment: "Custom routine: a source in the line that lists what each run reads.")
            case .routineResults: String(localized: "past routine results", comment: "Custom routine: a source in the line that lists what each run reads.")
            case .capturedNotes: String(localized: "captured notes", comment: "Custom routine: a source in the line that lists what each run reads.")
            case .gmail: String(localized: "Gmail threads", comment: "Custom routine sheet: a source it can read, shown when Gmail is connected.")
            }
        }
        l.windowInLine = { window in
            switch window {
            case .sinceLastRun: String(localized: "since the last run", comment: "Custom routine: the end of the line that lists what each run reads.")
            case .lastDay: String(localized: "from the last day", comment: "Custom routine: the end of the line that lists what each run reads.")
            case .lastWeek: String(localized: "from the last 7 days", comment: "Custom routine: the end of the line that lists what each run reads.")
            case nil: String(localized: "for that meeting only", comment: "Custom routine: the end of the line that lists what an after-meeting run reads.")
            }
        }
        l.readsLine = { sources, window in
            String(localized: "Each run reads \(sources), \(window).", comment: "Custom routine sheet: what each run reads. The first placeholder lists the sources, the second says how far back.")
        }
        l.list = { ListFormatter.localizedString(byJoining: $0) }
        l.hostedNote = { provider in
            if provider == CustomRoutineAdapter.customServerMark {
                return String(localized: "This routine sends what it reads to your custom server each time it runs.")
            }
            return String(localized: "This routine sends what it reads to \(provider) each time it runs.", comment: "Custom routine sheet: when its model is hosted. The placeholder is the provider, for example Anthropic.")
        }
        let symbols = calendar.weekdaySymbols
        let short = calendar.shortWeekdaySymbols
        l.weekdayName = { iso in symbols[iso % 7] }
        l.weekdayShort = { iso in short[iso % 7] }
        l.time = { time(hhmm: $0, locale: locale) }
        l.everyDayAt = { String(localized: "Every day at \($0)", comment: "When a daily routine runs, on its starter routine card. The placeholder is a time, for example 5:30 PM.") }
        l.daysAt = { days, time in
            String(localized: "\(days) at \(time)", comment: "When a custom routine runs on chosen weekdays. The placeholders are the days, for example Mon, Wed and Fri, and a time.")
        }
        l.weeklyAt = { day, time in
            String(localized: "Every \(day) at \(time)", comment: "When a weekly custom routine runs. The placeholders are a weekday, for example Friday, and a time.")
        }
        let first = calendar.firstWeekday == 1 ? 7 : calendar.firstWeekday - 1
        l.weekOrder = (0..<7).map { (first - 1 + $0) % 7 + 1 }
        return l
    }

    static func actionLabels() -> WRoutineActionLabels {
        var a = WRoutineActionLabels()
        a.runNow = String(localized: "Run now", comment: "Runs a routine once, now.")
        a.running = String(localized: "Running", comment: "On the Run now button while the routine runs.")
        a.edit = String(localized: "Edit", comment: "Opens a custom routine's sheet.")
        a.delete = String(localized: "Delete", comment: "Deletes a custom routine, after a confirmation.")
        a.off = String(localized: "Off", comment: "After a custom routine's schedule when it is turned off.")
        a.cancel = String(localized: "Cancel")
        a.deleteConfirm = String(localized: "Delete routine", comment: "Confirms deleting a custom routine.")
        a.deleteBody = String(localized: "Past results stay in the Routines inbox until you delete them.", comment: "Under the question that confirms deleting a custom routine.")
        a.deleteTitle = { String(localized: "Delete \($0)?", comment: "Confirms deleting a custom routine. The placeholder is its name.") }
        a.runNowName = { String(localized: "Run \($0) now", comment: "Spoken name of a routine's Run now button. The placeholder is its name.") }
        a.editName = { String(localized: "Edit \($0)", comment: "Spoken name of a custom routine's Edit button. The placeholder is its name.") }
        a.deleteName = { String(localized: "Delete \($0)", comment: "Spoken name of a custom routine's Delete button. The placeholder is its name.") }
        return a
    }

    static func time(hhmm: String, locale: Locale) -> String {
        let parts = hhmm.split(separator: ":").compactMap { Int($0) }
        guard parts.count == 2, let date = Calendar.current.date(bySettingHour: parts[0], minute: parts[1], second: 0, of: Date()) else { return hhmm }
        return date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale))
    }

    /// The sheet's draft for a saved custom routine.
    static func draft(_ routine: CoreRoutine) -> WCustomRoutineDraft? {
        guard let c = routine.custom else { return nil }
        let cadence = WCustomCadenceKind(rawValue: c.cadence.kind) ?? .daily
        return WCustomRoutineDraft(
            name: routine.name, instructions: c.instructions, cadence: cadence, days: Set(c.cadence.days ?? [1, 2, 3, 4, 5]),
            weeklyDay: c.cadence.day ?? 5, time: routine.scheduleHhmm, sources: Set(c.sources.compactMap(WCustomSource.init(rawValue:))),
            window: WCustomWindow(rawValue: c.window) ?? .sinceLastRun, notify: c.notify, proposeGmailDraft: c.proposeGmailDraft,
            enabled: routine.enabled)
    }

    /// What core said when it refused a save or a delete.
    static func errorText(_ code: String) -> String {
        switch code {
        case "limit_reached": limitNote()
        case "name_empty": String(localized: "Give the routine a name.", comment: "Custom routine sheet: the name is empty.")
        case "name_too_long": String(localized: "Use a shorter name.", comment: "Custom routine sheet: the name is too long.")
        case "instructions_empty": String(localized: "Say what the routine should do.", comment: "Custom routine sheet: the instructions are empty.")
        case "instructions_too_long": String(localized: "Use shorter instructions.", comment: "Custom routine sheet: the instructions are too long.")
        case "bad_time": String(localized: "Use a time like 08:30.", comment: "Custom routine sheet: the time is not HH:MM.")
        case "bad_days": String(localized: "Pick at least one day.", comment: "Custom routine sheet: no weekday is chosen.")
        case "no_sources": String(localized: "Pick at least one thing to read.", comment: "Custom routine sheet: nothing to read is chosen.")
        case "not_found": String(localized: "That routine no longer exists.", comment: "A routine was deleted, here or on another device.")
        default: String(localized: "Couldn't save the routine. Try again.", comment: "Custom routine sheet: an unexpected error saving.")
        }
    }

    static func limitNote(max: Int = WCustomRoutineRules.maxCount) -> String {
        String(localized: "You have \(max) custom routines, the most allowed. Delete one to make another.", comment: "Automations: New routine is off because the limit is reached. The placeholder is the limit, 10.")
    }

    /// Which hosted provider a routine's model sends to, or nil when it runs on this Mac. Local-only keeps everything here.
    /// Stands for the custom server in `hostedProvider`'s answer: it has its own sentence, not a name.
    static let customServerMark = "custom"

    @MainActor
    static func hostedProvider(modelPref: String, routing: RoutingSettings) -> String? {
        if routing.localOnlyMode { return nil }
        if modelPref == "default" {
            // The user's own server: nothing to say when it is not set up (Ollama runs the routine) or is on this Mac.
            if routing.preferredProvider == .custom { return routing.customServerElsewhereInUse ? customServerMark : nil }
            return routing.preferredProvider == .ollama ? nil : routing.preferredProvider.displayName
        }
        if modelPref == "cheapest" {
            var names: [String] = []
            if routing.hasAnthropicKey { names.append(RoutingSettings.Provider.anthropic.displayName) }
            if routing.hasOpenAIKey { names.append(RoutingSettings.Provider.openai.displayName) }
            if routing.hasGoogleKey { names.append(RoutingSettings.Provider.google.displayName) }
            if routing.hasOpenRouterKey { names.append(RoutingSettings.Provider.openrouter.displayName) }
            return names.isEmpty ? nil : names.formatted(.list(type: .or))
        }
        guard let slash = modelPref.firstIndex(of: "/"), let provider = RoutingSettings.Provider(rawValue: String(modelPref[..<slash])) else { return nil }
        return provider == .ollama ? nil : provider.displayName
    }

    /// What Run now did, as the row says it.
    static func runNowText(_ outcome: CoreRunNowOutcome, name: String) -> String {
        switch outcome {
        case .ran(let runs, _) where !runs.isEmpty:
            String(localized: "Ran \(name). The result is in the Routines inbox.", comment: "After Run now. The placeholder is the routine's name.")
        case .ran(_, let skipped):
            if let reason = skipped.lazy.compactMap({ skipReasonText($0.reason) }).first {
                String(localized: "\(name) didn't run. \(reason)", comment: "After Run now when nothing ran. The first placeholder is the routine's name; the second is why, a full sentence.")
            } else {
                String(localized: "\(name) didn't run. The spend cap or a budget stopped it.", comment: "After Run now when nothing ran. The placeholder is the routine's name.")
            }
        case .recording:
            String(localized: "A meeting is recording. Routines wait until it ends.", comment: "After Run now while a meeting records.")
        case .notFound:
            String(localized: "That routine no longer exists.", comment: "A routine was deleted, here or on another device.")
        case .paused:
            String(localized: "Routines are paused while a client's items are deleted. If this lasts, quit and reopen Whimbrel.", comment: "After Run now while a client delete or expiry pauses background work.")
        case .notStarted:
            String(localized: "Routines have not started yet. Try again in a minute.", comment: "After Run now before the routine scheduler has started.")
        case let .failed(kind, detail) where kind == "db" && !detail.isEmpty:
            String(localized: "Couldn't run \(name). The database said: \(detail)", comment: "After Run now when the local database refused. The first placeholder is the routine's name; the second is the database's own error, in English.")
        case let .failed(_, detail) where !detail.isEmpty:
            String(localized: "Couldn't run \(name). \(detail)", comment: "After Run now when the run could not start. The first placeholder is the routine's name; the second is the reason, in English.")
        case .unreadable:
            String(localized: "Couldn't read what the run did. Check the Routines inbox.", comment: "After Run now when the app could not read core's reply; the run may have happened.")
        case .notRunnable, .failed:
            String(localized: "Couldn't run it. Try again.", comment: "After Run now when the run could not start.")
        }
    }

    /// The line Automations and the Routines inbox show while scheduled checks cannot run routines.
    static func tickProblemText(_ problem: RoutineTickProblem, now: Date = Date(), calendar: Calendar = .current) -> String {
        let time = calendar.isDate(problem.since, inSameDayAs: now)
            ? problem.since.formatted(date: .omitted, time: .shortened)
            : problem.since.formatted(date: .abbreviated, time: .shortened)
        return switch problem.kind {
        case .paused:
            String(localized: "Scheduled routines haven't run since \(time). Routines are paused while a client's items are deleted. If this lasts, quit and reopen Whimbrel.", comment: "Automations and the Routines inbox, while a client delete or expiry pauses background work. The placeholder is when the pause began.")
        case .failed:
            if let detail = problem.databaseDetail {
                String(localized: "Scheduled routines haven't run since \(time). Whimbrel couldn't check which routines are due. The database said: \(sentence(detail)). It tries again every minute.", comment: "Automations and the Routines inbox, while the local database refuses the routine check. The first placeholder is when it began; the second is the database's own error, in English.")
            } else {
                String(localized: "Scheduled routines haven't run since \(time). Whimbrel couldn't check which routines are due. It tries again every minute.", comment: "Automations and the Routines inbox, while the local database gives no answer to the routine check. The placeholder is when it began.")
            }
        case .noStore:
            String(localized: "Scheduled routines can't run because Whimbrel's database didn't open. Quit and reopen Whimbrel.", comment: "Automations and the Routines inbox, when the routine scheduler has no database.")
        }
    }

    /// Why a check skipped a routine, as a full sentence (#1273); nil for a reason this app does not know.
    static func skipReasonText(_ reason: CoreSkipReason, now: Date = Date(), calendar: Calendar = .current) -> String? {
        switch reason {
        case .spendCap(let resetAt):
            let time = shortTime(resetAt, now: now, calendar: calendar)
            return String(localized: "Today's AI spending limit is reached. It resets at \(time).", comment: "Why a routine did not run. The placeholder is when the limit resets, in local time.")
        case .budgetSpent(let provider):
            let name = CoreLLMError.providerNames[provider] ?? provider
            return String(localized: "Your monthly \(name) budget is used up.", comment: "Why a routine did not run. The placeholder is an AI provider, such as OpenAI.")
        case .noModelAnswered(let failure):
            return failure.map { CoreLLMError.providerFailureBecause($0).userFacingMessage } ?? CoreLLMError.providerFailure.userFacingMessage
        case .lastRunUnreadable(let detail):
            let line = detail.trimmingCharacters(in: .whitespacesAndNewlines)
            return line.isEmpty
                ? String(localized: "Whimbrel couldn't read this routine's last run.", comment: "Why a routine did not run, when the database gave no error text.")
                : String(localized: "Whimbrel couldn't read this routine's last run. The database said: \(line)", comment: "Why a routine did not run. The placeholder is the database's own error, in English.")
        case .notSaved(let detail):
            let line = detail.trimmingCharacters(in: .whitespacesAndNewlines)
            return line.isEmpty
                ? String(localized: "The answer couldn't be saved.", comment: "Why a routine's run is missing, when the database gave no error text.")
                : String(localized: "The answer couldn't be saved. The database said: \(line)", comment: "Why a routine's run is missing. The placeholder is the database's own error, in English.")
        case .other:
            return nil
        }
    }

    /// The line on a routine's Automations row while scheduled checks skip it: "Didn't run at 9:00 AM. ...".
    static func skipNoteText(_ note: RoutineSkipNote, now: Date = Date(), calendar: Calendar = .current) -> String? {
        guard let reason = skipReasonText(note.reason, now: now, calendar: calendar) else { return nil }
        let time = shortTime(note.since, now: now, calendar: calendar)
        return String(localized: "Didn't run at \(time). \(reason)", comment: "Automations, on a routine a scheduled check skipped. The first placeholder is when; the second is why, a full sentence.")
    }

    /// A time today, or a date and time on another day.
    private static func shortTime(_ date: Date, now: Date, calendar: Calendar) -> String {
        calendar.isDate(date, inSameDayAs: now)
            ? date.formatted(date: .omitted, time: .shortened)
            : date.formatted(date: .abbreviated, time: .shortened)
    }

    /// One line of error text without its final period, to sit inside a sentence.
    private static func sentence(_ line: String) -> String {
        var text = line
        while text.hasSuffix(".") { text.removeLast() }
        return text
    }

    /// Run now is offered on every routine but Meeting Prep and Away follow-up, which run around their own events.
    static func offersRunNow(template: String) -> Bool { template != "meeting_prep" && template != "away_follow_up" }

    /// The "Read: ..." line under a custom run's result, from the sources core recorded.
    static func readLine(outputJson: String, labels: WCustomRoutineLabels) -> String? {
        guard let object = try? JSONSerialization.jsonObject(with: Data(outputJson.utf8)) as? [String: Any],
              let codes = object["sources"] as? [String] else { return nil }
        let sources = codes.compactMap(WCustomSource.init(rawValue:))
        guard !sources.isEmpty else { return nil }
        let list = labels.list(sources.map(labels.sourceInList))
        return String(localized: "Read: \(list).", comment: "Under a custom routine's result: the sources it read.")
    }

    static func when(_ routine: CoreRoutine, labels: WCustomRoutineLabels) -> String {
        draft(routine).map { WCustomRoutineRules.when($0, labels: labels) } ?? ""
    }
}

// MARK: Run now state

/// Which routines are running now and what the last Run now said, shared by Automations and Settings.
@MainActor
final class RoutineRunNowState: ObservableObject {
    @Published private(set) var running: Set<Int64> = []
    @Published private(set) var notes: [Int64: String] = [:]

    func run(_ routine: CoreRoutine, scheduler: RoutineScheduler, done: @escaping () -> Void) {
        guard !running.contains(routine.id) else { return }
        running.insert(routine.id)
        notes[routine.id] = nil
        Task {
            let outcome = await scheduler.runNow(routineId: routine.id)
            running.remove(routine.id)
            notes[routine.id] = CustomRoutineAdapter.runNowText(outcome, name: routine.name)
            done()
        }
    }
}

// MARK: Sheet host

/// Which sheet is open: a new routine, or an existing one.
enum CustomRoutineSheetTarget: Identifiable, Equatable {
    case new
    case edit(CoreRoutine)

    var id: String {
        switch self {
        case .new: "new"
        case .edit(let r): "edit-\(r.id)"
        }
    }

    static func == (a: Self, b: Self) -> Bool { a.id == b.id }
}

/// The sheet, with the save through core. Closes on a save core accepts; shows core's reason otherwise.
struct CustomRoutineSheetHost: View {
    let appState: AppState
    let target: CustomRoutineSheetTarget
    let close: () -> Void
    let saved: () -> Void
    @State private var saveError: String?
    @State private var saving = false

    var body: some View {
        let routing = appState.routing
        let isNew: Bool
        let draft: WCustomRoutineDraft
        let modelPref: String
        switch target {
        case .new:
            isNew = true
            draft = WCustomRoutineDraft()
            modelPref = "default"
        case .edit(let routine):
            isNew = false
            draft = CustomRoutineAdapter.draft(routine) ?? WCustomRoutineDraft(name: routine.name)
            modelPref = routine.modelPref
        }
        return WCustomRoutineSheet(
            model: WCustomRoutineSheetModel(
                labels: CustomRoutineAdapter.labels(), isNew: isNew, draft: draft, gmailConnected: appState.gmailConnectorState.defaultEmail != nil,
                hostedProvider: CustomRoutineAdapter.hostedProvider(modelPref: modelPref, routing: routing)),
            saveError: saveError, saving: saving, onCancel: close, onSave: save)
        .redesignThemed()
    }

    private func save(_ draft: WCustomRoutineDraft) {
        guard let store = appState.coreStore, let json = WCustomRoutineRules.input(draft).json() else { return }
        let id: Int64 = if case .edit(let r) = target { r.id } else { 0 }
        saving = true
        saveError = nil
        CoreMemoryStore.accessQueue.async {
            let result = store.saveCustomRoutine(id: id, inputJSON: json)
            DispatchQueue.main.async {
                saving = false
                switch result {
                case .success:
                    saved()
                    close()
                case .failure(let error):
                    saveError = CustomRoutineAdapter.errorText(error.code)
                case nil:
                    saveError = CustomRoutineAdapter.errorText("db")
                }
            }
        }
    }
}

// MARK: Automations section

/// Your own routines on Automations: each with Run now, Edit and Delete, and New routine (off at the limit).
struct CustomRoutinesSection: View {
    @EnvironmentObject var appState: AppState

    var body: some View {
        CustomRoutinesBody(appState: appState)
    }
}

private struct CustomRoutinesBody: View {
    let appState: AppState
    @StateObject private var runtime: AutomationsRuntime
    @ObservedObject private var runNow: RoutineRunNowState
    /// Its skips change with each minute's check (#1273).
    @ObservedObject private var scheduler: RoutineScheduler
    @State private var sheet: CustomRoutineSheetTarget?

    init(appState: AppState) {
        self.appState = appState
        _runtime = StateObject(wrappedValue: AutomationsRuntime(appState: appState))
        runNow = appState.routineRunNow
        scheduler = appState.routineScheduler
    }

    var body: some View {
        let labels = CustomRoutineAdapter.labels()
        let custom = runtime.routines.filter(\.isCustom)
        let model = WCustomRoutinesModel(
            title: String(localized: "Your routines", comment: "Automations: heading of the routines the person wrote."),
            intro: String(localized: "Write your own: what it reads, what it makes, and when it runs.", comment: "Automations: under Your routines."),
            newRoutine: labels.newRoutine,
            limitNote: WCustomRoutineRules.canCreate(liveCount: custom.count) ? nil : CustomRoutineAdapter.limitNote(),
            actions: CustomRoutineAdapter.actionLabels(),
            routines: custom.map { r in
                WCustomRoutineItem(
                    id: String(r.id), name: r.name, when: CustomRoutineAdapter.when(r, labels: labels), enabled: r.enabled,
                    note: runNow.notes[r.id] ?? scheduler.skips[r.id].flatMap { CustomRoutineAdapter.skipNoteText($0) },
                    running: runNow.running.contains(r.id))
            })
        WCustomRoutines(
            model: model,
            newRoutine: { sheet = .new },
            runNow: { id in
                guard let r = custom.first(where: { String($0.id) == id }) else { return }
                runNow.run(r, scheduler: appState.routineScheduler) { runtime.refresh() }
            },
            edit: { id in
                guard let r = custom.first(where: { String($0.id) == id }) else { return }
                sheet = .edit(r)
            },
            delete: { id in
                guard let r = custom.first(where: { String($0.id) == id }) else { return }
                runtime.write { _ = $0.deleteCustomRoutine(id: r.id) }
            })
        .redesignThemed()
        .onAppear { runtime.refresh() }
        .onReceive(appState.contentSyncCoordinator.$lastSyncedAt.dropFirst()) { _ in runtime.refresh() }
        .sheet(item: $sheet) { target in
            CustomRoutineSheetHost(appState: appState, target: target, close: { sheet = nil }, saved: { runtime.refresh() })
        }
    }
}
