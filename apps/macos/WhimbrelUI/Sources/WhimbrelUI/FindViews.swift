import SwiftUI

// Library's Find page and its cards (docs/ui-redesign/screens/ask.md). The page is search only: the order switch and the filter
// lines, then the time line (days as stops). Questions are asked in Conversations. The filter chips and the field are the shell's.

// MARK: Rows of the time line (pure)

/// One row of the time line. Rows are separate so the list can be lazy: a day is one row holding its heading and its cards, so a screen
/// reader meets a group with a heading, and cards in "best matches first" order are rows of their own.
enum WFindRow: Identifiable, Equatable {
    case section(id: String, text: String, help: String?)
    case day(id: String, heading: String, cards: [WFindCard])
    case card(WFindCard)

    var id: String {
        switch self {
        case .section(let id, _, _): return wid("section", id)
        case .day(let id, _, _): return id
        case .card(let card): return wid("card", card.id)
        }
    }

    /// Every card the row draws, in order.
    var cards: [WFindCard] {
        switch self {
        case .section: return []
        case .day(_, _, let cards): return cards
        case .card(let card): return [card]
        }
    }
}

enum WFindTimeline {
    /// The rows of the time line: the results, then the mentions of the person apart. Results come grouped by day in "by day" order
    /// and flat in "best matches first".
    static func rows(model: WFindModel, strings: WFindStrings, today: String, yesterday: String, now: Date = Date(), calendar: Calendar = .current) -> [WFindRow] {
        var rows: [WFindRow] = []
        func days(_ cards: [WFindCard], idPrefix: String) {
            for day in WFindDays.group(cards, today: today, yesterday: yesterday, undated: strings.noLongerOnDevice, unreadable: strings.couldNotReadHeading, now: now, calendar: calendar) {
                rows.append(.day(id: wid(idPrefix, day.id), heading: day.heading, cards: day.cards))
            }
        }
        if !model.results.isEmpty {
            if model.order == .byDay {
                days(model.results, idPrefix: "r")
            } else {
                for card in model.results { rows.append(.card(card)) }
            }
        }
        if !model.mentions.isEmpty, let name = model.mentionsName {
            rows.append(.section(id: "mentions", text: strings.mentionsHeading(name), help: strings.mentionsHelp))
            days(model.mentions, idPrefix: "m")
        }
        return rows
    }
}

// MARK: Card

/// One result. The stored text is cut short and opens on request. Open is drawn only where the card has
/// something to open; a card whose row is gone says so and shows no text.
struct WFindCardView: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.wStrings) private var strings
    let card: WFindCard
    let onOpen: (WFindOpen) -> Void
    /// A word on the card itself ("Hidden" on a hidden episode), drawn in the header beside the kind.
    var tag: String? = nil
    /// A line under the time ("Completed, 3 attendees" on a meeting row).
    var status: String? = nil
    @State private var expanded = false

    private var f: WFindStrings { strings.find }
    private var kindLabel: String { card.kind.findLabel(using: strings) }
    private var lineLimit: Int? { expanded ? nil : 4 }
    /// Long enough that four lines may cut it.
    private var canExpand: Bool { (card.text?.count ?? 0) > 220 }

    private var spokenName: String {
        strings.joinDetails([tag ?? "", kindLabel, card.appName ?? "", card.title, card.time, card.device ?? "", status ?? "", card.isUnreadable ? f.couldNotRead : ""].filter { !$0.isEmpty })
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: theme.shape.cardRadius, style: .continuous)
        VStack(alignment: .leading, spacing: theme.space(6)) {
            HStack(spacing: theme.space(8)) {
                if let dot = card.appDot { Circle().fill(dotColor(dot)).frame(width: 7 * k, height: 7 * k).accessibilityHidden(true) }
                WGlyph(name: card.appGlyph, size: 12).foregroundStyle(theme.textSecondary)
                Text(card.appName ?? kindLabel).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(1)
                Spacer(minLength: theme.space(8))
                // The kind's words show once: in the app's place when the card has no app name of its own, else as the tag.
                if let tag {
                    Text(tag).wFont(.caption).fontWeight(.semibold).foregroundStyle(theme.textSecondary)
                        .padding(.horizontal, theme.space(6)).padding(.vertical, theme.space(1))
                        .overlay(Capsule().strokeBorder(theme.border, lineWidth: theme.isHighContrast ? 1.5 : 0.75))
                }
                if let name = card.appName, name != kindLabel {
                    Text(kindLabel).wFont(.caption).fontWeight(.semibold).foregroundStyle(theme.aiInk)
                        .padding(.horizontal, theme.space(6)).padding(.vertical, theme.space(1))
                        .background(Capsule().fill(theme.aiTint))
                }
            }
            if card.isUnreadable {
                // Not "no longer on this device": nothing says the row is gone, only that it could not be read just now.
                Text(f.couldNotRead).wFont(.body).foregroundStyle(theme.textSecondary).italic()
            } else if card.isGone {
                Text(f.noLongerOnDevice).wFont(.body).foregroundStyle(theme.textSecondary).italic()
            } else {
                Text(card.title).wFont(.bodyStrong).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: theme.space(8)) {
                    Text(card.time).wFont(.secondary).foregroundStyle(theme.textSecondary)
                    if let device = card.device { deviceChip(device) }
                }
                if let status { Text(status).wFont(.caption).foregroundStyle(theme.textSecondary) }
                if let via = card.via { Text(via).wFont(.caption).foregroundStyle(theme.textSecondary) }
                if let text = card.text, !text.isEmpty { excerpt(text) }
                if let open = card.open { openRow(open) }
            }
        }
        .padding(theme.space(12))
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(shape.fill(theme.backgroundCard))
        .overlay(shape.wBorder(theme.border.opacity(theme.isHighContrast ? 1 : 0.7), style: theme.borderStroke.widened(0.75)))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(spokenName)
    }

    private func dotColor(_ kind: WAppKind) -> Color {
        switch kind {
        case .blue: return theme.accentPrimary
        case .green: return theme.success
        case .purple: return theme.aiInk
        case .amber: return theme.warning
        }
    }

    private func deviceChip(_ name: String) -> some View {
        // In high contrast the chip has a border, which needs room of its own: the plain chip's padding leaves it touching the text.
        Text(name).wFont(.caption).foregroundStyle(theme.textSecondary)
            .padding(.horizontal, theme.space(theme.isHighContrast ? 9 : 6)).padding(.vertical, theme.space(theme.isHighContrast ? 3 : 1))
            .background(Capsule().fill(theme.border.opacity(theme.isHighContrast ? 0 : 0.4)))
            .overlay(Capsule().strokeBorder(theme.border, lineWidth: theme.isHighContrast ? 1 : 0))
    }

    private func excerpt(_ text: String) -> some View {
        let shape = RoundedRectangle(cornerRadius: theme.shape.controlRadius, style: .continuous)
        return VStack(alignment: .leading, spacing: theme.space(4)) {
            HStack(alignment: .firstTextBaseline, spacing: theme.space(8)) {
                if let line = card.lineTime { Text(line).wFont(.time).fontWeight(.regular).foregroundStyle(theme.textSecondary) }
                if let speaker = card.speaker { Text(speaker).wFont(.secondary).fontWeight(.semibold).foregroundStyle(theme.textPrimary) }
            }
            Text(text).wFont(.secondary).foregroundStyle(theme.textPrimary.opacity(0.92))
                .lineLimit(lineLimit).fixedSize(horizontal: false, vertical: true)
            if canExpand {
                Button { expanded.toggle() } label: {
                    Text(expanded ? f.showLess : f.showMore).wFont(.secondary).fontWeight(.semibold).foregroundStyle(theme.link)
                        .frame(minHeight: WTokens.Size.target * k * 0.8)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(expanded ? f.showLess : f.showMore)
            }
        }
        .padding(theme.space(10))
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(shape.fill(theme.backgroundPage))
        .overlay(shape.strokeBorder(theme.border.opacity(0.5), lineWidth: theme.isHighContrast ? 1 : 0.5))
    }

    private func openRow(_ open: WFindOpen) -> some View {
        HStack(spacing: theme.space(8)) {
            WButton(f.open, glyph: "arrow.up.forward.square", kind: .secondary) { onOpen(open) }
                .accessibilityLabel(strings.joinDetails([f.open, card.title]))
            if let hint = card.openHint { Text(hint).wFont(.secondary).foregroundStyle(theme.textSecondary).lineLimit(2) }
            Spacer(minLength: 0)
        }
        .padding(.top, theme.space(2))
    }
}

// MARK: Rail

/// The thread line down the left of the time line: a node at each day, a line through its cards.
private struct WFindRail: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    let node: Bool
    let isLast: Bool

    var body: some View {
        let d = 12 * k
        ZStack(alignment: .top) {
            if !isLast || node {
                Rectangle().fill(theme.accentPrimary.opacity(theme.isHighContrast ? 1 : 0.4)).frame(width: 2).frame(maxHeight: .infinity)
                    .padding(.top, node ? d : 0)
            }
            if node {
                Circle().fill(theme.backgroundPage).overlay(Circle().strokeBorder(theme.accentPrimary, lineWidth: 2)).frame(width: d, height: d)
            }
        }
        .frame(width: d)
        .accessibilityHidden(true)
    }
}

// MARK: The page

public struct WFindView<Notices: View>: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.wStrings) private var strings
    @Environment(\.wScrollsContent) private var scrolls

    let model: WFindModel
    let actions: WFindActions
    let notices: Notices

    /// - notices: the notices the screen keeps in their own words (spend today, the local model card, topic links).
    public init(model: WFindModel, actions: WFindActions, @ViewBuilder notices: () -> Notices) {
        self.model = model
        self.actions = actions
        self.notices = notices()
    }

    private var f: WFindStrings { strings.find }

    public var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    }

    @ViewBuilder
    private var content: some View {
        let today = strings.home.today, yesterday = strings.home.yesterday
        let rows = WFindTimeline.rows(model: model, strings: f, today: today, yesterday: yesterday)
        let page = LazyVStack(alignment: .leading, spacing: 0, pinnedViews: []) {
            top
            ForEach(rows) { row in rowView(row).id(row.id) }
            bottom
        }
        .padding(.horizontal, theme.space(20))
        .padding(.vertical, theme.space(12))
        .frame(maxWidth: .infinity, maxHeight: scrolls ? nil : .infinity, alignment: .topLeading)
        Group {
            if scrolls { ScrollView { page } } else { page }
        }
        .frame(maxHeight: .infinity, alignment: .top)
    }

    // MARK: Above the time line

    @ViewBuilder
    private var top: some View {
        VStack(alignment: .leading, spacing: theme.space(12)) {
            controls
            notices
            if model.noMeaningSearch && model.stage != .empty {
                Text(f.noMeaningSearch).wFont(.secondary).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
            stateView
        }
        .padding(.bottom, theme.space(8))
    }

    private var controls: some View {
        VStack(alignment: .leading, spacing: theme.space(6)) {
            // The order switch, once there are results to order.
            if model.stage == .results || model.stage == .noResults || !model.results.isEmpty { orderSwitch }
            ForEach(model.filterLines, id: \.self) { line in
                Text(line).wFont(.caption).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
            // The old line had a Clear filters button; the no results state has its own, so it is not drawn twice.
            if model.hasFilters && model.stage != .noResults {
                WButton(f.clearFilters, glyph: "xmark.circle", kind: .quiet, action: actions.clearFilters)
            }
        }
    }

    private var orderSwitch: some View {
        HStack(spacing: theme.space(2)) {
            ForEach(WFindOrder.allCases, id: \.self) { order in
                let title = order == .byDay ? f.orderByDay : f.orderBestFirst
                Button { actions.setOrder(order) } label: {
                    Text(title).wFont(.secondary).fontWeight(model.order == order ? .semibold : .regular)
                        .foregroundStyle(model.order == order ? theme.accentOnSelection : theme.textSecondary)
                        .padding(.horizontal, theme.space(10)).frame(minHeight: WTokens.Size.target * k)
                        .background(Capsule().fill(model.order == order ? theme.selection : .clear))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(title)
                .accessibilityAddTraits(model.order == order ? .isSelected : [])
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(f.orderName)
    }

    @ViewBuilder
    private var stateView: some View {
        switch model.stage {
        case .empty:
            WEmptyState(glyph: "magnifyingglass", title: f.emptyTitle, help: f.emptyHelp)
        case .searching:
            WLoadingState(title: f.searching)
        case .noResults:
            VStack(spacing: theme.space(8)) {
                WEmptyState(
                    glyph: "magnifyingglass", title: f.noResultsTitle,
                    help: model.filterSummary.map { f.noResultsWithFilters($0) } ?? f.noResultsHelp,
                    actionTitle: model.filterSummary == nil ? nil : f.clearFilters, action: actions.clearFilters)
            }
        case .failed(let title, let help):
            WErrorState(title: title, help: help, onRetry: actions.retry)
        case .results:
            EmptyView()
        }
    }

    // MARK: Rows

    @ViewBuilder
    private func rowView(_ row: WFindRow) -> some View {
        switch row {
        case .section(_, let text, let help):
            VStack(alignment: .leading, spacing: theme.space(2)) {
                WSectionLabel(text)
                if let help { Text(help).wFont(.caption).foregroundStyle(theme.textSecondary) }
            }
            .padding(.top, theme.space(16)).padding(.bottom, theme.space(6))
        case .day(_, let heading, let cards):
            // One group per day: the heading, then its cards. A screen reader meets the day as a list with a name.
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .top, spacing: theme.space(12)) {
                    WFindRail(node: true, isLast: false)
                    Text(heading).wFont(.bodyStrong).foregroundStyle(theme.textPrimary).accessibilityAddTraits(.isHeader)
                        .padding(.bottom, theme.space(6))
                    Spacer(minLength: 0)
                }
                .padding(.top, theme.space(6))
                .fixedSize(horizontal: false, vertical: true)
                ForEach(cards) { card in cardRow(card) }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(heading)
        case .card(let card):
            cardRow(card)
        }
    }

    private func cardRow(_ card: WFindCard) -> some View {
        HStack(alignment: .top, spacing: theme.space(12)) {
            WFindRail(node: false, isLast: false)
            WFindCardView(card: card, onOpen: actions.open)
                .padding(.bottom, theme.space(10))
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private var bottom: some View {
        if model.more {
            WButton(model.loadingMore ? f.loadingMore : f.loadMore, kind: .secondary, action: actions.loadMore)
                .disabled(model.loadingMore)
                .padding(.vertical, theme.space(12))
        }
        if model.capped { Text(f.moreMayExist).wFont(.caption).foregroundStyle(theme.textSecondary) }
    }
}
