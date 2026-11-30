import Foundation
import SwiftUI
import Testing
@testable import WhimbrelUI

/// Custom routines (docs/superpowers/specs/2026-11-29-custom-routines-design.md): the sheet's defaults, what it says each run
/// reads, the hosted model note, the limit, the checks before saving, what core is sent, and the email draft's Gmail link.
@Suite struct CustomRoutinesTests {
    private let l = WCustomRoutineLabels()

    private func valid() -> WCustomRoutineDraft {
        WCustomRoutineDraft(name: "Promises", instructions: "List what I promised this week.")
    }

    @Test func aNewRoutineReadsTheFirstFourAndLeavesCapturedNotesAndGmailOff() {
        let d = WCustomRoutineDraft()
        #expect(d.sources == [.meetings, .transcripts, .calendar, .routineResults])
        #expect(!d.sources.contains(.capturedNotes) && !d.sources.contains(.gmail))
        #expect(d.cadence == .daily && d.time == "09:00" && d.window == .sinceLastRun)
        #expect(d.notify && d.enabled && !d.proposeGmailDraft)
    }

    @Test func theReadsLineListsTheChosenSourcesAndTheWindow() {
        var d = valid()
        d.sources = [.transcripts, .meetings]
        #expect(WCustomRoutineRules.readsLine(d, labels: l) == "Each run reads meetings and their summaries and transcripts, since the last run.")
        d.sources = [.meetings, .calendar, .gmail]
        d.window = .lastWeek
        #expect(WCustomRoutineRules.readsLine(d, labels: l) == "Each run reads meetings and their summaries, calendar events and Gmail threads, from the last 7 days.")
        d.window = .lastDay
        d.sources = [.capturedNotes]
        #expect(WCustomRoutineRules.readsLine(d, labels: l) == "Each run reads captured notes, from the last day.")
    }

    @Test func afterEachMeetingReadsOnlyThatMeetingsRecord() {
        var d = valid()
        d.cadence = .afterMeeting
        d.sources = [.meetings, .transcripts, .calendar, .gmail]
        #expect(WCustomRoutineRules.readsLine(d, labels: l) == "Each run reads meetings and their summaries and transcripts, for that meeting only.")
        d.sources = [.calendar]
        #expect(WCustomRoutineRules.readsLine(d, labels: l) == nil)
    }

    @Test func nothingChosenSaysToPickAndBlocksSave() {
        var d = valid()
        d.sources = []
        #expect(WCustomRoutineRules.readsLine(d, labels: l) == nil)
        #expect(WCustomRoutineRules.problem(d, labels: l) == "Pick at least one thing to read.")
    }

    @Test func theHostedNoteNamesTheProviderAndIsAbsentForALocalModel() {
        #expect(WCustomRoutineRules.hostedNote(provider: "Anthropic", labels: l) == "This routine sends what it reads to Anthropic each time it runs.")
        #expect(WCustomRoutineRules.hostedNote(provider: nil, labels: l) == nil)
        #expect(WCustomRoutineRules.hostedNote(provider: "", labels: l) == nil)
    }

    @Test func theLimitBlocksOnlyMakingAnEleventh() {
        #expect(WCustomRoutineRules.canCreate(liveCount: 0))
        #expect(WCustomRoutineRules.canCreate(liveCount: 9))
        #expect(!WCustomRoutineRules.canCreate(liveCount: 10))
        // Past ten through sync: all are kept, and none can be made until the count is under ten.
        #expect(!WCustomRoutineRules.canCreate(liveCount: 12))
    }

    @Test func eachCheckSaysWhatToFixInOrder() {
        #expect(WCustomRoutineRules.problem(valid(), labels: l) == nil)
        var d = valid()
        d.name = "  "
        #expect(WCustomRoutineRules.problem(d, labels: l) == "Give the routine a name.")
        d.name = String(repeating: "n", count: 61)
        #expect(WCustomRoutineRules.problem(d, labels: l) == "Use a shorter name.")
        d.name = String(repeating: "n", count: 60)
        #expect(WCustomRoutineRules.problem(d, labels: l) == nil)
        d.instructions = ""
        #expect(WCustomRoutineRules.problem(d, labels: l) == "Say what the routine should do.")
        d.instructions = String(repeating: "i", count: 2001)
        #expect(WCustomRoutineRules.problem(d, labels: l) == "Use shorter instructions.")
        d.instructions = "ok"
        d.time = "9am"
        #expect(WCustomRoutineRules.problem(d, labels: l) == "Use a time like 08:30.")
        d.cadence = .afterMeeting
        #expect(WCustomRoutineRules.problem(d, labels: l) == nil)
        d.cadence = .weekdays
        d.time = "08:30"
        d.days = []
        #expect(WCustomRoutineRules.problem(d, labels: l) == "Pick at least one day.")
    }

    @Test func coreGetsItsOwnCodesAndTheCadenceShape() throws {
        var d = valid()
        d.name = " Promises "
        d.cadence = .weekdays
        d.days = [5, 1, 3]
        d.time = "16:00"
        d.sources = [.gmail, .meetings]
        d.window = .lastWeek
        d.notify = false
        let input = WCustomRoutineRules.input(d)
        #expect(input.name == "Promises")
        #expect(input.cadence == .init(kind: "weekdays", days: [1, 3, 5]))
        #expect(input.sources == ["meetings", "gmail"])
        let json = try #require(input.json())
        let object = try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        #expect(object["schedule_hhmm"] as? String == "16:00")
        #expect(object["window"] as? String == "last_week")
        #expect(object["notify"] as? Bool == false)
        #expect(object["propose_gmail_draft"] as? Bool == false)
        #expect(object["enabled"] as? Bool == true)
        #expect((object["cadence"] as? [String: Any])?["kind"] as? String == "weekdays")

        d.cadence = .weekly
        d.weeklyDay = 5
        #expect(WCustomRoutineRules.input(d).cadence == .init(kind: "weekly", day: 5))
        d.cadence = .afterMeeting
        let after = try #require(WCustomRoutineRules.input(d).json())
        #expect(after.contains("\"kind\":\"after_meeting\""))
        #expect(!after.contains("\"days\"") && !after.contains("\"day\""))
    }

    @Test func gmailIsOfferedWhenConnectedOrAlreadyChosen() {
        var d = valid()
        #expect(!WCustomRoutineRules.offersGmail(d, gmailConnected: false))
        #expect(WCustomRoutineRules.offersGmail(d, gmailConnected: true))
        d.sources.insert(.gmail)
        #expect(WCustomRoutineRules.offersGmail(d, gmailConnected: false))
    }

    @Test func theRowSaysWhenItRuns() {
        var d = valid()
        #expect(WCustomRoutineRules.when(d, labels: l) == "Every day at 09:00")
        d.cadence = .weekdays
        d.days = [5, 1, 3]
        #expect(WCustomRoutineRules.when(d, labels: l) == "Mon, Wed and Fri at 09:00")
        d.cadence = .weekly
        d.weeklyDay = 5
        d.time = "16:00"
        #expect(WCustomRoutineRules.when(d, labels: l) == "Every Friday at 16:00")
        d.cadence = .afterMeeting
        #expect(WCustomRoutineRules.when(d, labels: l) == "After each meeting")
    }

    @Test func theGmailLinkEncodesEveryFieldAndNeverSends() throws {
        let url = try #require(WEmailDraft.gmailComposeURL(to: "ana@example.com", subject: "Q&A = 100% #1", body: "Hi Ana,\nThe deck + notes.\n\nThanks"))
        #expect(url.host == "mail.google.com")
        let items = try #require(URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems)
        let value = { (name: String) in items.first { $0.name == name }?.value }
        #expect(value("view") == "cm")
        #expect(value("to") == "ana@example.com")
        #expect(value("su") == "Q&A = 100% #1")
        #expect(value("body") == "Hi Ana,\nThe deck + notes.\n\nThanks")
        #expect(items.count == 5)
        // A literal plus would read as a space: it is encoded.
        #expect(url.absoluteString.contains("%2B") && !url.absoluteString.contains("+"))
    }

    @Test func copyGivesAddressSubjectThenBody() {
        #expect(WEmailDraft.clipboardText(to: "ana@example.com", subject: "Deck", body: "Here it is.") == "To: ana@example.com\nSubject: Deck\n\nHere it is.")
        #expect(WEmailDraft.clipboardText(to: "a", subject: "b", body: "c", toLabel: "Para", subjectLabel: "Asunto") == "Para: a\nAsunto: b\n\nc")
    }

    @MainActor @Test func theSheetAndTheSectionDrawWithMadeUpContent() {
        let sheet = WCustomRoutineSheet(
            model: WCustomRoutineSheetModel(isNew: true, draft: valid(), gmailConnected: false, hostedProvider: "Anthropic"),
            onCancel: {}, onSave: { _ in })
        #expect(ImageRenderer(content: sheet).nsImage != nil)
        let section = WCustomRoutines(
            model: WCustomRoutinesModel(
                title: "Your routines", intro: "Write your own.", newRoutine: "New routine", limitNote: nil,
                routines: [WCustomRoutineItem(id: "1", name: "Promises", when: "Every Friday at 4:00 PM", enabled: true, note: "Ran Promises.")]),
            newRoutine: {}, runNow: { _ in }, edit: { _ in }, delete: { _ in })
        #expect(ImageRenderer(content: section).nsImage != nil)
    }
}
