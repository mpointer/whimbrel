import SwiftUI

// The AI section drawn on the settings parts: Local-only first, then where AI runs, Whimbrel AI, each hosted provider
// with its key, Ollama, small tasks, image search, TypeSafe, the defaults and limits, model usage and Prompts. The app
// builds the model from its state and passes the actions. A saved key is never given to the view: key rows know only
// whether one is saved, and Remove asks first.

public struct WAISettingsView: View {
    @Environment(\.wTheme) private var theme
    @State private var removing: String?
    @State private var page: String?
    let model: WAIModel
    let actions: WAIActions
    let highlighted: String?
    /// A search hit to show: its page opens first.
    let revealing: String?

    public init(
        model: WAIModel, actions: WAIActions, highlighted: String? = nil, revealing: String? = nil, initiallyRemoving: String? = nil,
        initialPage: String? = nil
    ) {
        self.model = model
        self.actions = actions
        self.highlighted = highlighted
        self.revealing = revealing
        _removing = State(initialValue: initiallyRemoving)
        _page = State(initialValue: initialPage ?? Self.page(for: revealing ?? highlighted, model: model))
    }

    private func on(_ id: String) -> Bool { highlighted == id }

    /// The pages after the first, which keeps Local-only mode (#1338).
    /// Where buttons that set up AI land: Providers, or the first page while it shows "Pick where AI runs".
    public static let providersPage = "ai.page.providers"

    public static func pages(labels l: WAILabels, anchors a: WAIAnchors) -> [WSettingsSubpage] {
        [
            WSettingsSubpage(id: providersPage, title: l.providersPage, summary: l.providersPageSummary,
                             anchors: [a.whimbrelAI, a.anthropicKey, a.openaiKey, a.googleKey, a.openrouterKey, a.ollama, a.customServer]),
            WSettingsSubpage(id: "ai.page.tasks", title: l.tasksPage, summary: l.tasksPageSummary, anchors: [a.typesafe, a.provider, a.model, a.dailyCap, a.spend, a.imageSearch]),
            WSettingsSubpage(id: "ai.page.usage", title: l.usagePage, summary: l.usagePageSummary, anchors: [a.usage, a.prompts]),
        ]
    }

    /// The page that shows `target`. While the first page shows "Pick where AI runs", a request for Providers stays there.
    public static func page(for target: String?, model: WAIModel) -> String? {
        if target == providersPage, model.onRamp != nil { return nil }
        return WSettingsSubpage.page(for: target, in: pages(labels: model.labels, anchors: model.anchors))
    }

    public var body: some View {
        WSettingsSubpageStack(sectionTitle: model.labels.sectionTitle, pages: Self.pages(labels: model.labels, anchors: model.anchors), open: $page) {
            // Someone with no AI set up sees where to start without opening a page. The Providers hand-off then lands on
            // the top of this page (the anchor sits on Local-only, so that card is never scrolled away).
            if let onRamp = model.onRamp {
                localOnlyCard.wAnchor(Self.providersPage)
                onRampCard(onRamp)
            } else {
                localOnlyCard
            }
        } page: { id in
            VStack(alignment: .leading, spacing: theme.space(16)) {
                switch id {
                case Self.providersPage:
                    whimbrelCard
                    ForEach(model.providers) { providerCard($0) }
                    if model.includesOtherComputers {
                        Text(model.labels.includesOtherComputers).wFont(.secondary).foregroundStyle(theme.textSecondary)
                            .padding(.horizontal, theme.space(14))
                    }
                    ollamaCard
                    WCustomServerCard(model: model.customServer, labels: model.labels, actions: actions, highlighted: highlighted, onRemoveKey: { removing = WCustomServerCard.keyID })
                        .wSettingsAnchored(model.anchors.customServer, highlighted: highlighted)
                case "ai.page.tasks": smallTasksCard; imageSearchCard; typeSafeCard; routingCard
                default: usageCard; promptsCard
                }
            }
        }
        // A hit on this section opens its page, or goes back to the first page for Local-only mode.
        .onChange(of: revealing) { _, target in
            let isPage = Self.pages(labels: model.labels, anchors: model.anchors).contains { $0.id == target }
            if let target, model.anchors.all.contains(target) || isPage { page = Self.page(for: target, model: model) }
        }
        .sheet(isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } })) {
            if let id = removing {
                WConfirm(
                    title: id == WCustomServerCard.keyID ? model.labels.removeServerKeyTitle : model.labels.removeKeyTitle(keyTitle(id)),
                    message: model.labels.removeKeyMessage,
                    confirmTitle: model.labels.remove,
                    onConfirm: { removing = nil; actions.removeKey(id) }, onCancel: { removing = nil })
                    .padding(theme.space(12))
            }
        }
    }

    private func keyTitle(_ id: String) -> String {
        if let provider = model.providers.first(where: { $0.id == id }) { return provider.name }
        if id == "typesafe" { return model.typeSafe.key.title }
        return model.imageSearchKey.title
    }

    private func secretRow(_ id: String, _ key: WKeyRowModel, description: String? = nil, isEnabled: Bool = true, disabledReason: String? = nil) -> some View {
        WSettingsSecretRow(
            label: key.title, description: description, isSaved: key.isSaved, savedRefused: key.refused, placeholder: key.placeholder, status: key.status,
            isEnabled: isEnabled, disabledReason: disabledReason, highlighted: key.anchor.map(on) ?? false,
            liveHint: { actions.keyHint(id, $0) },
            onSave: { actions.saveKey(id, $0) }, onRemove: { removing = id })
            .wAnchor(key.anchor ?? id)
    }

    // MARK: Local-only, first

    private var localOnlyCard: some View {
        let l = model.labels
        let a = model.anchors
        return WSettingsCard(heading: l.heading, description: l.intro) {
            WSettingsRow(
                label: l.localOnly, description: l.localOnlyNote, isOn: model.localOnly, highlighted: on(a.localOnly), onChange: actions.setLocalOnly
            )
            .wAnchor(a.localOnly)
            if model.localModel.offersRemove {
                WSettingsRow(label: l.smallLocalModel, buttonTitle: l.removeLocalModel, action: actions.removeLocalModel)
            }
        }
    }

    private func onRampCard(_ ramp: WOnRampModel) -> some View {
        let l = model.labels
        return WSettingsCard(heading: l.onRampHeading, description: l.onRampIntro) {
            WSettingsLinkRow(label: l.installOllama, kind: .external, action: { actions.openURL(ramp.installOllamaURL) })
            if let gemini = ramp.geminiKeyURL {
                WSettingsLinkRow(label: l.freeGeminiKey, kind: .external, action: { actions.openURL(gemini) })
            }
            wNote(l.onRampNote)
        }
    }

    // MARK: Whimbrel AI

    private var whimbrelCard: some View {
        let l = model.labels
        let w = model.whimbrel
        return WSettingsCard(heading: l.whimbrelAI) {
            if w.signedIn {
                if let allowance = w.allowanceLine { wNote(allowance) }
                if let balance = w.balanceLine { wNote(balance) }
                if let low = w.lowWarning {
                    WNoticeBox(tone: .warning, text: low).padding(.horizontal, theme.space(14)).padding(.vertical, theme.space(8)).overlay(alignment: .top) { WHairline() }
                }
                if !w.packs.isEmpty {
                    WSettingsRow(label: l.addCredit) {
                        WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(6)) {
                            ForEach(w.packs) { pack in WButton(pack.title, kind: .secondary) { actions.buyCredit(pack.id) } }
                        }
                    }
                }
                if let error = w.billingError {
                    WSettingsRowFrame(label: "", detail: nil, controlSpeaksLabel: false, errorText: error) { EmptyView() }
                }
                if let status = w.models { WModelStatusRow(status: status, refreshTitle: l.refreshModels) { actions.refreshModels("whimbrel") } }
            } else {
                wNote(l.signInToUse)
            }
            if let terms = w.terms { wNote(terms) }
        }
        .wSettingsAnchored(model.anchors.whimbrelAI, highlighted: highlighted)
    }

    // MARK: A hosted provider

    private func providerCard(_ p: WProviderModel) -> some View {
        let l = model.labels
        return WSettingsCard(heading: p.name) {
            ForEach(p.links) { link in
                WSettingsLinkRow(label: link.title, kind: .external, action: { actions.openURL(link.url) })
            }
            secretRow(p.id, p.key, description: [p.keyNote, p.costLine, p.termsLine].compactMap { $0 }.joined(separator: "\u{000A}\u{000A}").nilIfEmpty)
            if let month = p.monthText {
                if let fraction = p.monthFraction {
                    WSettingsProgressRow(label: month, description: p.monthOver ? l.overBudget : nil, fraction: fraction)
                } else {
                    // No budget, so nothing to measure against: the figure alone. A bar with no fraction is the "working"
                    // animation, which read as something still loading.
                    WSettingsRowFrame(label: month, detail: nil, controlSpeaksLabel: false) { EmptyView() }
                }
            }
            WSettingsNumberFieldRow(
                label: l.monthlyBudget, value: p.budgetDollars, rule: WBudgetRule.rule(maxCents: model.maxBudgetCents), prefix: l.dollar,
                placeholder: l.none, fieldWidth: 110, onCommit: { actions.setBudget(p.id, $0) })
            WSettingsRow(
                label: l.syncToDevices, isOn: p.syncOn, isEnabled: p.key.isSaved, disabledReason: p.key.isSaved ? nil : l.saveKeyFirst,
                onChange: { actions.setSync(p.id, $0) })
            if let choice = p.modelChoice {
                modelRow(choice, label: l.providerModel, placeholder: "", set: { actions.setProviderModel(p.id, $0) })
            }
            if let status = p.models { WModelStatusRow(status: status, refreshTitle: l.refreshModels) { actions.refreshModels(p.id) } }
            if let billing = p.billingConfirmed {
                WSettingsRow(label: l.googleBilling, description: l.googleBillingNote, isOn: billing, onChange: actions.setGoogleBilling)
            }
            if p.id == "openrouter", p.key.isSaved { modelRow(model.openRouterModel, label: l.openRouterModel, placeholder: l.openRouterPlaceholder, includesNotPicked: true, set: actions.setOpenRouterModel) }
        }
    }

    /// A model chosen from a list, or typed when the list is empty.
    @ViewBuilder
    private func modelRow(_ control: WDefaultModelControl, label: String, placeholder: String, includesNotPicked: Bool = false, highlighted anchored: Bool = false, set: @escaping (String) -> Void) -> some View {
        let l = model.labels
        switch control {
        case .picker(let options, let selection):
            let all = (includesNotPicked ? [WSettingsOption(id: "", title: l.notPicked)] : []) + options.map { WSettingsOption(id: $0, title: $0) }
            WSettingsPickerRow<String>(label: label, options: all, selection: selection, style: .menu, highlighted: anchored, onSelect: set)
        case .text(let value):
            WSettingsTextFieldRow(label: label, text: Binding(get: { value }, set: set), placeholder: placeholder, highlighted: anchored)
        case .none:
            WSettingsRow(label: label, description: l.noModelsLoaded, highlighted: anchored) { EmptyView() }
        }
    }

    // MARK: Ollama

    private var ollamaCard: some View {
        let l = model.labels
        let o = model.ollama
        return WSettingsCard(heading: l.ollama, description: l.ollamaNote) {
            WSettingsRow(label: l.useLocalModel, description: o.useLocalCaption, isOn: o.useLocalModel, onChange: actions.setUseLocalModel)
            WModelStatusRow(status: o.models, refreshTitle: l.refreshModels) { actions.refreshModels("ollama") }
            if let missing = o.missingChoice {
                WSettingsRowFrame(label: "", detail: nil, controlSpeaksLabel: false, errorText: missing) { EmptyView() }
            }
            WSettingsRow(label: l.remoteGoogleData, description: l.remoteGoogleDataNote, isOn: o.remoteGoogleData, onChange: actions.setRemoteGoogleData)
        }
        .wSettingsAnchored(model.anchors.ollama, highlighted: highlighted)
    }

    private var smallTasksCard: some View {
        let l = model.labels
        return WSettingsCard {
            WSettingsRow(label: l.cheapFirst, description: l.cheapFirstNote, isOn: model.cheapFirst, onChange: actions.setCheapFirst)
        }
    }

    private var imageSearchCard: some View {
        WSettingsCard {
            secretRow("imageSearch", model.imageSearchKey, description: model.labels.imageSearchNote)
        }
    }

    // MARK: TypeSafe

    private var typeSafeCard: some View {
        let l = model.labels
        let t = model.typeSafe
        return WSettingsCard(heading: l.typesafeHeading) {
            secretRow("typesafe", t.key)
            WSettingsRow(
                label: l.rankEmail, description: l.rankEmailNote, isOn: t.rankEmail, isEnabled: t.hasKey,
                disabledReason: t.hasKey ? nil : l.saveTypesafeFirst, onChange: actions.setRankEmail)
            if t.rankRejected { WNoteRow(line: WSettingNote(id: "rankRejected", text: l.typesafeRejected, tone: .problem), onAction: {}) }
            WSettingsRow(
                label: l.sortTopics, description: l.sortTopicsNote, isOn: t.sortTopics, isEnabled: t.hasKey,
                disabledReason: t.hasKey ? nil : l.saveTypesafeFirst, onChange: actions.setSortTopics)
            ForEach(t.sortNotes) { line in WNoteRow(line: line) { actions.noteAction(line.id) } }
            WSettingsRow(
                label: l.titleCheck, description: l.titleCheckNote, isOn: t.titleCheck, isEnabled: t.hasKey,
                disabledReason: t.hasKey ? nil : l.saveTypesafeFirst, onChange: actions.setTitleCheck)
        }
        .wSettingsAnchored(model.anchors.typesafe, highlighted: highlighted)
    }

    // MARK: Defaults and limits

    private var routingCard: some View {
        let l = model.labels
        let a = model.anchors
        let r = model.routing
        return WSettingsCard(heading: l.defaultsHeading) {
            WSettingsPickerRow<String>(
                label: l.defaultProvider, options: wOptions(r.providers), selection: r.provider, style: .segmented,
                highlighted: on(a.provider), onSelect: actions.setProvider)
                .wAnchor(a.provider)
            modelRow(r.model, label: l.defaultModel, placeholder: l.ollamaModelPlaceholder, highlighted: on(a.model), set: actions.setModel)
                .wAnchor(a.model)
            ForEach(r.unavailableNotes, id: \.self) { note in
                WSettingsRowFrame(label: "", detail: nil, controlSpeaksLabel: false, errorText: note) { EmptyView() }
            }
            if let note = r.providerNote { wNote(note) }
            WSettingsNumberFieldRow(
                label: l.userCap, value: WCapRule.value(cents: r.userCapCents), rule: WCapRule.rule, placeholder: l.defaultWord,
                highlighted: on(a.dailyCap), onCommit: { actions.setUserCap($0) })
                .wAnchor(a.dailyCap)
            WSettingsNumberFieldRow(
                label: l.globalCap, value: WCapRule.value(cents: r.globalCapCents), rule: WCapRule.rule, placeholder: l.defaultWord,
                onCommit: { actions.setGlobalCap($0) })
            wNote(l.capNote)
            WSettingsRow(label: l.spendToday, description: r.spendText, buttonTitle: l.refresh, highlighted: on(a.spend), action: actions.refreshSpend)
                .wAnchor(a.spend)
        }
    }

    // MARK: Model usage

    private var usageCard: some View {
        let l = model.labels
        let u = model.usage
        return WSettingsCard(heading: l.usageHeading, description: u.totalsLine) {
            WUsageTable(days: u.days, emptyText: l.noCalls, label: l.usageHeading)
            WSettingsRow(label: l.usageRange) {
                WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(6)) {
                    WButton(u.showsAll ? l.showLast7 : l.showLast30, kind: .secondary, action: actions.toggleUsageRange)
                    WButton(l.refresh, kind: .secondary, action: actions.refreshUsage)
                }
            }
        }
        .wSettingsAnchored(model.anchors.usage, highlighted: highlighted)
    }

    // MARK: Prompts

    private var promptsCard: some View {
        let l = model.labels
        let p = model.prompts
        let surface = p.surfaces.first { $0.id == p.selected }?.title ?? ""
        return WSettingsCard(heading: l.promptsHeading, description: l.promptsNote) {
            WSettingsPickerRow<String>(label: l.promptSurface, options: wOptions(p.surfaces), selection: p.selected, style: .menu, onSelect: actions.selectPrompt)
            WSettingsTextEditorRow(
                label: surface, description: p.help, text: Binding(get: { p.text }, set: actions.setPromptText), minHeight: 120)
            WSettingsRow(
                label: l.resetPromptLabel, buttonTitle: l.resetPrompt, isEnabled: !p.text.isEmpty,
                disabledReason: p.text.isEmpty ? l.promptIsDefault : nil, action: actions.resetPrompt)
        }
        .wSettingsAnchored(model.anchors.prompts, highlighted: highlighted)
    }
}

extension String {
    fileprivate var nilIfEmpty: String? { isEmpty ? nil : self }
}

// MARK: Usage table

/// What every call cost, grouped by day. Each day is a heading; each call is one VoiceOver element that reads its
/// columns in order ("9:41 AM, Ask, Anthropic Sonnet, 120 in, 40 out, $0.02"). On a narrow window a row folds onto two lines.
/// The user's own OpenAI-compatible server (issue 1480): address, optional key, Check, model, context window, the
/// Gmail and Calendar switch, and "Use this server".
struct WCustomServerCard: View {
    static let keyID = "customServer"
    let model: WCustomServerModel
    let labels: WAILabels
    let actions: WAIActions
    let highlighted: String?
    let onRemoveKey: () -> Void
    @State private var contextText = ""
    @State private var contextError: String?

    var body: some View {
        let l = labels
        let s = model
        WSettingsCard(heading: l.customServer, description: l.customServerNote) {
            wNote(l.customServerSends)
            WSettingsTextFieldRow(
                label: l.serverAddress, text: Binding(get: { s.address }, set: actions.setCustomAddress), placeholder: l.serverAddressPlaceholder,
                monospaced: true)
            if s.sendsUnencrypted { wNote(l.serverUnencrypted) }
            WSettingsSecretRow(
                label: l.serverKey, isSaved: s.key.isSaved, placeholder: l.pasteKey, status: s.key.status,
                onSave: { actions.saveKey(Self.keyID, $0) }, onRemove: onRemoveKey)
            WSettingsRow(
                label: l.checkServer, description: s.checkLine, buttonTitle: s.isChecking ? l.checking : l.check,
                isEnabled: !s.isChecking && !s.address.trimmingCharacters(in: .whitespaces).isEmpty, action: actions.checkCustomServer)
            if let problem = s.checkProblem {
                WSettingsRowFrame(label: "", detail: nil, controlSpeaksLabel: false, errorText: problem) { EmptyView() }
            }
            modelRow(s.model)
            WSettingsTextFieldRow(
                label: l.contextWindow, description: l.contextWindowNote, text: Binding(get: { contextText }, set: { contextText = $0; contextError = actions.setCustomContext($0) }),
                placeholder: l.contextWindowPlaceholder, monospaced: true, error: contextError)
            WSettingsRow(label: l.customLanLocal, description: l.customLanLocalNote, isOn: s.lanIsLocal, onChange: actions.setLanServerIsLocal)
            WSettingsRow(label: l.customGoogleData, description: l.customGoogleDataNote, isOn: s.remoteGoogleData, onChange: actions.setRemoteGoogleData)
            if s.isSetUp {
                if s.inUse {
                    wNote(l.usesServerFirst)
                } else {
                    WSettingsRow(label: l.preferredProvider, description: l.serverNotUsedYet, buttonTitle: l.useThisServer, action: actions.useCustomServer)
                }
            }
        }
        .onAppear { contextText = s.contextTokens }
        .onChange(of: s.contextTokens) { _, stored in
            // Another screen or a reset changed it; what is being typed here already matches otherwise.
            if contextError == nil, stored != contextText.trimmingCharacters(in: .whitespaces) { contextText = stored }
        }
    }

    @ViewBuilder
    private func modelRow(_ control: WDefaultModelControl) -> some View {
        switch control {
        case .picker(let options, let selection):
            let all = (selection.isEmpty ? [WSettingsOption(id: "", title: labels.notPicked)] : []) + options.map { WSettingsOption(id: $0, title: $0) }
            WSettingsPickerRow<String>(label: labels.serverModel, options: all, selection: selection, style: .menu, onSelect: actions.setCustomModel)
        case .text(let value):
            WSettingsTextFieldRow(label: labels.serverModel, text: Binding(get: { value }, set: actions.setCustomModel), monospaced: true)
        case .none:
            WSettingsTextFieldRow(label: labels.serverModel, text: Binding(get: { "" }, set: actions.setCustomModel), monospaced: true)
        }
    }
}

struct WUsageTable: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let days: [WUsageDayModel]
    let emptyText: String
    let label: String

    var body: some View {
        VStack(alignment: .leading, spacing: theme.space(8)) {
            if days.isEmpty {
                Text(emptyText).wFont(.secondary).foregroundStyle(theme.textSecondary)
            } else {
                ForEach(days) { day in
                    VStack(alignment: .leading, spacing: theme.space(2)) {
                        Text(day.day).wFont(.bodyStrong).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
                        ForEach(day.rows) { row in rowView(row) }
                    }
                }
            }
        }
        .padding(.horizontal, theme.space(14)).padding(.vertical, theme.space(10))
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(label)
    }

    private func rowView(_ row: WUsageRowModel) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: theme.space(12)) {
                Text(row.time).frame(width: 64 * k, alignment: .leading)
                Text(row.task).frame(width: 120 * k, alignment: .leading)
                Text(row.model).lineLimit(1).frame(minWidth: 160 * k, maxWidth: .infinity, alignment: .leading)
                Text(row.tokens).frame(width: 120 * k, alignment: .trailing)
                Text(row.cost).frame(width: 64 * k, alignment: .trailing)
            }
            VStack(alignment: .leading, spacing: theme.space(1)) {
                HStack {
                    Text([row.time, row.task].filter { !$0.isEmpty }.joined(separator: " \u{00B7} "))
                    Spacer(minLength: theme.space(8))
                    Text(row.cost)
                }
                Text([row.model, row.tokens].filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")).fixedSize(horizontal: false, vertical: true)
            }
        }
        .wFont(.secondary)
        .foregroundStyle(theme.textSecondary)
        .padding(.vertical, theme.space(2))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(row.spoken)
    }
}
