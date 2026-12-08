import Foundation
import Testing
@testable import WhimbrelUI

/// "How is this summary? Good / Not good": asked once per note that Whimbrel wrote, logged on this device with the
/// meeting and the summary's model.
@Suite struct NoteFeedbackTests {
    private func entry(_ id: Int64, _ rating: WNoteRating = .good, at: Int64 = 1) -> WNoteFeedbackLog.Entry {
        WNoteFeedbackLog.Entry(meetingId: id, rating: rating, summaryModel: "gpt-5", summaryProvider: "hosted", atUnixMs: at)
    }

    private func shown(_ log: WNoteFeedbackLog = WNoteFeedbackLog(), id: Int64 = 7, justAnswered: Bool = false, mode: WNoteMode = .note,
                       state: WNoteState = .ready, ai: Bool = true, editing: Bool = false) -> WNoteFeedback? {
        WNoteFeedbackLog.shown(meetingId: id, log: log, justAnswered: justAnswered, mode: mode, state: state, hasAILines: ai, isEditing: editing)
    }

    @Test func asksOnAFinishedNoteWhimbrelWrote() {
        #expect(shown() == .ask)
    }

    @Test func doesNotAskWhereThereIsNothingToJudge() {
        #expect(shown(ai: false) == nil, "only the person's own lines")
        #expect(shown(editing: true) == nil)
        #expect(shown(mode: .transcript) == nil)
        #expect(shown(state: .processing(stage: "Transcribing")) == nil)
        #expect(shown(state: .failed("Could not write the summary.")) == nil)
    }

    @Test func asksOncePerMeetingWhetherAnsweredOrHidden() {
        var log = WNoteFeedbackLog()
        log.record(entry(7, .notGood))
        #expect(shown(log) == nil)
        #expect(shown(log, id: 8) == .ask, "another meeting is still asked")
        log.hide(meetingId: 8)
        #expect(shown(log, id: 8) == nil)
    }

    @Test func thanksRightAfterAnAnswerThenNothingNextTime() {
        var log = WNoteFeedbackLog()
        log.record(entry(7))
        #expect(shown(log, justAnswered: true) == .thanks)
        #expect(shown(log, justAnswered: false) == nil)
    }

    @Test func eachAnswerKeepsTheMeetingAndTheModelThatWroteTheSummary() throws {
        var log = WNoteFeedbackLog()
        log.record(WNoteFeedbackLog.Entry(meetingId: 42, rating: .notGood, summaryModel: "gemma", summaryProvider: "ollama", atUnixMs: 99))
        let back = WNoteFeedbackLog.decoded(log.encoded())
        let only = try #require(back.entries.first)
        #expect(back == log)
        #expect(only.meetingId == 42 && only.rating == .notGood && only.summaryModel == "gemma" && only.summaryProvider == "ollama")
    }

    @Test func staysSmallAndDropsTheOldestFirst() {
        var log = WNoteFeedbackLog()
        for i in 0..<(WNoteFeedbackLog.limit + 20) { log.record(entry(Int64(i), at: Int64(i))) }
        #expect(log.entries.count == WNoteFeedbackLog.limit)
        #expect(log.entries.first?.meetingId == 20)
        for i in 0..<(WNoteFeedbackLog.limit + 5) { log.hide(meetingId: Int64(i)) }
        #expect(log.hidden.count == WNoteFeedbackLog.limit)
    }

    @Test func notGoodOffersRegenerateAndAStrongerModelOnlyForTheSmallLocalModel() {
        let small = WNoteFollowUp.after(rating: .notGood, provider: "local", canRegenerate: true, emailReady: true)
        #expect(small == WNoteFollowUp(offersRegenerate: true, suggestsStrongerModel: true, offersEmail: true))
        let hosted = WNoteFollowUp.after(rating: .notGood, provider: "anthropic", canRegenerate: true, emailReady: false)
        #expect(hosted == WNoteFollowUp(offersRegenerate: true, suggestsStrongerModel: false, offersEmail: false))
        #expect(!WNoteFollowUp.after(rating: .notGood, provider: nil, canRegenerate: false, emailReady: true).offersRegenerate)
        #expect(!WNoteFollowUp.after(rating: .notGood, provider: "ollama", canRegenerate: true, emailReady: true).suggestsStrongerModel)
    }

    @Test func goodOffersOnlyTheEmail() {
        let help = WNoteFollowUp.after(rating: .good, provider: "local", canRegenerate: true, emailReady: true)
        #expect(help == WNoteFollowUp(offersRegenerate: false, suggestsStrongerModel: false, offersEmail: true))
    }

    @Test func theLineAfterAnAnswerShowsOnlyJustAfterAnswering() {
        let help = WNoteFollowUp(offersRegenerate: true, suggestsStrongerModel: false, offersEmail: true)
        let log = WNoteFeedbackLog(entries: [entry(7)])
        #expect(WNoteFeedbackLog.shown(meetingId: 7, log: log, justAnswered: true, mode: .note, state: .ready, hasAILines: true, isEditing: false, followUp: help) == .followUp(help))
        #expect(WNoteFeedbackLog.shown(meetingId: 7, log: log, justAnswered: true, mode: .note, state: .ready, hasAILines: true, isEditing: false) == .thanks)
        #expect(WNoteFeedbackLog.shown(meetingId: 7, log: log, justAnswered: false, mode: .note, state: .ready, hasAILines: true, isEditing: false, followUp: help) == nil)
    }

    @Test func anUnreadableLogStartsEmpty() {
        #expect(WNoteFeedbackLog.decoded(Data("not json".utf8)) == WNoteFeedbackLog())
        #expect(WNoteFeedbackLog.decoded(nil) == WNoteFeedbackLog())
    }

    @Test func theWordsArePlainAndSayWhereTheAnswerStays() {
        let s = WNoteStrings.english
        #expect(s.feedbackQuestion == "How is this summary?")
        #expect(s.feedbackGood == "Good" && s.feedbackNotGood == "Not good")
        #expect(s.feedbackThanks.contains("this Mac"))
        for text in [s.feedbackQuestion, s.feedbackGood, s.feedbackNotGood, s.feedbackHide, s.feedbackThanks] {
            #expect(!text.contains("\u{2014}") && !text.contains("\u{2013}"))
        }
    }
}
