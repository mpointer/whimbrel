import Foundation
import SwiftUI
import Testing
@testable import WhimbrelUI

@Suite struct ClientThreadsTests {
    private func mark(_ id: String, _ day: Int, _ kind: WThreadMarkKind) -> WThreadMark {
        WThreadMark(id: id, dayOffset: day, kind: kind, spoken: id)
    }

    private func row(_ id: String, pinned: Bool = false, marks: [WThreadMark] = []) -> WThreadRow {
        WThreadRow(id: id, name: id, status: .onTrack, statusText: "", marks: marks, spoken: id, isPinned: pinned, pinTitle: "")
    }

    @Test func todayIsTheMiddleOfTheLaneAndDaysOutsideTheWindowSitAtItsEnds() {
        #expect(WThreadLane.position(dayOffset: 0) == 0.5)
        #expect(WThreadLane.position(dayOffset: -7) < WThreadLane.position(dayOffset: -6))
        #expect(WThreadLane.position(dayOffset: 30) == WThreadLane.position(dayOffset: 7))
        #expect(WThreadLane.position(dayOffset: -30) == WThreadLane.position(dayOffset: -7))
        #expect(WThreadLane.position(dayOffset: -7) > 0)
        #expect(WThreadLane.position(dayOffset: 7) < 1)
    }

    @Test func aRightToLeftLaneIsMirrored() {
        let ltr = WThreadLane.x(dayOffset: -3, width: 200, rightToLeft: false)
        let rtl = WThreadLane.x(dayOffset: -3, width: 200, rightToLeft: true)
        #expect(ltr < 100)
        #expect(abs(ltr + rtl - 200) < 0.001)
        #expect(WThreadLane.x(dayOffset: 0, width: 200, rightToLeft: true) == 100)
    }

    @Test func aNarrowLaneKeepsTheLastContactTodayAndTheNextDate() {
        let r = row("a", marks: [
            mark("old", -7, .meeting), mark("work", -5, .screenWork), mark("mail", -3, .email), mark("late", -2, .due),
            mark("now", 0, .nextMeeting), mark("soon", 2, .due), mark("far", 6, .nextMeeting),
        ])
        #expect(r.narrowMarks.map(\.id) == ["mail", "now", "soon"])
    }

    @Test func aNarrowLaneWithNoContactAndNothingAheadKeepsOnlyToday() {
        let r = row("a", marks: [mark("work", -4, .screenWork), mark("note", 0, .note)])
        #expect(r.narrowMarks.map(\.id) == ["note"])
        #expect(row("b").narrowMarks.isEmpty)
    }

    @Test func theArrowKeysWalkTheMarksAndStopAtTheEnds() {
        #expect(WThreadKeys.move(selection: nil, step: 1, count: 3) == 0)
        #expect(WThreadKeys.move(selection: nil, step: -1, count: 3) == 2)
        #expect(WThreadKeys.move(selection: 0, step: 1, count: 3) == 1)
        #expect(WThreadKeys.move(selection: 2, step: 1, count: 3) == 2)
        #expect(WThreadKeys.move(selection: 0, step: -1, count: 3) == 0)
        #expect(WThreadKeys.move(selection: nil, step: 1, count: 0) == nil)
    }

    @Test func rightIsLaterInTimeExceptRightToLeft() {
        #expect(WThreadKeys.step(rightArrow: true, rightToLeft: false) == 1)
        #expect(WThreadKeys.step(rightArrow: false, rightToLeft: false) == -1)
        #expect(WThreadKeys.step(rightArrow: true, rightToLeft: true) == -1)
        #expect(WThreadKeys.step(rightArrow: false, rightToLeft: true) == 1)
    }

    @Test func aDoubleClickGoesToThePageAndDoesNotCloseTheRowAgain() {
        #expect(WThreadClick.meaning(count: 1) == .toggle)
        #expect(WThreadClick.meaning(count: 2) == .page)
        #expect(WThreadClick.meaning(count: 3) == .nothing)
        // VoiceOver and other clicks with no count.
        #expect(WThreadClick.meaning(count: 0) == .toggle)
    }

    @Test func theListShowsEightRowsUntilShowAll() {
        var m = WClientThreadsModel()
        m.rows = (0..<8).map { row("r\($0)") }
        #expect(!m.hasMoreRows)
        #expect(m.shownRows(showAll: false).count == 8)
        m.rows.append(row("r8"))
        #expect(m.hasMoreRows)
        #expect(m.shownRows(showAll: false).map(\.id) == (0..<8).map { "r\($0)" })
        #expect(m.shownRows(showAll: true).count == 9)
    }

    @Test func pinnedRowsGoFirstAndBothGroupsKeepTheirOrder() {
        let rows = [row("a"), row("b", pinned: true), row("c"), row("d", pinned: true)]
        #expect(WClientThreadsModel.pinnedFirst(rows).map(\.id) == ["b", "d", "a", "c"])
    }

    @Test func everyStatusAndEveryToneHasAColor() {
        for variant in WVariant.allCases {
            let theme = WTheme.thread(variant: variant)
            for status in WThreadStatus.allCases { _ = theme.threadInk(status) }
            for tone in [WThreadTone.overdue, .dueSoon, .later] {
                _ = theme.markInk(WThreadMark(id: "m", dayOffset: 1, kind: .due, tone: tone, spoken: ""))
            }
            // A mark that is not a due date is drawn in the accent, never in a status color.
            #expect(theme.markInk(mark("m", -1, .meeting)) == theme.accentPrimary)
        }
    }

    @Test func statusColorsAreTheSkinsOwn() {
        for variant in WVariant.allCases {
            let theme = WTheme.thread(variant: variant)
            #expect(theme.threadInk(.overdue) == theme.statusColor(.danger))
            #expect(theme.threadInk(.dueSoon) == theme.statusColor(.warning))
            #expect(theme.threadInk(.waiting) == theme.statusColor(.waiting))
            #expect(theme.threadInk(.onTrack) == theme.statusColor(.success))
            #expect(theme.threadInk(.quiet) == theme.textSecondary)
            let due = WThreadMark(id: "m", dayOffset: -1, kind: .due, tone: .overdue, spoken: "")
            #expect(theme.markInk(due) == theme.statusColor(.danger, mark: true))
        }
    }

    @Test func underHighContrastStatusIsTheSystemsTextColor() {
        let base = WTheme.thread(variant: .light)
        let theme = WTheme(palette: base.palette, variant: .light, systemStatusColors: true)
        for status in [WThreadStatus.overdue, .dueSoon, .waiting, .onTrack] { #expect(theme.threadInk(status) == Color.primary) }
        let due = WThreadMark(id: "m", dayOffset: -1, kind: .due, tone: .overdue, spoken: "")
        #expect(theme.markInk(due) == Color.primary)
        // Quiet was never a status color.
        #expect(theme.threadInk(.quiet) == theme.textSecondary)
    }
}
