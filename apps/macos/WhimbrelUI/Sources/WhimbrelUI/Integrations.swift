import SwiftUI

// The Integrations section (P2 item 7): every integration with its state (Connected, Connect, Coming soon), a search field and
// filter chips. Home draws nothing of its own logic: the app builds the model from the connectors it has, and Connect and Manage run
// the app's own sign-in and settings. Every word comes from the app in the model.

public enum WIntegrationState: Equatable, Sendable {
    /// Connected; `detail` says to what ("you@example.com", "2 accounts").
    case connected(detail: String?)
    /// A switch that is on (the MCP server, the Obsidian export): nothing is signed in, so it is not called Connected.
    case on
    /// Connected but needs the person ("Sign in again").
    case needsAttention(String)
    /// Signing in now.
    case connecting
    /// Can be connected here.
    case available
    /// Not built yet.
    case comingSoon
    /// Exists, but not on this device ("On Mac only").
    case unavailable(String)
}

public struct WIntegration: Identifiable, Equatable, Sendable {
    public let id: String
    public var name: String
    /// What it brings to Whimbrel, in one line.
    public var detail: String
    public var glyph: String
    public var state: WIntegrationState
    /// "Connect" for a sign-in, "Set up" for something set in Settings.
    public var connectTitle: String
    /// A line under the button: what the sign-in will ask for, or why the last one failed. Never hidden when there is one.
    public var note: String?

    public init(id: String, name: String, detail: String, glyph: String, state: WIntegrationState, connectTitle: String, note: String? = nil) {
        self.id = id
        self.name = name
        self.detail = detail
        self.glyph = glyph
        self.state = state
        self.connectTitle = connectTitle
        self.note = note
    }

    var isConnected: Bool {
        switch state {
        case .connected, .needsAttention, .on: return true
        default: return false
        }
    }
}

public enum WIntegrationFilter: String, CaseIterable, Sendable { case all, connected, available, comingSoon }

public struct WIntegrationsLabels: Equatable, Sendable {
    public var title: String
    public var intro: String
    public var search: String
    public var all: String
    public var connected: String
    public var available: String
    public var comingSoon: String
    public var manage: String
    public var connecting: String
    public var noMatches: String
    /// The chip of a switch that is on ("On").
    public var on: String

    public init(title: String, intro: String, search: String, all: String, connected: String, available: String, comingSoon: String,
                manage: String, connecting: String, noMatches: String, on: String) {
        self.on = on
        self.title = title
        self.intro = intro
        self.search = search
        self.all = all
        self.connected = connected
        self.available = available
        self.comingSoon = comingSoon
        self.manage = manage
        self.connecting = connecting
        self.noMatches = noMatches
    }

    func title(_ filter: WIntegrationFilter) -> String {
        switch filter {
        case .all: return all
        case .connected: return connected
        case .available: return available
        case .comingSoon: return comingSoon
        }
    }
}

public struct WIntegrationsModel: Equatable, Sendable {
    public var labels: WIntegrationsLabels
    public var integrations: [WIntegration]

    public init(labels: WIntegrationsLabels, integrations: [WIntegration]) {
        self.labels = labels
        self.integrations = integrations
    }

    /// The integrations a filter and a search show, in the model's order. Search reads the name and the line under it.
    public func shown(filter: WIntegrationFilter, query: String) -> [WIntegration] {
        let words = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return integrations.filter { item in
            let kept: Bool
            switch filter {
            case .all: kept = true
            case .connected: kept = item.isConnected
            case .available: kept = item.state == .available || item.state == .connecting
            case .comingSoon: kept = item.state == .comingSoon
            }
            guard kept else { return false }
            guard !words.isEmpty else { return true }
            return item.name.range(of: words, options: [.caseInsensitive, .diacriticInsensitive]) != nil
                || item.detail.range(of: words, options: [.caseInsensitive, .diacriticInsensitive]) != nil
        }
    }
}

public struct WIntegrationsActions {
    public var connect: (String) -> Void
    public var manage: (String) -> Void

    public init(connect: @escaping (String) -> Void = { _ in }, manage: @escaping (String) -> Void = { _ in }) {
        self.connect = connect
        self.manage = manage
    }
}

public struct WIntegrationsView: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let model: WIntegrationsModel
    let actions: WIntegrationsActions
    @State private var query = ""
    @State private var filter: WIntegrationFilter = .all

    public init(model: WIntegrationsModel, actions: WIntegrationsActions) {
        self.model = model
        self.actions = actions
    }

    public var body: some View {
        let l = model.labels
        let shown = model.shown(filter: filter, query: query)
        ScrollView {
            VStack(alignment: .leading, spacing: theme.space(16)) {
                Text(l.intro).wFont(.body).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
                WSearchBar(text: $query, placeholder: l.search, shortcutHint: nil)
                WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(8)) {
                    ForEach(WIntegrationFilter.allCases, id: \.self) { f in
                        WFilterChip(l.title(f), showsChevron: false, isSelected: filter == f) { filter = f }
                    }
                }
                .accessibilityElement(children: .contain)
                if shown.isEmpty {
                    Text(l.noMatches).wFont(.body).foregroundStyle(theme.textSecondary)
                } else {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 260 * k), spacing: theme.space(12), alignment: .top)], spacing: theme.space(12)) {
                        ForEach(shown) { item in WIntegrationTile(item: item, labels: l, actions: actions) }
                    }
                }
            }
            .frame(maxWidth: 960 * k, alignment: .leading)
            .padding(.horizontal, theme.space(28))
            .padding(.vertical, theme.space(16))
            .frame(maxWidth: .infinity, alignment: .center)
        }
        .wPageBackground()
    }
}

struct WIntegrationTile: View {
    @Environment(\.wTheme) private var theme
    let item: WIntegration
    let labels: WIntegrationsLabels
    let actions: WIntegrationsActions

    var body: some View {
        VStack(alignment: .leading, spacing: theme.space(10)) {
            HStack(alignment: .center, spacing: theme.space(10)) {
                WGlyph(name: item.glyph, size: 18, weight: .semibold).foregroundStyle(theme.accentPrimary).frame(width: 28, height: 28)
                    .background(Circle().fill(theme.selection.opacity(0.6))).accessibilityHidden(true)
                Text(item.name).wFont(.bodyStrong).foregroundStyle(theme.textPrimary)
                Spacer(minLength: 0)
                chip
            }
            if !item.detail.isEmpty {
                Text(item.detail).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
            action
            if let note = item.note {
                Text(note).wFont(.caption).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(theme.space(14))
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .wCard()
        .accessibilityElement(children: .contain)
        .accessibilityLabel(item.name)
    }

    @ViewBuilder
    private var chip: some View {
        switch item.state {
        case .connected: WStatusChip(labels.connected, tone: .good)
        case .on: WStatusChip(labels.on, tone: .good)
        case .needsAttention(let why): WStatusChip(why, tone: .warning)
        case .connecting: WStatusChip(labels.connecting, tone: .neutral)
        case .comingSoon: WStatusChip(labels.comingSoon, tone: .neutral)
        case .unavailable(let why): WStatusChip(why, tone: .neutral)
        case .available: EmptyView()
        }
    }

    @ViewBuilder
    private var action: some View {
        switch item.state {
        case .on:
            WButton(labels.manage, kind: .quiet) { actions.manage(item.id) }.fixedSize()
        case .connected(let detail):
            HStack(spacing: theme.space(8)) {
                if let detail { Text(detail).wFont(.caption).foregroundStyle(theme.textSecondary).lineLimit(1) }
                Spacer(minLength: 0)
                WButton(labels.manage, kind: .quiet) { actions.manage(item.id) }.fixedSize()
            }
        case .needsAttention:
            WButton(labels.manage, kind: .secondary) { actions.manage(item.id) }.fixedSize()
        case .available:
            WButton(item.connectTitle, glyph: "plus", kind: .primary) { actions.connect(item.id) }.fixedSize()
        case .connecting, .comingSoon, .unavailable:
            EmptyView()
        }
    }
}
