import SwiftUI

// The app shell: the sidebar with the capture state in its foot, the recording bar at the top of the
// content on every section, and a slot for banners. The sections, their order and their badges come
// from the app; selection stays where the app keeps it.

public struct WShellItem: Identifiable, Equatable, Sendable {
    public let id: String
    public var glyph: String
    public var title: String
    public var badge: String?
    /// "\u{2318}1".
    public var shortcut: String?

    public init(id: String, glyph: String, title: String, badge: String? = nil, shortcut: String? = nil) {
        self.id = id
        self.glyph = glyph
        self.title = title
        self.badge = badge
        self.shortcut = shortcut
    }
}

/// The recording state the bar shows. The bar is drawn only while a meeting is recording, paused or processing.
public struct WShellRecording: Equatable, Sendable {
    public var state: WRecordingState
    public var elapsedSeconds: Int?
    /// While the recording is starting: whether Stop works, is replaced by "Saving...", or is off (the default). See `WStopOffer`.
    public var startingStop: WStopOffer
    public init(state: WRecordingState, elapsedSeconds: Int? = nil, startingStop: WStopOffer = .unavailable) {
        self.state = state
        self.elapsedSeconds = elapsedSeconds
        self.startingStop = startingStop
    }
}

/// The pause choices of the capture state menu: the three timed pauses, and Resume now while paused.
public struct WPauseChoices: View {
    @Environment(\.wStrings) private var strings
    let isPaused: Bool
    let onPause: (CapturePauseChoice) -> Void
    let onResume: () -> Void

    public init(isPaused: Bool, onPause: @escaping (CapturePauseChoice) -> Void, onResume: @escaping () -> Void) {
        self.isPaused = isPaused
        self.onPause = onPause
        self.onResume = onResume
    }

    public var body: some View {
        Button { onPause(.fifteenMinutes) } label: { Label(strings.home.pauseFifteenMinutes, systemImage: "pause") }
        Button { onPause(.oneHour) } label: { Label(strings.home.pauseOneHour, systemImage: "pause") }
        Button { onPause(.untilTomorrow) } label: { Label(strings.home.pauseUntilTomorrow, systemImage: "pause") }
        if isPaused {
            Divider()
            Button(action: onResume) { Label(strings.home.resumeNow, systemImage: "play") }
        }
    }
}

/// A request to set the header field and the chips. The counter makes a repeat of the same values a new request.
public struct WShellPush: Equatable, Sendable {
    public var token: Int
    public var query: String
    public var filter: WHomeFilter
    public init(token: Int, query: String, filter: WHomeFilter) {
        self.token = token
        self.query = query
        self.filter = filter
    }
}

/// The header row: the section's title (and, on Home, the date), then the search bar, then the capture state.
public struct WShellHeader: Equatable, Sendable {
    public var title: String
    public var subtitle: String?
    public var ask: WHomeAsk
    public init(title: String, subtitle: String? = nil, ask: WHomeAsk) {
        self.title = title
        self.subtitle = subtitle
        self.ask = ask
    }
}

/// A screen that draws its own Ask composer at its foot (a meeting's Ask bar, the live meeting's) sets this, so the shell's pinned Ask
/// bar steps aside and the two never stack.
public struct WOwnsAskKey: PreferenceKey {
    public static let defaultValue = false
    public static func reduce(value: inout Bool, nextValue: () -> Bool) { value = value || nextValue() }
}

/// The "Thread" list in the sidebar (Home only): a part of the line to scroll to.
struct WThreadList: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.wStrings) private var strings
    let entries: [WHomeThreadEntry]
    let onSelect: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: theme.space(8)) {
                WGlyph(name: "clock", size: 13).foregroundStyle(theme.textSecondary)
                Text(strings.home.thread).wFont(.bodyStrong).foregroundStyle(theme.textSecondary)
            }
            .padding(.horizontal, theme.space(10))
            .padding(.top, theme.space(14))
            .padding(.bottom, theme.space(6))
            .accessibilityAddTraits(.isHeader)
            ForEach(Array(entries.enumerated()), id: \.element.id) { index, entry in
                Button { onSelect(entry.id) } label: {
                    HStack(spacing: theme.space(10)) {
                        Circle()
                            .fill(index == 0 ? theme.accentPrimary : theme.backgroundPage)
                            .overlay(Circle().strokeBorder(theme.accentPrimary, lineWidth: 2))
                            .frame(width: 9 * k, height: 9 * k)
                            .frame(width: 20 * k)
                            .accessibilityHidden(true)
                        Text(entry.title).wFont(index == 0 ? .bodyStrong : .body).foregroundStyle(theme.textPrimary).lineLimit(1)
                        Spacer(minLength: theme.space(4))
                        Text(entry.detail).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(1)
                    }
                    .padding(.horizontal, theme.space(10))
                    .frame(minHeight: WTokens.Size.target * k)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(strings.joinDetails([entry.title, entry.detail]))
            }
        }
        .accessibilityElement(children: .contain)
    }
}

/// The header row of the content area: title on the left, search in the middle, capture state on the right.
struct WShellHeaderRow<Choices: View>: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let header: WShellHeader
    let askStyle: WAskStyle
    let memory: WMemoryState
    let onWhatIsCaptured: () -> Void
    let onSetUpAsk: () -> Void
    let onSubmit: (String, WHomeFilter) -> Void
    @Binding var query: String
    @Binding var filter: WHomeFilter
    let focus: FocusState<Bool>.Binding
    let choices: Choices
    /// The Command K keycap on the field: off where Command K goes to the pinned Ask bar instead.
    var showsShortcut = true
    @Environment(\.wStrings) private var strings

    var body: some View {
        HStack(alignment: .center, spacing: theme.space(16)) {
            VStack(alignment: .leading, spacing: theme.space(2)) {
                Text(header.title).wFont(.title).foregroundStyle(theme.textPrimary).lineLimit(1).accessibilityAddTraits(.isHeader)
                if let subtitle = header.subtitle {
                    Text(subtitle).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(1)
                }
            }
            .fixedSize(horizontal: true, vertical: false)
            Group {
                switch header.ask {
                case .available(let placeholder):
                    // The section's placeholder when it fits whole; in a narrow window, a short one, never a cut-off one.
                    ViewThatFits(in: .horizontal) {
                        field(placeholder)
                            .modifier(WFitsWhole(placeholder: placeholder, showsKeycap: showsShortcut))
                        field(strings.find.askPlaceholderShort)
                            .modifier(WFitsWhole(placeholder: strings.find.askPlaceholderShort, showsKeycap: showsShortcut))
                        field(strings.find.askPlaceholderShort)
                    }
                case .needsSetup(let title):
                    WAction(title, glyph: "sparkles", kind: .secondary, action: onSetUpAsk)
                }
            }
            .frame(maxWidth: 520 * k)
            .layoutPriority(1)
            Spacer(minLength: 0)
            WCaptureState(state: memory, onWhatIsCaptured: onWhatIsCaptured) { choices }
        }
    }

    @ViewBuilder private func field(_ placeholder: String) -> some View {
        if askStyle == .prompt {
            WPromptField(text: $query, placeholder: placeholder, focus: focus, showsKeycap: showsShortcut, onSubmit: submit)
        } else {
            WSearchBar(text: $query, placeholder: placeholder, shortcutHint: showsShortcut ? "\u{2318}K" : nil, focus: focus, onSubmit: submit)
        }
    }

    private func submit() {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !filter.isEmpty else { return }
        onSubmit(trimmed, filter)
    }
}

/// Gives a header field the ideal width its placeholder needs to show whole (the glyph, the text, the keycap and the
/// padding, laid out as the field lays them out), so `ViewThatFits` only picks it where the placeholder is not cut off.
private struct WFitsWhole: ViewModifier {
    @Environment(\.wTheme) private var theme
    let placeholder: String
    let showsKeycap: Bool

    func body(content: Content) -> some View {
        ZStack(alignment: .leading) {
            HStack(spacing: theme.space(8)) {
                WGlyph(name: "magnifyingglass", size: 13)
                Text(placeholder).wFont(.body).lineLimit(1).fixedSize()
                if showsKeycap { WKeycap(text: "\u{2318}K") }
            }
            .padding(.horizontal, theme.space(12))
            .hidden()
            .accessibilityHidden(true)
            content
        }
    }
}

extension WShell {
    /// Adds "Show in-meeting window" to the recording bar. Nil leaves the bar as it is.
    public func showsMeetingWindow(_ action: (() -> Void)?) -> WShell {
        var shell = self
        shell.onShowMeetingWindow = action
        return shell
    }
}

public struct WShell<Choices: View, Footer: View, Banner: View, Content: View>: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.wStrings) private var strings
    @State private var ownQuery = ""
    @State private var ownFilter = WHomeFilter()
    @FocusState private var fieldFocused: Bool
    /// "Show in-meeting window" on the recording bar. Nil draws no button.
    var onShowMeetingWindow: (() -> Void)?
    let items: [WShellItem]
    let selection: String
    let onSelect: (String) -> Void
    let header: WShellHeader
    let elements: WHomeElements
    let people: [String]
    let appChoices: [WHomeAppChoice]
    let showsFilters: Bool
    let onSubmit: (String, WHomeFilter) -> Void
    let onSetUpAsk: () -> Void
    let thread: [WHomeThreadEntry]
    let onThread: (String) -> Void
    let memory: WMemoryState
    let onWhatIsCaptured: () -> Void
    let recording: WShellRecording?
    let level: Float?
    let onPause: (() -> Void)?
    let onResume: (() -> Void)?
    let onStop: (() -> Void)?
    let choices: Choices
    let footer: Footer
    let banner: Banner
    let content: Content
    /// Told on each change of the field and of the chips (Library's Find page keeps a copy, without redrawing the shell on a keystroke).
    let onQueryChange: ((String) -> Void)?
    let onFilterChange: ((WHomeFilter) -> Void)?
    /// A new `token` sets the field and the chips to these (the page starting a search of its own).
    let push: WShellPush?
    /// A change moves the keyboard focus to the field (the app's Search Library command).
    let focusRequest: Int
    /// At the right of the filter chips ("3 results").
    let filterTrailing: String?
    /// The one Ask: a bar pinned at the foot of the section, drawn on every main screen that has no composer of its own. A question
    /// goes to `onPinnedAsk` (never empty). Nil draws none. Command K puts the keyboard in it; without it, in the header field.
    let pinnedAsk: WHomeAsk?
    let onPinnedAsk: (String) -> Void
    /// Counts up each time the bar takes the keyboard (Command K).
    @State private var askFocus = 0
    /// A screen that draws its own pinned composer (a meeting's Ask, the live meeting's) says so through `WOwnsAskKey`.
    @State private var screenOwnsAsk = false

    public init(
        items: [WShellItem], selection: String, onSelect: @escaping (String) -> Void,
        header: WShellHeader, elements: WHomeElements = WHomeElements(),
        people: [String] = [], appChoices: [WHomeAppChoice] = [], showsFilters: Bool = false,
        onSubmit: @escaping (String, WHomeFilter) -> Void, onSetUpAsk: @escaping () -> Void = {},
        thread: [WHomeThreadEntry] = [], onThread: @escaping (String) -> Void = { _ in },
        memory: WMemoryState, onWhatIsCaptured: @escaping () -> Void,
        recording: WShellRecording? = nil, level: Float? = nil, onPause: (() -> Void)? = nil, onResume: (() -> Void)? = nil, onStop: (() -> Void)? = nil,
        @ViewBuilder pauseChoices: () -> Choices, @ViewBuilder footer: () -> Footer,
        @ViewBuilder banner: () -> Banner, @ViewBuilder content: () -> Content,
        initialQuery: String = "", initialFilter: WHomeFilter = WHomeFilter(),
        onQueryChange: ((String) -> Void)? = nil, onFilterChange: ((WHomeFilter) -> Void)? = nil, push: WShellPush? = nil,
        focusRequest: Int = 0, filterTrailing: String? = nil,
        pinnedAsk: WHomeAsk? = nil, onPinnedAsk: @escaping (String) -> Void = { _ in }
    ) {
        self.pinnedAsk = pinnedAsk
        self.onPinnedAsk = onPinnedAsk
        self._ownQuery = State(initialValue: initialQuery)
        self._ownFilter = State(initialValue: initialFilter)
        self.onQueryChange = onQueryChange
        self.onFilterChange = onFilterChange
        self.push = push
        self.focusRequest = focusRequest
        self.filterTrailing = filterTrailing
        self.items = items
        self.selection = selection
        self.onSelect = onSelect
        self.header = header
        self.elements = elements
        self.people = people
        self.appChoices = appChoices
        self.showsFilters = showsFilters
        self.onSubmit = onSubmit
        self.onSetUpAsk = onSetUpAsk
        self.thread = thread
        self.onThread = onThread
        self.memory = memory
        self.onWhatIsCaptured = onWhatIsCaptured
        self.recording = recording
        self.level = level
        self.onPause = onPause
        self.onResume = onResume
        self.onStop = onStop
        self.choices = pauseChoices()
        self.footer = footer()
        self.banner = banner()
        self.content = content()
    }

    private var query: Binding<String> { $ownQuery }
    private var filter: Binding<WHomeFilter> { $ownFilter }

    private var searchAvailable: Bool {
        if case .available = header.ask { return true } else { return false }
    }

    /// The bar shows unless the screen draws its own composer; Command K then goes to the header field.
    private var showsAskBar: Bool { pinnedAsk != nil && !screenOwnsAsk }

    public var body: some View {
        HStack(spacing: 0) {
            WSidebar {
                VStack(alignment: .leading, spacing: theme.space(2)) {
                    VStack(alignment: .leading, spacing: theme.space(2)) {
                        ForEach(items) { item in
                            WSidebarItem(icon: item.glyph, label: item.title, badge: item.badge, shortcut: item.shortcut, isSelected: item.id == selection) { onSelect(item.id) }
                        }
                    }
                    .accessibilityElement(children: .contain)
                    .accessibilityLabel(strings.home.sections)
                    if !thread.isEmpty { WThreadList(entries: thread, onSelect: onThread) }
                }
            } footer: {
                footer
            }
            .padding(theme.space(8))
            VStack(spacing: 0) {
                banner
                if let recording {
                    WRecordingIndicator(
                        state: recording.state, elapsedSeconds: recording.elapsedSeconds, size: .bar, level: level,
                        onPause: onPause, onResume: onResume, onStop: onStop, startingStop: recording.startingStop
                    )
                    .padding(.horizontal, theme.space(20))
                    .padding(.top, theme.space(12))
                    if let onShowMeetingWindow {
                        HStack {
                            Spacer(minLength: 0)
                            WAction(strings.live.showInMeetingWindow, glyph: "macwindow.on.rectangle", kind: .quiet, action: onShowMeetingWindow)
                        }
                        .padding(.horizontal, theme.space(20))
                    }
                }
                VStack(alignment: .leading, spacing: theme.space(12)) {
                    WShellHeaderRow(
                        header: header, askStyle: elements.ask, memory: memory, onWhatIsCaptured: onWhatIsCaptured,
                        onSetUpAsk: onSetUpAsk, onSubmit: onSubmit, query: query, filter: filter, focus: $fieldFocused, choices: choices,
                        showsShortcut: !showsAskBar)
                    if showsFilters && searchAvailable { WHomeFilterChips(people: people, apps: appChoices, filter: filter, trailing: filterTrailing) }
                }
                .padding(.horizontal, theme.space(20))
                .padding(.vertical, theme.space(12))
                .environment(\.wActionStyle, elements.actions)
                content
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                    .onPreferenceChange(WOwnsAskKey.self) { screenOwnsAsk = $0 }
                if let pinnedAsk, !screenOwnsAsk {
                    WHomeAskBar(ask: pinnedAsk, focusRequest: askFocus, onAsk: onPinnedAsk, onSetUp: onSetUpAsk)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .wPageBackground()
        }
        .background(theme.backgroundPage)
        .background {
            // Command K puts the keyboard in the Ask bar, as the keycap on it says; where no bar is drawn, in the header field.
            Button("") {
                if showsAskBar { askFocus += 1 } else if searchAvailable { fieldFocused = true }
            }
                .keyboardShortcut("k", modifiers: .command)
                .opacity(0).frame(width: 0, height: 0).accessibilityHidden(true)
        }
        .onChange(of: focusRequest) { _, _ in if searchAvailable { fieldFocused = true } }
        .onChange(of: ownQuery) { _, new in onQueryChange?(new) }
        .onChange(of: ownFilter) { _, new in onFilterChange?(new) }
        .onChange(of: push) { _, new in
            guard let new else { return }
            ownQuery = new.query
            ownFilter = new.filter
        }
    }
}
