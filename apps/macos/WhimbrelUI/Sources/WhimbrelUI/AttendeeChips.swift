import SwiftUI

// MARK: Pure rules

/// How many attendee chips share the first line, and how many wait behind "+N more".
struct WAttendeeFit: Equatable {
    var visible: Int
    var hidden: Int
}

enum WAttendeeLine {
    /// The chips that fit on one line with the "+N more" chip after them. Every decision goes through `WFlowLayout.fits`, the rule the
    /// flow layout wraps by, so a line counted here is a line drawn there.
    ///
    /// A list that fits whole shows no "+N more". A chip wider than the line is clamped to it, as the flow layout clamps it, and
    /// truncates. With no room for even one chip beside the toggle, only the toggle shows.
    static func fit(chipWidths: [CGFloat], moreWidth: (Int) -> CGFloat, spacing: CGFloat, container: CGFloat) -> WAttendeeFit {
        let total = chipWidths.count
        guard total > 0 else { return WAttendeeFit(visible: 0, hidden: 0) }
        let widths = chipWidths.map { min($0, container) }
        // `used[k]` is where the line stands after k chips: the end of the last chip plus its spacing, as the layout counts it.
        var used: [CGFloat] = [0]
        var prefix = 0
        for width in widths {
            guard fits(used: used[prefix], width: width, container: container) else { break }
            used.append(used[prefix] + width + spacing)
            prefix += 1
        }
        if prefix == total { return WAttendeeFit(visible: total, hidden: 0) }
        for visible in stride(from: min(prefix, total - 1), through: 0, by: -1) {
            let hidden = total - visible
            if fits(used: used[visible], width: min(moreWidth(hidden), container), container: container) {
                return WAttendeeFit(visible: visible, hidden: hidden)
            }
        }
        return WAttendeeFit(visible: 0, hidden: total)
    }

    private static func fits(used: CGFloat, width: CGFloat, container: CGFloat) -> Bool {
        WFlowLayout.fits(used: used, width: width, container: container)
    }

    /// The hidden counts whose "+N more" chip is measured. The chip's width follows its digits (and, in some languages, the plural
    /// form), so each digit count is measured at its smallest, its largest and a second value, and the widest answers for the class.
    static func moreProbeCounts(total: Int) -> [Int] {
        guard total > 1 else { return [] }
        var counts: Set<Int> = [total]
        var low = 1
        while low <= total {
            for count in [low, 2 * low, low * 10 - 1] where count <= total { counts.insert(count) }
            low *= 10
        }
        return counts.sorted()
    }

    /// The width of the "+N more" chip for `hidden` names: the widest probe with the same number of digits (all probes when that
    /// class was not measured).
    static func moreWidth(hidden: Int, probes: [Int: CGFloat]) -> CGFloat {
        let digits = String(hidden).count
        let sameClass = probes.filter { String($0.key).count == digits }.values
        return (sameClass.isEmpty ? Array(probes.values) : Array(sameClass)).max() ?? 0
    }
}

/// What a list of attendee chips draws.
enum WAttendeePresentation: Equatable {
    /// Everything fits on one line: no toggle.
    case all
    /// One line of chips, then "+N more".
    case collapsed(visible: Int, hidden: Int)
    /// Every chip, then "Show less".
    case expanded
}

/// Whether one list is expanded. View local: it is not stored anywhere, and every list starts collapsed.
struct WAttendeeCollapse: Equatable {
    var isExpanded = false

    mutating func toggle() { isExpanded.toggle() }

    func presentation(for fit: WAttendeeFit) -> WAttendeePresentation {
        guard fit.hidden > 0 else { return .all }
        return isExpanded ? .expanded : .collapsed(visible: fit.visible, hidden: fit.hidden)
    }
}

// MARK: Measuring

private enum WAttendeeProbe: Hashable {
    case chip(Int)
    case more(Int)
}

private struct WAttendeeWidths: PreferenceKey {
    static let defaultValue: [WAttendeeProbe: CGFloat] = [:]
    static func reduce(value: inout [WAttendeeProbe: CGFloat], nextValue: () -> [WAttendeeProbe: CGFloat]) {
        value.merge(nextValue()) { _, new in new }
    }
}

// MARK: View

extension EnvironmentValues {
    /// The gallery only: draws attendee lists already expanded, so the expanded state can be rendered offscreen.
    @Entry var wAttendeesStartExpanded: Bool = false
}

/// The people in a meeting as chips: one line, then "+N more", which opens the whole list in place; "Show less" closes it again.
/// Used wherever a meeting lists its attendees, so the rule is the same on Today and on the note.
///
/// The chips are measured once by an invisible copy (hidden from VoiceOver and the pointer), the pure rules above decide how many
/// share the line, and only those are drawn. Until the first measure nothing is drawn, so a long list is never drawn whole and
/// then cut back.
struct WAttendeeChips: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wTextScale) private var k
    @Environment(\.wStrings) private var strings
    @Environment(\.wAttendeesStartExpanded) private var startExpanded
    let people: [WPerson]
    var size: WChipSize = .small

    @State private var collapse = WAttendeeCollapse()
    @State private var containerWidth: CGFloat?
    @State private var widths: [WAttendeeProbe: CGFloat] = [:]

    private var spacing: CGFloat { theme.space(6) }

    private var fit: WAttendeeFit? {
        guard let containerWidth, containerWidth > 0 else { return nil }
        let chips = (0..<people.count).map { widths[.chip($0)] }
        guard !chips.contains(where: { $0 == nil }) else { return nil }
        var probes: [Int: CGFloat] = [:]
        for count in WAttendeeLine.moreProbeCounts(total: people.count) {
            if let width = widths[.more(count)] { probes[count] = width }
        }
        return WAttendeeLine.fit(
            chipWidths: chips.map { $0 ?? 0 },
            moreWidth: { WAttendeeLine.moreWidth(hidden: $0, probes: probes) },
            spacing: spacing, container: containerWidth)
    }

    var body: some View {
        if !people.isEmpty {
            list
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { containerWidth = $0 }
                .background(alignment: .topLeading) { probe }
                .onPreferenceChange(WAttendeeWidths.self) { widths = $0 }
                .accessibilityElement(children: .contain)
                .onAppear { if startExpanded { collapse.isExpanded = true } }
        }
    }

    @ViewBuilder
    private var list: some View {
        if let fit {
            let presentation = collapse.presentation(for: fit)
            WFlowLayout(spacing: spacing, lineSpacing: theme.space(6)) {
                switch presentation {
                case .all:
                    chips(people.indices)
                case .collapsed(let visible, let hidden):
                    chips(0..<visible)
                    toggle(label: strings.attendees.more(hidden), spoken: strings.attendees.showAll(people.count))
                case .expanded:
                    chips(people.indices)
                    toggle(label: strings.attendees.showLess, spoken: strings.attendees.showLess)
                }
            }
        } else {
            Color.clear.frame(height: 1)
        }
    }

    private func chips(_ range: some Sequence<Int>) -> some View {
        ForEach(Array(range), id: \.self) { WSpeakerChip(people[$0], size: size) }
    }

    private func toggle(label: String, spoken: String) -> some View {
        Button { collapse.toggle() } label: { WAttendeeMoreChip(text: label, size: size) }
            .buttonStyle(.plain)
            .wFocusRing(radius: 99)
            .accessibilityLabel(spoken)
    }

    /// An invisible copy of every chip and of the "+N more" chip at the counts the rules need, only to read their widths.
    private var probe: some View {
        HStack(spacing: 0) {
            ForEach(Array(people.indices), id: \.self) { index in
                WSpeakerChip(people[index], size: size).fixedSize().measured(.chip(index))
            }
            ForEach(WAttendeeLine.moreProbeCounts(total: people.count), id: \.self) { count in
                WAttendeeMoreChip(text: strings.attendees.more(count), size: size).fixedSize().measured(.more(count))
            }
        }
        .fixedSize()
        .frame(width: 0, height: 0, alignment: .topLeading)
        .opacity(0)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

private extension View {
    func measured(_ id: WAttendeeProbe) -> some View {
        background(GeometryReader { geo in Color.clear.preference(key: WAttendeeWidths.self, value: [id: geo.size.width]) })
    }
}

/// The "+N more" and "Show less" chip: a speaker chip's shape and size, with the accent for its text, because it acts.
struct WAttendeeMoreChip: View {
    @Environment(\.wTheme) private var theme
    let text: String
    let size: WChipSize

    var body: some View {
        Text(text)
            .wFont(size == .small ? .secondary : .body)
            .fontWeight(.semibold)
            .monospacedDigit()
            .foregroundStyle(theme.accentPrimary)
            .lineLimit(1)
            .padding(.horizontal, theme.space(size == .small ? 10 : 12))
            .padding(.vertical, theme.space(5))
            .background(Capsule().fill(theme.selection))
            .overlay(RoundedRectangle(cornerRadius: WTokens.Radius.pill, style: .continuous).wBorder(theme.accentPrimary, style: theme.borderStroke.widened(theme.isHighContrast ? 1 : 0)).opacity(theme.isHighContrast ? 1 : 0))
            .contentShape(Capsule())
    }
}
