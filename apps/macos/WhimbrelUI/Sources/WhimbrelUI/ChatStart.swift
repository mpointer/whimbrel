import SwiftUI

// The top of the Conversations section, the one chat view (P1 item 4): a greeting, one Ask field, the preset questions, then the
// recent conversations (the app's own list, passed in). Every word comes from the app in the model, already in the person's language.

public struct WChatPreset: Identifiable, Equatable, Sendable {
    public let id: String
    /// The chip's words ("What's quietly slipping?").
    public var title: String
    /// The question it asks.
    public var question: String

    public init(id: String, title: String, question: String) {
        self.id = id
        self.title = title
        self.question = question
    }
}

public struct WChatStartModel: Equatable, Sendable {
    /// "Good morning". No name: the app does not guess one.
    public var greeting: String
    /// The field when Ask can run, the set-up button when it cannot.
    public var ask: WHomeAsk
    /// The Ask button's words.
    public var askTitle: String
    /// "Try asking", above the presets; the presets are not drawn when there are none.
    public var presetsTitle: String
    public var presets: [WChatPreset]
    /// "Recent conversations", above the app's list.
    public var recentsTitle: String

    public init(greeting: String, ask: WHomeAsk, askTitle: String, presetsTitle: String, presets: [WChatPreset], recentsTitle: String) {
        self.greeting = greeting
        self.ask = ask
        self.askTitle = askTitle
        self.presetsTitle = presetsTitle
        self.presets = presets
        self.recentsTitle = recentsTitle
    }
}

public struct WChatStartActions {
    /// A question from the field or a preset; never empty.
    public var ask: (String) -> Void
    public var setUp: () -> Void

    public init(ask: @escaping (String) -> Void = { _ in }, setUp: @escaping () -> Void = {}) {
        self.ask = ask
        self.setUp = setUp
    }
}

public struct WChatStart<Recents: View>: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let model: WChatStartModel
    let actions: WChatStartActions
    let recents: Recents
    @State private var text = ""
    @FocusState private var focused: Bool

    public init(model: WChatStartModel, actions: WChatStartActions, @ViewBuilder recents: () -> Recents) {
        self.model = model
        self.actions = actions
        self.recents = recents()
    }

    private func send() {
        let question = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !question.isEmpty else { return }
        actions.ask(question)
        text = ""
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: theme.space(20)) {
            Text(model.greeting).wFont(.title).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
            field
            if !model.presets.isEmpty, case .available = model.ask {
                VStack(alignment: .leading, spacing: theme.space(8)) {
                    WSectionLabel(model.presetsTitle)
                    WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(8)) {
                        ForEach(model.presets) { preset in
                            WButton(preset.title, glyph: "sparkles", kind: .secondary) { actions.ask(preset.question) }
                        }
                    }
                }
                .accessibilityElement(children: .contain)
                .accessibilityLabel(model.presetsTitle)
            }
            VStack(alignment: .leading, spacing: theme.space(8)) {
                WSectionLabel(model.recentsTitle)
                recents
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear { if case .available = model.ask { focused = true } }
    }

    @ViewBuilder
    private var field: some View {
        switch model.ask {
        case .available(let placeholder):
            HStack(spacing: theme.space(8)) {
                WGlyph(name: "sparkles", size: 14, weight: .semibold).foregroundStyle(theme.accentPrimary).accessibilityHidden(true)
                TextField(placeholder, text: $text)
                    .textFieldStyle(.plain)
                    .wFont(.body)
                    .foregroundStyle(theme.textPrimary)
                    .accessibilityLabel(placeholder)
                    .focused($focused)
                    .onSubmit(send)
                WButton(model.askTitle, glyph: "arrow.up", kind: .primary, action: send).fixedSize()
                    .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(.horizontal, theme.space(12))
            .frame(minHeight: 44 * k)
            .background(theme.backgroundCard)
            .overlay(RoundedRectangle(cornerRadius: theme.shape.controlRadius, style: .continuous).strokeBorder(theme.controlBorder, lineWidth: max(1, theme.borderWidth)))
            .clipShape(RoundedRectangle(cornerRadius: theme.shape.controlRadius, style: .continuous))
        case .needsSetup(let title):
            WButton(title, glyph: "sparkles", kind: .secondary, action: actions.setUp).fixedSize()
        }
    }
}
