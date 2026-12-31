import AppKit
import SwiftUI

// The Clients tab of Home, from a `WClientThreadsModel` and `WClientThreadsActions`, and the bar with the two tabs that sits
// above both tabs. Every word comes from the model. Colors come from `statusInk` (StatusColors.swift), never alone: a shape
// and a word go with each.

// MARK: The top bar

/// The two tabs and Home's buttons. Drawn above the Clients tab and above Today.
public struct WHomeTopBar: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let model: WHomeTopBarModel
    let actions: WClientThreadsActions

    public init(model: WHomeTopBarModel, actions: WClientThreadsActions) {
        self.model = model
        self.actions = actions
    }

    public var body: some View {
        HStack(spacing: theme.space(10)) {
            HStack(spacing: theme.space(4)) {
                tab(.clients, model.clientsTitle)
                tab(.today, model.todayTitle)
            }
            .padding(theme.space(4))
            .background(RoundedRectangle(cornerRadius: theme.shape.controlRadius + 3, style: .continuous).fill(theme.selection))
            .accessibilityElement(children: .contain)
            Spacer(minLength: theme.space(8))
            if let newNote = model.newNoteTitle { WAction(newNote, glyph: "square.and.pencil", kind: .secondary, action: actions.newNote) }
            WAction(model.startRecordingTitle, glyph: "record.circle", kind: .secondary, action: actions.startRecording)
            WAction(model.askWindowTitle, glyph: "macwindow", kind: .secondary, action: actions.askAboutWindow)
        }
        .frame(maxWidth: WClientThreadsView.contentWidth * k, alignment: .leading)
        .padding(.horizontal, theme.space(28))
        .padding(.top, theme.space(4))
        .padding(.bottom, theme.space(8))
        .frame(maxWidth: .infinity, alignment: .center)
        .wPageBackground()
    }

    private func tab(_ tab: WHomeTab, _ title: String) -> some View {
        let isOn = model.selection == tab
        let shape = RoundedRectangle(cornerRadius: theme.shape.controlRadius, style: .continuous)
        return Button { actions.selectTab(tab) } label: {
            Text(title)
                .wFont(.bodyStrong)
                .foregroundStyle(isOn ? theme.textPrimary : theme.textSecondary)
                .lineLimit(1)
                .padding(.horizontal, theme.space(16))
                .frame(minHeight: WTokens.Size.target * k)
                .background(shape.fill(isOn ? theme.backgroundCard : Color.clear))
                .overlay { if isOn && theme.isHighContrast { shape.strokeBorder(theme.textPrimary, lineWidth: theme.shape.highContrastBorderWidth) } }
                .contentShape(shape)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityAddTraits(isOn ? [.isSelected] : [])
    }
}

// MARK: The tab

public struct WClientThreadsView: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.wStrings) private var strings
    @Environment(\.wScrollsContent) private var scrolls
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let model: WClientThreadsModel
    let actions: WClientThreadsActions
    @State private var showAll = false

    /// The widest the tab's column grows, in points before the text scale. Wider than Today's: a lane needs the room.
    static let contentWidth: CGFloat = 1040

    public init(model: WClientThreadsModel, actions: WClientThreadsActions) {
        self.model = model
        self.actions = actions
    }

    public var body: some View {
        GeometryReader { geo in
            let narrow = geo.size.width < WThreadLane.narrowBelow * k
            Group {
                if scrolls { ScrollView { column(narrow: narrow) } } else { column(narrow: narrow) }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .wPageBackground()
    }

    private func column(narrow: Bool) -> some View {
        VStack(alignment: .leading, spacing: theme.space(16)) {
            if model.load == .loading { WProgressLine(label: strings.loading) }
            if let next = model.next { WThreadsNextLine(next: next, actions: actions) }
            if let chip = model.filterChip { WThreadFilterChip(title: chip, clear: actions.clearFilter) }
            if case .failed(let title, let help) = model.load {
                WErrorState(title: title, help: help, onRetry: actions.retry)
            } else if let first = model.firstUse {
                WThreadsFirstUseView(first: first, actions: actions)
                if !model.recentNotes.isEmpty { recentNotes }
            } else {
                heading
                if !model.closed.contains(WClientThreadsModel.threadsSection) {
                    list(narrow: narrow)
                    WThreadKey(entries: model.key)
                }
                if !model.recentNotes.isEmpty { recentNotes }
            }
        }
        .frame(maxWidth: Self.contentWidth * k, alignment: .leading)
        .padding(.horizontal, theme.space(28))
        .padding(.vertical, theme.space(8))
        .padding(.bottom, theme.space(24))
        .frame(maxWidth: .infinity, alignment: .center)
    }

    /// The notes edited last, under the threads. Each row opens its note.
    private var recentNotes: some View {
        VStack(alignment: .leading, spacing: 0) {
            let closed = model.closed.contains(WClientThreadsModel.notesSection)
            WCollapsingHeader(
                spoken: model.recentNotesTitle, isClosed: closed, count: model.recentNotesCount,
                toggle: { actions.toggleSection(WClientThreadsModel.notesSection) }
            ) {
                Text(model.recentNotesTitle).wFont(.subtitle).foregroundStyle(theme.textPrimary)
            }
            .padding(.top, theme.space(8))
            .padding(.bottom, theme.space(8))
            ForEach(closed ? [] : model.recentNotes) { note in
                Rectangle().fill(theme.border).frame(height: max(1, theme.borderWidth)).accessibilityHidden(true)
                Button { actions.openNote(note.id) } label: {
                    HStack(alignment: .firstTextBaseline, spacing: theme.space(10)) {
                        Text(note.title).wFont(.body).foregroundStyle(theme.textPrimary).lineLimit(1)
                        Spacer(minLength: theme.space(8))
                        Text(note.dayText).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(1)
                    }
                    .frame(minHeight: WTokens.Size.target * k)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .combine)
            }
        }
    }

    private var heading: some View {
        // The count and what is overdue show beside the heading whether the section is open or closed.
        let closed = model.closed.contains(WClientThreadsModel.threadsSection)
        return WCollapsingHeader(
            spoken: strings.joinDetails([model.heading] + [model.openCount, model.overdueCount].compactMap { $0 }), isClosed: closed,
            toggle: { actions.toggleSection(WClientThreadsModel.threadsSection) }
        ) {
            HStack(alignment: .firstTextBaseline, spacing: theme.space(10)) {
                Text(model.heading).wFont(.subtitle).foregroundStyle(theme.textPrimary)
                if let open = model.openCount { Text(open).wFont(.secondary).foregroundStyle(theme.textSecondary) }
                if let overdue = model.overdueCount { Text(overdue).wFont(.bodyStrong).foregroundStyle(theme.statusColor(.danger)) }
            }
        }
    }

    private func list(narrow: Bool) -> some View {
        VStack(spacing: 0) {
            WThreadHeadRow(model: model, narrow: narrow)
            ForEach(model.shownRows(showAll: showAll)) { row in
                Rectangle().fill(theme.border).frame(height: max(1, theme.borderWidth)).accessibilityHidden(true)
                WThreadRowView(row: row, narrow: narrow, isOpen: model.detail?.id == row.id, actions: actions)
                if let detail = model.detail, detail.id == row.id {
                    WThreadDetailView(detail: detail, narrow: narrow, actions: actions)
                        .transition(.opacity)
                }
            }
            if model.hasMoreRows {
                Rectangle().fill(theme.border).frame(height: max(1, theme.borderWidth)).accessibilityHidden(true)
                HStack {
                    WAction(showAll ? model.showLessTitle : model.showAllTitle, kind: .quiet) { showAll.toggle() }
                        .accessibilityValue(showAll ? strings.home.expanded : strings.home.collapsed)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, theme.space(8))
                .padding(.vertical, theme.space(4))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .wCard()
        // The row opens in place. Reduce Motion removes the opening animation.
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: model.detail?.id)
        .accessibilityElement(children: .contain)
    }
}

/// The widths of the name and status columns, in points before the text scale.
enum WThreadColumns {
    /// Holds the arrow, then the name.
    static let name: CGFloat = 170
    static let arrow: CGFloat = 14
    static let arrowGap: CGFloat = 6
    static let status: CGFloat = 190
    static let rowHeight: CGFloat = 56
    static let headHeight: CGFloat = 34
    /// The side of a mark's click area: never under 24 by 24.
    static let markTarget: CGFloat = 28
}

/// "Name", then "Last week", "Today" and "Next week" over the lane, then "Status".
struct WThreadHeadRow: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.layoutDirection) private var direction
    let model: WClientThreadsModel
    let narrow: Bool

    var body: some View {
        HStack(spacing: theme.space(14)) {
            Text(model.columnName)
                // Over the names, past the arrows.
                .padding(.leading, (WThreadColumns.arrow + WThreadColumns.arrowGap) * k)
                .frame(width: WThreadColumns.name * k, alignment: .leading)
            GeometryReader { geo in
                let rtl = direction == .rightToLeft
                ZStack {
                    if !narrow {
                        Text(model.columnLastWeek).lineLimit(1).fixedSize()
                            .position(x: WThreadLane.x(dayOffset: -5, width: geo.size.width, rightToLeft: rtl), y: geo.size.height / 2)
                        Text(model.columnNextWeek).lineLimit(1).fixedSize()
                            .position(x: WThreadLane.x(dayOffset: 5, width: geo.size.width, rightToLeft: rtl), y: geo.size.height / 2)
                    }
                    Text(model.columnToday).wFont(.bodyStrong).foregroundStyle(theme.textPrimary).lineLimit(1).fixedSize()
                        .position(x: geo.size.width / 2, y: geo.size.height / 2)
                }
            }
            Text(model.columnStatus).frame(width: WThreadColumns.status * k, alignment: .leading)
        }
        .wFont(.secondary)
        .foregroundStyle(theme.textSecondary)
        .lineLimit(1)
        .padding(.horizontal, theme.space(16))
        .frame(height: WThreadColumns.headHeight * k)
        // The row sentences name each part; the column heads are for the eye.
        .accessibilityHidden(true)
    }
}

/// One client: an arrow, the name, the lane and the status words. A click anywhere but on a mark opens the row in place, and a
/// double-click goes to the full page. Tab reaches the row; Left and Right move between its marks, Return
/// opens the chosen one and Escape lets go of it.
struct WThreadRowView: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.layoutDirection) private var direction
    @Environment(\.wStrings) private var strings
    let row: WThreadRow
    let narrow: Bool
    /// Whether the row is open below itself.
    var isOpen = false
    let actions: WClientThreadsActions
    @FocusState private var focused: Bool
    @State private var hovering = false
    /// The mark the arrow keys are on, as an index into `marks`.
    @State private var selected: Int?

    private var marks: [WThreadMark] { narrow ? row.narrowMarks : row.marks }
    private var rightToLeft: Bool { direction == .rightToLeft }

    var body: some View {
        HStack(spacing: theme.space(14)) {
            HStack(spacing: WThreadColumns.arrowGap * k) {
                WGlyph(name: isOpen ? "chevron.down" : "chevron.right", size: 11, weight: .semibold)
                    .foregroundStyle(theme.textSecondary)
                    .frame(width: WThreadColumns.arrow * k)
                VStack(alignment: .leading, spacing: 0) {
                    Text(row.name).wFont(.bodyStrong).foregroundStyle(theme.textPrimary).lineLimit(1)
                    if let kind = row.kindLabel { Text(kind).wFont(.caption).foregroundStyle(theme.textSecondary).lineLimit(1) }
                    if let badge = row.badge { Text(badge).wFont(.caption).foregroundStyle(theme.textSecondary).lineLimit(1) }
                }
            }
            .frame(width: WThreadColumns.name * k, alignment: .leading)
            .frame(minHeight: WTokens.Size.target * k)
            .opacity(row.status == .quiet ? 0.62 : 1)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel([row.spoken, row.badge].compactMap { $0 }.joined(separator: " "))
            .accessibilityValue(isOpen ? strings.home.expanded : strings.home.collapsed)
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { actions.toggleOpen(row.id) }
            .accessibilityAction(named: row.pinTitle) { actions.togglePin(row.id) }
            lane
            HStack(spacing: theme.space(6)) {
                WThreadStatusShape(status: row.status).frame(width: 10 * k, height: 10 * k)
                Text(row.statusText).wFont(.bodyStrong).lineLimit(1)
            }
            .foregroundStyle(theme.threadInk(row.status))
            .frame(width: WThreadColumns.status * k, alignment: .leading)
            // Already in the row's sentence.
            .accessibilityHidden(true)
        }
        .padding(.horizontal, theme.space(16))
        .frame(height: WThreadColumns.rowHeight * k)
        .background(hovering ? theme.selection.opacity(0.5) : Color.clear)
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        // A mark is a button inside the row, so its click stays its own.
        .onTapGesture { click() }
        .focusable()
        .focused($focused)
        .focusEffectDisabled()
        .overlay {
            if focused {
                RoundedRectangle(cornerRadius: theme.shape.controlRadius, style: .continuous)
                    .strokeBorder(theme.focus, lineWidth: 2).padding(2).accessibilityHidden(true)
            }
        }
        .onKeyPress(.rightArrow) { move(rightArrow: true) }
        .onKeyPress(.leftArrow) { move(rightArrow: false) }
        .onKeyPress(.return) {
            // With no mark chosen, Return opens the row in place (or closes it).
            guard let selected else {
                actions.toggleOpen(row.id)
                return .handled
            }
            guard marks.indices.contains(selected), marks[selected].opens else { return .ignored }
            actions.openMark(row.id, marks[selected].id)
            return .handled
        }
        .onKeyPress(.escape) {
            // Escape lets go of the mark first, then closes the row.
            if selected != nil {
                selected = nil
                return .handled
            }
            guard isOpen else { return .ignored }
            actions.toggleOpen(row.id)
            return .handled
        }
        .onChange(of: focused) { _, now in if !now { selected = nil } }
        .onChange(of: narrow) { _, _ in selected = nil }
        .contextMenu { Button(row.pinTitle) { actions.togglePin(row.id) } }
        .accessibilityElement(children: .contain)
    }

    private func click() {
        // Only a mouse event has a click count.
        let event = NSApp.currentEvent.flatMap { [.leftMouseDown, .leftMouseUp].contains($0.type) ? $0 : nil }
        switch WThreadClick.meaning(count: event?.clickCount ?? 1) {
        case .toggle: actions.toggleOpen(row.id)
        case .page: actions.openPage(row.id)
        case .nothing: break
        }
    }

    private func move(rightArrow: Bool) -> KeyPress.Result {
        let next = WThreadKeys.move(selection: selected, step: WThreadKeys.step(rightArrow: rightArrow, rightToLeft: rightToLeft), count: marks.count)
        guard let next else { return .ignored }
        if next != selected {
            selected = next
            AccessibilityNotification.Announcement(marks[next].spoken).post()
        }
        return .handled
    }

    private var lane: some View {
        GeometryReader { geo in
            let w = geo.size.width, h = geo.size.height
            ZStack {
                // Today's band, then the line the marks sit on.
                Rectangle().fill(theme.accentPrimary.opacity(0.1))
                    .frame(width: w * WThreadLane.todayBand, height: h)
                    .position(x: w / 2, y: h / 2)
                Rectangle().fill(theme.border).frame(width: w, height: 2).position(x: w / 2, y: h / 2)
                ForEach(Array(marks.enumerated()), id: \.element.id) { index, mark in
                    WThreadMarkView(mark: mark, isSelected: selected == index) { actions.openMark(row.id, mark.id) }
                        .position(x: WThreadLane.x(dayOffset: mark.dayOffset, width: w, rightToLeft: rightToLeft), y: h / 2)
                }
            }
            .opacity(row.status == .quiet ? 0.62 : 1)
        }
        .frame(maxWidth: .infinity)
        .accessibilityElement(children: .contain)
    }
}

/// One mark: its shape in its color, the count from two up, and a click area of at least 24 by 24.
struct WThreadMarkView: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let mark: WThreadMark
    let isSelected: Bool
    let open: () -> Void

    var body: some View {
        let side = WThreadColumns.markTarget * k
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        let face = ZStack(alignment: .topTrailing) {
            WThreadMarkShape(kind: mark.kind)
                .frame(width: 18 * k, height: 18 * k)
                .frame(width: side, height: side)
            if mark.count > 1 {
                Text("\(mark.count)").font(.system(size: 9 * k, weight: .bold)).monospacedDigit()
                    .foregroundStyle(theme.textPrimary)
                    .padding(.horizontal, 2)
                    .background(Capsule().fill(theme.backgroundCard))
                    .offset(x: 3 * k, y: -3 * k)
            }
        }
        .foregroundStyle(theme.markInk(mark))
        .background(shape.fill(isSelected ? theme.selection : Color.clear))
        .overlay { if isSelected { shape.strokeBorder(theme.focus, lineWidth: 2) } }
        .contentShape(Rectangle())
        Group {
            if mark.opens {
                Button(action: open) { face }.buttonStyle(.plain)
            } else {
                face.accessibilityElement(children: .ignore)
            }
        }
        // Tab goes from row to row; the arrow keys choose a mark.
        .focusable(false)
        .help(mark.spoken)
        .accessibilityLabel(mark.spoken)
    }
}

/// The shape of each kind of mark, drawn in the current foreground color on a card.
struct WThreadMarkShape: View {
    @Environment(\.wTheme) private var theme
    let kind: WThreadMarkKind

    var body: some View {
        GeometryReader { geo in
            let s = min(geo.size.width, geo.size.height), u = s / 18
            ZStack {
                switch kind {
                case .meeting:
                    Circle().fill(theme.backgroundCard).frame(width: 12 * u, height: 12 * u)
                    Circle().strokeBorder(lineWidth: 2.5 * u).frame(width: 14.5 * u, height: 14.5 * u)
                case .screenWork:
                    RoundedRectangle(cornerRadius: 2 * u, style: .continuous).frame(width: 12 * u, height: 8 * u)
                case .email:
                    RoundedRectangle(cornerRadius: 1.5 * u, style: .continuous).fill(theme.backgroundCard).frame(width: 14 * u, height: 10 * u)
                    RoundedRectangle(cornerRadius: 1.5 * u, style: .continuous).strokeBorder(lineWidth: 1.8 * u).frame(width: 14 * u, height: 10 * u)
                    Path { p in
                        p.move(to: CGPoint(x: 2.6 * u, y: 5 * u))
                        p.addLine(to: CGPoint(x: 9 * u, y: 10 * u))
                        p.addLine(to: CGPoint(x: 15.4 * u, y: 5 * u))
                    }
                    .stroke(style: StrokeStyle(lineWidth: 1.6 * u, lineJoin: .round))
                case .note:
                    let page = Path { p in
                        p.move(to: CGPoint(x: 4 * u, y: 2 * u))
                        p.addLine(to: CGPoint(x: 11 * u, y: 2 * u))
                        p.addLine(to: CGPoint(x: 15 * u, y: 6 * u))
                        p.addLine(to: CGPoint(x: 15 * u, y: 16 * u))
                        p.addLine(to: CGPoint(x: 4 * u, y: 16 * u))
                        p.closeSubpath()
                    }
                    page.fill(theme.backgroundCard)
                    page.stroke(style: StrokeStyle(lineWidth: 2 * u, lineJoin: .round))
                    Path { p in
                        p.move(to: CGPoint(x: 7 * u, y: 9 * u)); p.addLine(to: CGPoint(x: 12 * u, y: 9 * u))
                        p.move(to: CGPoint(x: 7 * u, y: 12 * u)); p.addLine(to: CGPoint(x: 12 * u, y: 12 * u))
                    }
                    .stroke(lineWidth: 1.6 * u)
                case .nextMeeting:
                    Circle().frame(width: 15 * u, height: 15 * u)
                    Circle().fill(theme.backgroundCard).frame(width: 5.2 * u, height: 5.2 * u)
                case .due:
                    Path { p in
                        p.move(to: CGPoint(x: 9 * u, y: 0))
                        p.addLine(to: CGPoint(x: 18 * u, y: 9 * u))
                        p.addLine(to: CGPoint(x: 9 * u, y: 18 * u))
                        p.addLine(to: CGPoint(x: 0, y: 9 * u))
                        p.closeSubpath()
                    }
                    .fill()
                    Path { p in
                        p.move(to: CGPoint(x: 9 * u, y: 4.6 * u)); p.addLine(to: CGPoint(x: 9 * u, y: 9.6 * u))
                        p.move(to: CGPoint(x: 9 * u, y: 12.2 * u)); p.addLine(to: CGPoint(x: 9 * u, y: 13.8 * u))
                    }
                    .stroke(theme.backgroundCard, lineWidth: 2.2 * u)
                }
            }
            .frame(width: s, height: s)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .accessibilityHidden(true)
    }
}

/// The small shape before the status words, one per status, so the status never rests on color.
struct WThreadStatusShape: View {
    let status: WThreadStatus

    var body: some View {
        switch status {
        case .overdue: WGlyph(name: "exclamationmark.triangle.fill", size: 10, weight: .bold).accessibilityHidden(true)
        case .dueSoon: WGlyph(name: "clock.fill", size: 10, weight: .bold).accessibilityHidden(true)
        case .waiting: WGlyph(name: "hourglass", size: 10, weight: .bold).accessibilityHidden(true)
        case .onTrack: WGlyph(name: "checkmark.circle.fill", size: 10, weight: .bold).accessibilityHidden(true)
        case .quiet: WGlyph(name: "moon.fill", size: 10, weight: .bold).accessibilityHidden(true)
        }
    }
}

/// The key under the list: each shape with its name.
struct WThreadKey: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let entries: [WThreadKeyEntry]

    var body: some View {
        WFlowLayout(spacing: theme.space(16), lineSpacing: theme.space(6)) {
            ForEach(entries) { entry in
                HStack(spacing: theme.space(6)) {
                    WThreadMarkShape(kind: entry.kind).frame(width: 14 * k, height: 14 * k).foregroundStyle(theme.accentPrimary)
                    Text(entry.title).wFont(.caption).foregroundStyle(theme.textSecondary).lineLimit(1)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(entry.title)
            }
        }
        .padding(.horizontal, theme.space(2))
    }
}

/// The next meeting, at the top of the tab: what it is, when, with whom, what is owed either way, and its two actions.
struct WThreadsNextLine: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wStrings) private var strings
    let next: WThreadsNext
    let actions: WClientThreadsActions

    var body: some View {
        HStack(alignment: .center, spacing: theme.space(16)) {
            VStack(alignment: .leading, spacing: theme.space(3)) {
                Text(next.title).wFont(.subtitle).foregroundStyle(theme.textPrimary).lineLimit(2)
                let detail = [next.when, next.people].compactMap { $0 }.filter { !$0.isEmpty }
                if !detail.isEmpty {
                    Text(strings.joinDetails(detail)).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(2)
                }
                if next.counts != nil || next.overdue != nil {
                    HStack(spacing: theme.space(8)) {
                        if let counts = next.counts { Text(counts).wFont(.secondary).foregroundStyle(theme.textSecondary) }
                        if let overdue = next.overdue { Text(overdue).wFont(.bodyStrong).foregroundStyle(theme.statusColor(.danger)) }
                    }
                }
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: theme.space(8))
            if let brief = next.briefTitle { WAction(brief, kind: .secondary) { actions.openBrief(next.id) } }
            if let start = next.startTitle { WAction(start, glyph: "play.fill", kind: .primary) { actions.startMeeting(next.id) } }
        }
        .padding(theme.space(14))
        .frame(maxWidth: .infinity, alignment: .leading)
        .wCard()
        .accessibilityElement(children: .contain)
    }
}

// MARK: One client, opened

/// "Only Acme Co. Show everyone": shown on both tabs while "Show only this client" is on. Choosing it clears the filter.
/// The Clients tab before there are named topics.
struct WThreadsFirstUseView: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let first: WThreadsFirstUse
    let actions: WClientThreadsActions

    var body: some View {
        VStack(alignment: .leading, spacing: theme.space(16)) {
            if let nothing = first.nothingSaved {
                Text(nothing).wFont(.body).foregroundStyle(theme.textPrimary)
                WAction(first.startRecordingTitle, glyph: "record.circle", kind: .primary, action: actions.startRecording)
            } else {
                Text(first.intro).wFont(.body).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
                if let error = first.actionError { Text(error).wFont(.secondary).foregroundStyle(theme.statusColor(.danger)) }
                if !first.todayWork.isEmpty {
                    VStack(alignment: .leading, spacing: theme.space(6)) {
                        Text(first.todayTitle).wFont(.subtitle).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
                        ForEach(Array(first.todayWork.enumerated()), id: \.offset) { _, work in
                            Text(work).wFont(.body).foregroundStyle(theme.textSecondary).lineLimit(1)
                        }
                    }
                }
                if !first.suggestions.isEmpty {
                    VStack(alignment: .leading, spacing: 0) {
                        Text(first.suggestedTitle).wFont(.subtitle).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
                            .padding(.bottom, theme.space(6))
                        ForEach(first.suggestions) { suggestion in
                            Rectangle().fill(theme.border).frame(height: max(1, theme.borderWidth)).accessibilityHidden(true)
                            HStack(alignment: .center, spacing: theme.space(10)) {
                                Text(suggestion.name).wFont(.body).foregroundStyle(theme.textPrimary).lineLimit(1)
                                Spacer(minLength: theme.space(8))
                                WAction(first.nameItTitle, kind: .secondary, spokenName: first.nameItTitle + ", " + suggestion.name) { actions.nameSuggestion(suggestion.id) }
                                WAction(first.notThisTitle, kind: .quiet, spokenName: first.notThisTitle + ", " + suggestion.name) { actions.dismissSuggestion(suggestion.id) }
                            }
                            .frame(minHeight: WTokens.Size.target * k)
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

public struct WThreadFilterChip: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let title: String
    let clear: () -> Void

    public init(title: String, clear: @escaping () -> Void) {
        self.title = title
        self.clear = clear
    }

    public var body: some View {
        let shape = Capsule()
        Button(action: clear) {
            HStack(spacing: theme.space(6)) {
                WGlyph(name: "line.3.horizontal.decrease.circle", size: 12, weight: .semibold).accessibilityHidden(true)
                Text(title).wFont(.bodyStrong).lineLimit(1)
                WGlyph(name: "xmark", size: 9, weight: .bold).accessibilityHidden(true)
            }
            .foregroundStyle(theme.textPrimary)
            .padding(.horizontal, theme.space(12))
            .frame(minHeight: WTokens.Size.target * k)
            .background(shape.fill(theme.selection))
            .overlay { if theme.isHighContrast { shape.strokeBorder(theme.textPrimary, lineWidth: theme.shape.highContrastBorderWidth) } }
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
    }
}

/// What a row shows when it is open: what is owed each way, the follow-ups, the next meeting, the last contact, and the
/// ways on: the full page and "Show only this client".
struct WThreadDetailView: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wStrings) private var strings
    let detail: WThreadDetail
    let narrow: Bool
    let actions: WClientThreadsActions

    var body: some View {
        VStack(alignment: .leading, spacing: theme.space(14)) {
            if detail.load == .loading { WProgressLine(label: strings.loading) }
            if case .failed(let title, _) = detail.load {
                Text(title).wFont(.secondary).foregroundStyle(theme.textPrimary)
            } else {
                if let error = detail.actionError {
                    HStack(spacing: theme.space(6)) {
                        WGlyph(name: "exclamationmark.circle", size: 12, weight: .semibold).accessibilityHidden(true)
                        Text(error).wFont(.bodyStrong)
                    }
                    .foregroundStyle(theme.textPrimary)
                    .accessibilityElement(children: .combine)
                }
                // Side by side; one under the other in a narrow window.
                if narrow {
                    VStack(alignment: .leading, spacing: theme.space(14)) { columns }
                } else {
                    HStack(alignment: .top, spacing: theme.space(24)) { columns }
                }
                if !detail.followups.isEmpty { followups }
                foot
            }
        }
        .padding(.horizontal, theme.space(16))
        .padding(.vertical, theme.space(14))
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(theme.selection.opacity(0.35))
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder
    private var columns: some View {
        column(detail.youOweTitle, detail.youOwe)
        column(detail.owedTitle, detail.owedToYou)
    }

    private func column(_ title: String, _ items: [WThreadItem]) -> some View {
        VStack(alignment: .leading, spacing: theme.space(10)) {
            Text(title).wFont(.bodyStrong).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
            if items.isEmpty {
                Text(detail.emptyText).wFont(.secondary).foregroundStyle(theme.textSecondary)
            } else {
                ForEach(items) { WThreadItemView(item: $0, detail: detail, actions: actions) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var followups: some View {
        VStack(alignment: .leading, spacing: theme.space(6)) {
            Text(detail.followupsTitle).wFont(.bodyStrong).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
            ForEach(detail.followups) { followup in
                HStack(alignment: .firstTextBaseline, spacing: theme.space(10)) {
                    Text(followup.text).wFont(.body).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: theme.space(8))
                    WAction(detail.doneTitle, kind: .quiet, spokenName: followup.doneName) { actions.followupDone(followup.id) }
                }
            }
        }
    }

    private var foot: some View {
        VStack(alignment: .leading, spacing: theme.space(8)) {
            if let next = detail.nextMeeting {
                HStack(spacing: theme.space(10)) {
                    Text(strings.joinDetails([next, detail.nextWhen].compactMap { $0 }.filter { !$0.isEmpty }))
                        .wFont(.secondary).foregroundStyle(theme.textPrimary).lineLimit(2)
                    if let brief = detail.briefTitle { WAction(brief, kind: .quiet) { actions.openRowBrief(detail.id) } }
                }
            }
            let facts = [detail.lastContact, detail.toReview].compactMap { $0 }.filter { !$0.isEmpty }
            if !facts.isEmpty {
                Text(strings.joinDetails(facts)).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(2)
            }
            WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(6)) {
                WAction(detail.openPageTitle, kind: .secondary) { actions.openPage(detail.id) }
                WAction(detail.showOnlyTitle, kind: .secondary) { actions.showOnly(detail.id) }
            }
        }
    }
}

/// One owed item: its words, its date, where it came from, and what can be done with it there.
struct WThreadItemView: View {
    @Environment(\.wTheme) private var theme
    let item: WThreadItem
    let detail: WThreadDetail
    let actions: WClientThreadsActions
    @State private var picksDate = false
    @State private var picked = Date()

    var body: some View {
        VStack(alignment: .leading, spacing: theme.space(4)) {
            Text(item.text).wFont(.body).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
            WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(2)) {
                Text(item.dateText).wFont(item.tone == .overdue ? .bodyStrong : .secondary).foregroundStyle(dateInk)
                if let check = item.checkDate { Text(check).wFont(.secondary).foregroundStyle(theme.textSecondary) }
                if item.sourceOpens {
                    Button { actions.openItemSource(item.id) } label: {
                        Text(item.sourceTitle).wFont(.secondary).foregroundStyle(theme.link).lineLimit(1)
                    }
                    .buttonStyle(.plain)
                } else if !item.sourceTitle.isEmpty {
                    Text(item.sourceTitle).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(1)
                }
            }
            WFlowLayout(spacing: theme.space(4), lineSpacing: theme.space(2)) {
                WAction(detail.doneTitle, glyph: "checkmark", kind: .quiet, spokenName: detail.doneTitle + ", " + item.text) { actions.itemDone(item.id) }
                WAction(detail.changeDateTitle, kind: .quiet, spokenName: detail.changeDateTitle + ", " + item.text) {
                    picked = item.due ?? Date()
                    picksDate = true
                }
                .popover(isPresented: $picksDate, arrowEdge: .bottom) { datePicker }
                if item.checkDate != nil {
                    WAction(detail.confirmTitle, kind: .quiet, spokenName: detail.confirmTitle + ", " + item.text) { actions.itemConfirm(item.id) }
                }
                Menu(detail.dismissTitle) {
                    ForEach(detail.reasons) { reason in
                        Button(reason.title) { actions.itemDismiss(item.id, reason.id) }
                    }
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .frame(minHeight: WTokens.Size.target)
                .accessibilityLabel(detail.dismissTitle + ", " + item.text)
            }
        }
        .accessibilityElement(children: .contain)
    }

    private var dateInk: Color {
        switch item.tone {
        case .overdue: return theme.threadInk(.overdue)
        case .dueSoon: return theme.threadInk(.dueSoon)
        default: return theme.textSecondary
        }
    }

    /// Another date for the item, or none.
    private var datePicker: some View {
        VStack(alignment: .leading, spacing: theme.space(10)) {
            DatePicker(detail.changeDateTitle, selection: $picked, displayedComponents: .date)
                .datePickerStyle(.graphical)
                .labelsHidden()
            HStack(spacing: theme.space(8)) {
                Button(detail.noDateTitle) {
                    picksDate = false
                    actions.itemChangeDate(item.id, nil)
                }
                Spacer(minLength: theme.space(8))
                Button(detail.cancelTitle, role: .cancel) { picksDate = false }
                Button(detail.changeDateTitle) {
                    picksDate = false
                    actions.itemChangeDate(item.id, picked)
                }
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(theme.space(14))
    }
}
