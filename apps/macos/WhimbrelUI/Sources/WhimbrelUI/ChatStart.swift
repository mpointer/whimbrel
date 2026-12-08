import SwiftUI

// The top of the Conversations section, the one chat view (P1 item 4): a greeting, the preset questions, then the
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
    /// Whether Ask can run: the presets are drawn only then. (The question field is the shell's pinned Ask bar.)
    public var ask: WHomeAsk
    /// "Try asking", above the presets; the presets are not drawn when there are none.
    public var presetsTitle: String
    public var presets: [WChatPreset]
    /// "Recent conversations", above the app's list.
    public var recentsTitle: String

    public init(greeting: String, ask: WHomeAsk, presetsTitle: String, presets: [WChatPreset], recentsTitle: String) {
        self.greeting = greeting
        self.ask = ask
        self.presetsTitle = presetsTitle
        self.presets = presets
        self.recentsTitle = recentsTitle
    }
}

public struct WChatStartActions {
    /// A preset's question; never empty.
    public var ask: (String) -> Void

    public init(ask: @escaping (String) -> Void = { _ in }) {
        self.ask = ask
    }
}

public struct WChatStart<Recents: View>: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let model: WChatStartModel
    let actions: WChatStartActions
    let recents: Recents

    public init(model: WChatStartModel, actions: WChatStartActions, @ViewBuilder recents: () -> Recents) {
        self.model = model
        self.actions = actions
        self.recents = recents()
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: theme.space(20)) {
            Text(model.greeting).wFont(.title).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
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
    }
}
