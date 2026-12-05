import AppKit
import CoreGraphics
import SwiftUI
import Testing
@testable import WhimbrelUI

/// A meeting with many invitees draws one line of attendee chips, then "+N more". These are the rules that decide how many chips
/// share the line and what the toggle does. Names and widths are invented.
@MainActor
@Suite struct AttendeeChipsTests {
    private let gap: CGFloat = 6
    /// A "+N more" chip: wider with more digits.
    private func more(_ hidden: Int) -> CGFloat { 50 + 8 * CGFloat(String(hidden).count) }

    private func fit(_ widths: [CGFloat], container: CGFloat) -> WAttendeeFit {
        WAttendeeLine.fit(chipWidths: widths, moreWidth: more, spacing: gap, container: container)
    }

    // MARK: How many fit on one line

    @Test func noNamesDrawNothing() {
        #expect(fit([], container: 300) == WAttendeeFit(visible: 0, hidden: 0))
    }

    @Test func aListThatFitsOnOneLineHidesNothingAndOffersNoToggle() {
        let f = fit([80, 80, 80], container: 3 * 80 + 2 * gap)
        #expect(f == WAttendeeFit(visible: 3, hidden: 0))
        #expect(WAttendeeCollapse().presentation(for: f) == .all)
    }

    @Test func oneNameFitsEvenWhenTheLineIsNarrow() {
        #expect(fit([80], container: 40) == WAttendeeFit(visible: 1, hidden: 0))
    }

    @Test func overflowShowsAsManyChipsAsLeaveRoomForThePlusMoreChip() {
        // Ten chips of 80 on a 400 line. Four chips use 4*80+4*6 = 344, and "+6 more" (58) would end at 402: too wide.
        // Three chips use 3*86 = 258; "+7 more" (58) ends at 316. So three show.
        let f = fit(Array(repeating: 80, count: 10), container: 400)
        #expect(f == WAttendeeFit(visible: 3, hidden: 7))
    }

    @Test func theMoreChipItselfIsNeverPushedOntoASecondLine() {
        for container in stride(from: CGFloat(100), through: 700, by: 7) {
            let widths: [CGFloat] = (0..<40).map { 60 + CGFloat($0 % 5) * 17 }
            let f = fit(widths, container: container)
            guard f.hidden > 0 else { continue }
            var used: CGFloat = 0
            for w in widths.prefix(f.visible) { used += min(w, container) + gap }
            #expect(WFlowLayout.fits(used: used, width: min(more(f.hidden), container), container: container), "container \(container)")
            #expect(f.visible + f.hidden == widths.count)
        }
    }

    @Test func aMoreChipThatLeavesRoomForOneMoreChipIsNotWasted() {
        // Everything that fits with the toggle shows, and one more chip would not.
        let widths: [CGFloat] = Array(repeating: 70, count: 12)
        for container in stride(from: CGFloat(120), through: 600, by: 5) {
            let f = fit(widths, container: container)
            guard f.hidden > 0 else { continue }
            let next = f.visible + 1
            guard next < widths.count else { continue }
            var used: CGFloat = 0
            for w in widths.prefix(next) { used += w + gap }
            #expect(!WFlowLayout.fits(used: used, width: more(widths.count - next), container: container), "container \(container)")
        }
    }

    @Test func exactFitIsOneLineAndOneShortIsNot() {
        let widths: [CGFloat] = [100, 100, 100]
        let exact: CGFloat = 300 + 2 * gap
        #expect(fit(widths, container: exact).hidden == 0)
        #expect(fit(widths, container: exact - 1).hidden > 0)
        // The same slack the flow layout gives: a hair of rounding does not wrap the last chip.
        #expect(fit(widths, container: exact - WFlowLayout.wrapTolerance / 2).hidden == 0)
    }

    @Test func aFirstChipWiderThanTheLineStillLeavesTheToggleOnTheLine() {
        // The chip is clamped to the line (it truncates), so nothing fits beside it: only "+N more".
        let f = fit([500, 80, 80], container: 200)
        #expect(f == WAttendeeFit(visible: 0, hidden: 3))
    }

    @Test func aLineTooNarrowForAnyChipShowsOnlyTheToggle() {
        #expect(fit(Array(repeating: 90, count: 5), container: 60) == WAttendeeFit(visible: 0, hidden: 5))
    }

    @Test func eightyInviteesOnATypicalCardShowOneLine() {
        let widths: [CGFloat] = (0..<80).map { 90 + CGFloat($0 % 7) * 11 }
        let f = fit(widths, container: 620)
        #expect(f.visible >= 3 && f.visible <= 6)
        #expect(f.hidden == 80 - f.visible)
    }

    @Test func moreDigitsInTheCountTakeMoreRoom() {
        // The count width follows the hidden count, so a 3 digit count leaves room for fewer chips than a 1 digit count.
        let narrow = fit(Array(repeating: 40, count: 6), container: 190)
        let wide = fit(Array(repeating: 40, count: 150), container: 190)
        #expect(narrow.visible >= wide.visible)
    }

    // MARK: The toggle

    @Test func collapsedByDefaultAndTheCountIsHiddenOnly() {
        let f = WAttendeeFit(visible: 4, hidden: 76)
        let state = WAttendeeCollapse()
        #expect(!state.isExpanded)
        #expect(state.presentation(for: f) == .collapsed(visible: 4, hidden: 76))
    }

    @Test func toggleExpandsInPlaceThenCollapsesAgain() {
        let f = WAttendeeFit(visible: 4, hidden: 76)
        var state = WAttendeeCollapse()
        state.toggle()
        #expect(state.presentation(for: f) == .expanded)
        state.toggle()
        #expect(state.presentation(for: f) == .collapsed(visible: 4, hidden: 76))
    }

    @Test func aListThatNowFitsShowsNoToggleEvenIfItWasExpanded() {
        var state = WAttendeeCollapse()
        state.toggle()
        #expect(state.presentation(for: WAttendeeFit(visible: 3, hidden: 0)) == .all)
    }

    @Test func eachListKeepsItsOwnState() {
        var a = WAttendeeCollapse()
        let b = WAttendeeCollapse()
        a.toggle()
        #expect(a.isExpanded && !b.isExpanded)
    }

    // MARK: The measuring helpers

    @Test func theMoreChipIsMeasuredForEveryDigitCountTheListCanHide() {
        #expect(WAttendeeLine.moreProbeCounts(total: 0).isEmpty)
        #expect(WAttendeeLine.moreProbeCounts(total: 1).isEmpty)
        #expect(Set(WAttendeeLine.moreProbeCounts(total: 8)) == [1, 2, 8])
        let big = WAttendeeLine.moreProbeCounts(total: 150)
        #expect(big.contains(1) && big.contains(9) && big.contains(10) && big.contains(99) && big.contains(100) && big.contains(150) && !big.contains(151))
    }

    @Test func probedWidthsAnswerForAnyHiddenCountWithTheWidestOfItsDigitClass() {
        let probes: [Int: CGFloat] = [1: 50, 2: 52, 9: 54, 10: 60, 20: 61, 99: 63]
        let width = WAttendeeLine.moreWidth(hidden: 40, probes: probes)
        #expect(width == 63)
        #expect(WAttendeeLine.moreWidth(hidden: 3, probes: probes) == 54)
    }

    // MARK: Drawn

    private func hostedHeight(people: Int, width: CGFloat) -> CGFloat {
        let names = (0..<people).map { WPerson(name: "Person\($0) Example") }
        let host = NSHostingView(rootView: WAttendeeChips(people: names, size: .small).frame(width: width).environment(\.wStrings, .english))
        host.frame = CGRect(x: 0, y: 0, width: width, height: 800)
        let window = NSWindow(contentRect: host.frame, styleMask: [], backing: .buffered, defer: false)
        window.contentView = host
        for _ in 0..<6 {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        return host.fittingSize.height
    }

    @Test func eightyInviteesDrawOneLineOfChipsNotEighty() {
        let one = hostedHeight(people: 1, width: 500)
        let many = hostedHeight(people: 80, width: 500)
        #expect(one > 10 && many > 10, "nothing was drawn")
        // One line of chips: the "+N more" chip is a little taller or shorter than a name chip, never a second line.
        #expect(many < one * 1.5, "80 invitees drew \(many) points, one invitee \(one)")
    }

    // MARK: Other places that list people

    @Test func aHomeFactCanCarryPeopleAndDefaultsToNone() {
        #expect(WHomeFact(label: "Time", value: "10:00 AM").people.isEmpty)
        let with = WHomeFact(label: "With", value: "Ann Example, Bo Sample", people: ["Ann Example", "Bo Sample"])
        #expect(with.people.count == 2)
    }

    @Test func theLiveMeetingModelKeepsItsPeopleApartFromItsDetailLine() {
        let model = WLiveMeetingModel(title: "Sync", detail: "Today, 10:00 AM.", attendees: ["Ann Example"])
        #expect(model.attendees == ["Ann Example"])
        #expect(!model.detail.contains("Ann"))
        #expect(WLiveMeetingModel(title: "Sync").attendees.isEmpty)
    }
}
