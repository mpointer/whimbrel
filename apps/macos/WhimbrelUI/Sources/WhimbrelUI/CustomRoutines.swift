import SwiftUI

// Custom routines (docs/superpowers/specs/2026-11-29-custom-routines-design.md): a routine a person writes. The sheet that makes
// or edits one, the rules it checks before saving, and the Automations section that lists them. Every word comes from the app
// in the labels (CustomRoutinesStrings.swift), already in the person's language; the English defaults are the catalog keys.

// MARK: Rules (pure, tested)

public enum WCustomRoutineRules {
    /// Core's limits (`memory::custom_routine`).
    public static let maxCount = 10
    public static let nameMax = 60
    public static let instructionsMax = 2000

    /// Whether another custom routine may be made: the limit only blocks making a new one.
    public static func canCreate(liveCount: Int) -> Bool { liveCount < maxCount }

    /// The first reason the draft cannot be saved, or nil.
    public static func problem(_ d: WCustomRoutineDraft, labels l: WCustomRoutineLabels) -> String? {
        let name = d.name.trimmingCharacters(in: .whitespacesAndNewlines)
        let instructions = d.instructions.trimmingCharacters(in: .whitespacesAndNewlines)
        if name.isEmpty { return l.nameEmpty }
        if name.count > nameMax { return l.nameTooLong }
        if instructions.isEmpty { return l.instructionsEmpty }
        if instructions.count > instructionsMax { return l.instructionsTooLong }
        if d.cadence != .afterMeeting, WTimeRule.parse(d.time) == nil { return l.badTime }
        if d.cadence == .weekdays, d.days.isEmpty { return l.badDays }
        if d.sources.isEmpty { return l.pickSource }
        return nil
    }

    /// The sources in the sheet's order.
    public static func ordered(_ sources: Set<WCustomSource>) -> [WCustomSource] {
        WCustomSource.allCases.filter(sources.contains)
    }

    /// The sources a run reads. After each meeting only the meeting's own record (its summary and transcript) is read.
    public static func effectiveSources(_ d: WCustomRoutineDraft) -> [WCustomSource] {
        let all = ordered(d.sources)
        return d.cadence == .afterMeeting ? all.filter { $0 == .meetings || $0 == .transcripts } : all
    }

    /// "Each run reads ..., since the last run." Nil when nothing is chosen (the sheet then says to pick one), or when after
    /// each meeting nothing it reads is about the meeting.
    public static func readsLine(_ d: WCustomRoutineDraft, labels l: WCustomRoutineLabels) -> String? {
        let sources = effectiveSources(d)
        guard !sources.isEmpty else { return nil }
        let window = d.cadence == .afterMeeting ? l.windowInLine(nil) : l.windowInLine(d.window)
        return l.readsLine(l.list(sources.map(l.sourceInList)), window)
    }

    /// The hosted model note, when the routine's model is hosted.
    public static func hostedNote(provider: String?, labels l: WCustomRoutineLabels) -> String? {
        guard let provider, !provider.isEmpty else { return nil }
        return l.hostedNote(provider)
    }

    /// When the routine runs, for its row: "Every day at 9:00 AM", "Mon, Wed and Fri at 9:00 AM", "Every Friday at 4:00 PM",
    /// "After each meeting".
    public static func when(_ d: WCustomRoutineDraft, labels l: WCustomRoutineLabels) -> String {
        let time = l.time(d.time)
        switch d.cadence {
        case .daily: return l.everyDayAt(time)
        case .weekdays:
            let days = l.weekOrder.filter(d.days.contains).map(l.weekdayShort)
            return l.daysAt(l.list(days), time)
        case .weekly: return l.weeklyAt(l.weekdayName(d.weeklyDay), time)
        case .afterMeeting: return l.afterEachMeeting
        }
    }

    /// Core's save input. Gmail is read only when chosen; nothing is added or dropped here.
    public static func input(_ d: WCustomRoutineDraft) -> WCustomRoutineInput {
        let cadence: WCustomRoutineInput.Cadence
        switch d.cadence {
        case .daily: cadence = .init(kind: d.cadence.rawValue)
        case .weekdays: cadence = .init(kind: d.cadence.rawValue, days: d.days.sorted())
        case .weekly: cadence = .init(kind: d.cadence.rawValue, day: d.weeklyDay)
        case .afterMeeting: cadence = .init(kind: d.cadence.rawValue)
        }
        return WCustomRoutineInput(
            name: d.name.trimmingCharacters(in: .whitespacesAndNewlines),
            instructions: d.instructions.trimmingCharacters(in: .whitespacesAndNewlines),
            cadence: cadence,
            scheduleHhmm: WTimeRule.parse(d.time) ?? "09:00",
            sources: ordered(d.sources).map(\.rawValue),
            window: d.window.rawValue,
            notify: d.notify,
            proposeGmailDraft: d.proposeGmailDraft,
            enabled: d.enabled)
    }

    /// Whether the Gmail source is offered: when Gmail is connected, or when the routine already reads it (so an edit on a
    /// computer without Gmail never drops it unseen).
    public static func offersGmail(_ d: WCustomRoutineDraft, gmailConnected: Bool) -> Bool {
        gmailConnected || d.sources.contains(.gmail)
    }
}

// MARK: Sheet

public struct WCustomRoutineSheetModel: Sendable {
    public var labels: WCustomRoutineLabels
    public var isNew: Bool
    public var draft: WCustomRoutineDraft
    public var gmailConnected: Bool
    /// The hosted provider the routine's model sends to, or nil when it runs on this computer.
    public var hostedProvider: String?

    public init(labels: WCustomRoutineLabels = WCustomRoutineLabels(), isNew: Bool, draft: WCustomRoutineDraft, gmailConnected: Bool, hostedProvider: String?) {
        self.labels = labels
        self.isNew = isNew
        self.draft = draft
        self.gmailConnected = gmailConnected
        self.hostedProvider = hostedProvider
    }
}

/// The sheet that makes or edits a custom routine. `saveError` is what core said when the last save was refused; `saving`
/// keeps Save from being pressed twice.
public struct WCustomRoutineSheet: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @State private var draft: WCustomRoutineDraft
    let model: WCustomRoutineSheetModel
    let saveError: String?
    let saving: Bool
    let onCancel: () -> Void
    let onSave: (WCustomRoutineDraft) -> Void

    public init(
        model: WCustomRoutineSheetModel, saveError: String? = nil, saving: Bool = false, onCancel: @escaping () -> Void,
        onSave: @escaping (WCustomRoutineDraft) -> Void
    ) {
        self.model = model
        self.saveError = saveError
        self.saving = saving
        self.onCancel = onCancel
        self.onSave = onSave
        _draft = State(initialValue: model.draft)
    }

    private var l: WCustomRoutineLabels { model.labels }

    public var body: some View {
        let problem = WCustomRoutineRules.problem(draft, labels: l)
        VStack(alignment: .leading, spacing: 0) {
            Text(model.isNew ? l.newRoutine : l.editRoutine)
                .wFont(.title).foregroundStyle(theme.textPrimary)
                .accessibilityAddTraits(.isHeader)
                .padding(theme.space(20))
            ScrollView {
                VStack(alignment: .leading, spacing: theme.space(16)) {
                    WSettingsCard {
                        WSettingsTextFieldRow(label: l.name, text: $draft.name, fieldWidth: 320)
                        WSettingsTextEditorRow(label: l.instructions, description: l.instructionsPlaceholder, text: $draft.instructions, minHeight: 110)
                    }
                    WSettingsCard(heading: l.whenItRuns) { whenRows }
                    WSettingsCard(heading: l.whatItReads) { readsRows }
                    WSettingsCard {
                        WSettingsRow(label: l.notify, isOn: draft.notify, onChange: { draft.notify = $0 })
                        WSettingsRow(
                            label: l.proposeDraft, description: draft.proposeGmailDraft ? l.proposeDraftNote : nil, isOn: draft.proposeGmailDraft,
                            onChange: { draft.proposeGmailDraft = $0 })
                    }
                }
                .padding(.horizontal, theme.space(20))
                .padding(.bottom, theme.space(12))
            }
            footer(problem: problem)
        }
        .frame(width: 600 * k)
        .frame(minHeight: 520 * k, idealHeight: 680 * k)
        .background(theme.backgroundPage)
    }

    @ViewBuilder
    private var whenRows: some View {
        let cadences: [(WCustomCadenceKind, String)] = [
            (.daily, l.everyDay), (.weekdays, l.onChosenDays), (.weekly, l.onceAWeek), (.afterMeeting, l.afterEachMeeting),
        ]
        WSettingsPickerRow<WCustomCadenceKind>(
            label: l.whenItRuns, options: cadences.map { WSettingsOption(id: $0.0, title: $0.1) }, selection: draft.cadence, style: .menu,
            onSelect: { draft.cadence = $0 })
        if draft.cadence == .weekdays {
            WSettingsRowFrame(label: l.days, detail: nil, controlSpeaksLabel: false, alwaysStacked: true) {
                HStack(spacing: theme.space(10)) {
                    ForEach(l.weekOrder, id: \.self) { day in
                        WCheckbox(l.weekdayShort(day), isOn: draft.days.contains(day), onChange: { on in
                            if on { draft.days.insert(day) } else { draft.days.remove(day) }
                        })
                        .accessibilityLabel(l.weekdayName(day))
                    }
                }
            }
        }
        if draft.cadence == .weekly {
            WSettingsPickerRow<Int>(
                label: l.day, options: l.weekOrder.map { WSettingsOption(id: $0, title: l.weekdayName($0)) }, selection: draft.weeklyDay,
                style: .menu, onSelect: { draft.weeklyDay = $0 })
        }
        if draft.cadence != .afterMeeting {
            WSettingsTextFieldRow(
                label: l.at, text: $draft.time, placeholder: l.timePlaceholder, fieldWidth: 100,
                error: WTimeRule.parse(draft.time) == nil ? l.badTime : nil)
        }
    }

    @ViewBuilder
    private var readsRows: some View {
        let offered = WCustomSource.allCases.filter { $0 != .gmail || WCustomRoutineRules.offersGmail(draft, gmailConnected: model.gmailConnected) }
        ForEach(offered, id: \.self) { source in
            WSettingsRow(label: title(source), isOn: draft.sources.contains(source), style: .checkbox, onChange: { on in
                if on { draft.sources.insert(source) } else { draft.sources.remove(source) }
            })
        }
        if draft.cadence == .afterMeeting {
            wNote(l.readsThatMeetingOnly)
        } else {
            let windows: [(WCustomWindow, String)] = [(.sinceLastRun, l.sinceLastRun), (.lastDay, l.lastDay), (.lastWeek, l.lastWeek)]
            WSettingsPickerRow<WCustomWindow>(
                label: l.howFarBack, options: windows.map { WSettingsOption(id: $0.0, title: $0.1) }, selection: draft.window, style: .menu,
                onSelect: { draft.window = $0 })
        }
    }

    private func title(_ source: WCustomSource) -> String {
        switch source {
        case .meetings: l.meetings
        case .transcripts: l.transcripts
        case .calendar: l.calendar
        case .routineResults: l.routineResults
        case .capturedNotes: l.capturedNotes
        case .gmail: l.gmail
        }
    }

    private func footer(problem: String?) -> some View {
        VStack(alignment: .leading, spacing: theme.space(8)) {
            Text(WCustomRoutineRules.readsLine(draft, labels: l) ?? l.pickSource)
                .wFont(.secondary).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
            if let hosted = WCustomRoutineRules.hostedNote(provider: model.hostedProvider, labels: l) {
                Text(hosted).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
            if let error = saveError ?? problem {
                Text(error).wFont(.secondary).foregroundStyle(theme.color(.error)).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: theme.space(10)) {
                Spacer()
                WButton(l.cancel, kind: .secondary, action: onCancel).fixedSize().keyboardShortcut(.cancelAction)
                WButton(l.save, kind: .primary, reason: problem) { if problem == nil, !saving { onSave(draft) } }
                    .fixedSize()
                    .keyboardShortcut(.defaultAction)
                    .disabled(problem != nil || saving)
            }
        }
        .padding(theme.space(20))
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(theme.backgroundCard)
    }
}

// MARK: Automations section

/// One custom routine on Automations.
public struct WCustomRoutineItem: Identifiable, Equatable, Sendable {
    public let id: String
    public var name: String
    public var when: String
    public var enabled: Bool
    /// The last Run now's result, or why it did not run.
    public var note: String?
    public var running: Bool
    /// Why Run now is not offered right now (the routine cannot run here).
    public var runNowDisabledReason: String?

    public init(id: String, name: String, when: String, enabled: Bool, note: String? = nil, running: Bool = false, runNowDisabledReason: String? = nil) {
        self.id = id
        self.name = name
        self.when = when
        self.enabled = enabled
        self.note = note
        self.running = running
        self.runNowDisabledReason = runNowDisabledReason
    }
}

public struct WCustomRoutinesModel: Sendable {
    public var title: String
    public var intro: String
    public var newRoutine: String
    /// Set when the limit is reached: New routine is off and this says why.
    public var limitNote: String?
    public var actions: WRoutineActionLabels
    public var routines: [WCustomRoutineItem]

    public init(title: String, intro: String, newRoutine: String, limitNote: String?, actions: WRoutineActionLabels = WRoutineActionLabels(), routines: [WCustomRoutineItem]) {
        self.title = title
        self.intro = intro
        self.newRoutine = newRoutine
        self.limitNote = limitNote
        self.actions = actions
        self.routines = routines
    }
}

public struct WCustomRoutines: View {
    @Environment(\.wTheme) private var theme
    @State private var confirmingDelete: WCustomRoutineItem?
    let model: WCustomRoutinesModel
    let newRoutine: () -> Void
    let runNow: (String) -> Void
    let edit: (String) -> Void
    let delete: (String) -> Void

    public init(
        model: WCustomRoutinesModel, newRoutine: @escaping () -> Void, runNow: @escaping (String) -> Void, edit: @escaping (String) -> Void,
        delete: @escaping (String) -> Void
    ) {
        self.model = model
        self.newRoutine = newRoutine
        self.runNow = runNow
        self.edit = edit
        self.delete = delete
    }

    public var body: some View {
        let a = model.actions
        VStack(alignment: .leading, spacing: theme.space(10)) {
            WSectionLabel(model.title)
            Text(model.intro).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            if !model.routines.isEmpty {
                VStack(alignment: .leading, spacing: theme.space(12)) {
                    ForEach(model.routines) { routine in row(routine, a) }
                }
                .padding(theme.space(14))
                .frame(maxWidth: .infinity, alignment: .leading)
                .wCard()
            }
            WButton(model.newRoutine, glyph: "plus", kind: .secondary, reason: model.limitNote, action: newRoutine)
                .fixedSize()
                .disabled(model.limitNote != nil)
            if let limit = model.limitNote {
                Text(limit).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .wDeleteRoutineConfirmation(item: $confirmingDelete, labels: a, delete: { delete($0.id) })
    }

    private func row(_ routine: WCustomRoutineItem, _ a: WRoutineActionLabels) -> some View {
        VStack(alignment: .leading, spacing: theme.space(6)) {
            HStack(alignment: .firstTextBaseline, spacing: theme.space(12)) {
                VStack(alignment: .leading, spacing: theme.space(2)) {
                    Text(routine.name).wFont(.bodyStrong).foregroundStyle(theme.textPrimary)
                    Text(routine.enabled ? routine.when : "\(routine.when) · \(a.off)").wFont(.secondary).foregroundStyle(theme.textSecondary)
                }
                Spacer(minLength: theme.space(8))
                WButton(routine.running ? a.running : a.runNow, glyph: "play", kind: .secondary, reason: routine.runNowDisabledReason) { runNow(routine.id) }
                    .fixedSize()
                    .disabled(routine.running || routine.runNowDisabledReason != nil)
                    .accessibilityLabel(a.runNowName(routine.name))
                WButton(a.edit, kind: .quiet) { edit(routine.id) }
                    .fixedSize()
                    .accessibilityLabel(a.editName(routine.name))
                WButton(a.delete, kind: .destructiveText) { confirmingDelete = routine }
                    .fixedSize()
                    .accessibilityLabel(a.deleteName(routine.name))
            }
            if let note = routine.note ?? routine.runNowDisabledReason {
                Text(note).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .contain)
    }
}

extension View {
    /// "Delete <name>?": past results stay. Shared by Automations and Settings.
    func wDeleteRoutineConfirmation<Item: Identifiable>(
        item: Binding<Item?>, labels a: WRoutineActionLabels, name: @escaping (Item) -> String, delete: @escaping (Item) -> Void
    ) -> some View {
        confirmationDialog(
            item.wrappedValue.map { a.deleteTitle(name($0)) } ?? "", isPresented: Binding(get: { item.wrappedValue != nil }, set: { if !$0 { item.wrappedValue = nil } }),
            titleVisibility: .visible, presenting: item.wrappedValue
        ) { target in
            Button(a.deleteConfirm, role: .destructive) { delete(target) }
            Button(a.cancel, role: .cancel) {}
        } message: { _ in
            Text(a.deleteBody)
        }
    }

    func wDeleteRoutineConfirmation(item: Binding<WCustomRoutineItem?>, labels a: WRoutineActionLabels, delete: @escaping (WCustomRoutineItem) -> Void) -> some View {
        wDeleteRoutineConfirmation(item: item, labels: a, name: \.name, delete: delete)
    }
}
