#if DEBUG
import Foundation

/// `-WhimbrelDemoStore` (with `-WhimbrelDemoSynced`): made-up data for the App Store
/// screenshots and preview. The plain demo data stays as it is: it shows edge cases (a long
/// title, a meeting with no summary, a failed run) that a store screenshot should not.
/// Device ids are the plain demo's; `DemoSyncedBackend` names them "MacBook Pro" and "Windows PC".
enum DemoStoreFixtures {
    static var isOn: Bool { ProcessInfo.processInfo.arguments.contains("-WhimbrelDemoStore") }

    static let macName = "MacBook Pro"
    static let pcName = "Windows PC"

    private struct Entry {
        let title: String
        let pc: Bool
        let attendees: [String]
        let tldr: String
        let decisions: [String]
        let actions: [String]
        let questions: [String]
    }

    private static let team = ["Sam Rivera", "Ann Lee", "Priya Nair", "Tom Webb"]

    private static let entries: [Entry] = [
        Entry(title: "Customer call: Acme pricing", pc: false, attendees: team,
              tldr: "Acme will move to the new pricing on Friday. They want the annual discount kept at 15%.",
              decisions: ["Ship the pricing change on Friday", "Keep the annual discount at 15%"],
              actions: ["Sam to update the pricing page", "Ann to brief support on Thursday"],
              questions: ["Do existing customers keep their current price?"]),
        Entry(title: "Design review", pc: true, attendees: ["Ann Lee", "Tom Webb"],
              tldr: "The new onboarding screens are approved, with one change to the empty state.",
              decisions: ["Approve the onboarding screens", "Use the shorter welcome text"],
              actions: ["Tom to update the empty state", "Ann to share the final files"],
              questions: ["Do we test the new flow with five customers first?"]),
        Entry(title: "Standup", pc: false, attendees: team,
              tldr: "The release is on track. The only blocker is the slow search on large accounts.",
              decisions: ["Fix the slow search before the release"],
              actions: ["Priya to profile search on the large test account"],
              questions: []),
        Entry(title: "Planning", pc: false, attendees: team,
              tldr: "Next sprint puts the pricing page and the search fix first. Reports move to the sprint after.",
              decisions: ["Pricing page and search fix come first", "Move reports to the next sprint"],
              actions: ["Sam to split the pricing page into two tasks", "Tom to write the search fix plan"],
              questions: ["Is there enough design time for reports?"]),
        Entry(title: "1:1 with Sam", pc: false, attendees: ["Sam Rivera"],
              tldr: "Sam wants to lead the next customer launch and needs more time with the sales team.",
              decisions: ["Sam leads the Acme launch"],
              actions: ["Set up a weekly call between Sam and sales", "Share the launch checklist with Sam"],
              questions: []),
        Entry(title: "Retro", pc: true, attendees: team,
              tldr: "Releases went well. Reviews took too long, so the team will keep pull requests smaller.",
              decisions: ["Keep pull requests under 400 lines", "Review within one working day"],
              actions: ["Priya to add the size check to CI"],
              questions: ["Do we need a second reviewer for payment code?"]),
        Entry(title: "Partner sync: Northwind", pc: false, attendees: ["Ann Lee", "Priya Nair"],
              tldr: "Northwind can start the joint pilot in January if the data sharing terms are signed this month.",
              decisions: ["Aim for a January pilot start"],
              actions: ["Ann to send the data sharing terms to legal"],
              questions: ["Who owns support during the pilot?"]),
        Entry(title: "Roadmap", pc: false, attendees: team,
              tldr: "The first quarter focuses on team accounts and faster search. Mobile editing waits until spring.",
              decisions: ["Team accounts and search lead the first quarter", "Mobile editing moves to spring"],
              actions: ["Sam to draft the roadmap post", "Tom to estimate team accounts"],
              questions: ["Do we announce team accounts before they are ready?"]),
        Entry(title: "Hiring panel", pc: true, attendees: ["Ann Lee", "Tom Webb"],
              tldr: "Two finalists for the senior designer role. Both get a paid design exercise.",
              decisions: ["Move both finalists to the design exercise"],
              actions: ["Send feedback on the two finalists", "Ann to schedule the exercise reviews"],
              questions: ["Can we make an offer before the holidays?"]),
        Entry(title: "Board prep", pc: false, attendees: ["Sam Rivera", "Priya Nair"],
              tldr: "The board deck leads with revenue growth and the Acme renewal. The hiring plan goes in the appendix.",
              decisions: ["Lead with revenue growth", "Put the hiring plan in the appendix"],
              actions: ["Priya to update the revenue chart", "Sam to write the Acme slide"],
              questions: ["Do we share the pricing change with the board now?"]),
        Entry(title: "Weekly metrics", pc: false, attendees: team,
              tldr: "Sign-ups are up 12% this week. Trial to paid is flat, so the team will look at the trial emails.",
              decisions: ["Review the trial email sequence"],
              actions: ["Tom to pull trial conversion by source"],
              questions: ["Is the drop on mobile real or a tracking gap?"]),
        Entry(title: "Onboarding: new support hire", pc: true, attendees: ["Ann Lee"],
              tldr: "Jordan starts on support next week. The first week is shadowing and the help center.",
              decisions: ["Jordan shadows Ann for the first week"],
              actions: ["Ann to set up Jordan's accounts", "Share the support playbook with Jordan"],
              questions: []),
    ]

    static func meetings(now: Int64, minute: Int64) -> [PhoneMeeting] {
        let day: Int64 = 86_400_000
        return entries.enumerated().map { i, e in
            let start = now - Int64(i) * 5 * 3_600_000 - Int64(i / 3) * day / 2
            return PhoneMeeting(
                id: Int64(i + 1), deviceId: e.pc ? "demo-mac-b" : "demo-mac-a", startUnixMs: start, endUnixMs: start + 30 * minute,
                title: e.title, attendees: e.attendees, summaryTldr: e.tldr, summaryDecisions: e.decisions,
                summaryActionItems: e.actions, summaryOpenQuestions: e.questions,
                alsoRecorded: i == 4 ? [PhoneMeetingCopy(id: 99, deviceId: "demo-mac-b", title: e.title)] : nil
            )
        }
    }

    static func actionItems(meetingId: Int64) -> [PhoneActionItem] {
        guard meetingId >= 1, Int(meetingId) <= entries.count else { return [] }
        return entries[Int(meetingId) - 1].actions.enumerated().map { i, text in
            PhoneActionItem(id: Int64(i + 1), text: text, completed: i == 0, orderIndex: Int64(i))
        }
    }

    private static let transcript: [(String, String)] = [
        ("Speaker 1", "Thanks for making time. We've looked at the new pricing and mostly it works for us."),
        ("Me", "Great. What's the part that doesn't?"),
        ("Speaker 1", "The annual discount. Going from 15 to 10 percent is hard to take to finance."),
        ("Speaker 2", "We sign for three years at a time, so that discount matters a lot."),
        ("Me", "That's fair. We can keep 15 percent on annual plans."),
        ("Speaker 1", "That would help. When does the change take effect?"),
        ("Me", "We plan to ship it on Friday. Sam is updating the pricing page this week."),
        ("Speaker 2", "And our current seats stay at the old price until renewal?"),
        ("Me", "That's the one thing we haven't decided. I'll come back to you on it."),
        ("Speaker 1", "OK. Can your support team answer questions from our admins?"),
        ("Me", "Yes, Ann is briefing support on Thursday, before the change goes out."),
        ("Speaker 1", "Perfect. Send us the revised tier table and we'll review it."),
    ]

    static func transcriptPage(meetingId: Int64, offset: Int, limit: Int) -> PhoneTranscriptPage {
        guard meetingId == 1 else { return PhoneTranscriptPage(segments: [], total: 0) }
        let all = transcript.enumerated().map { i, line in
            PhoneTranscriptSegment(id: Int64(i), startCs: Int64(i) * 1_400, speakerLabel: line.0, text: line.1)
        }
        return PhoneTranscriptPage(segments: Array(all.dropFirst(offset).prefix(limit)), total: all.count)
    }

    /// Today's next meeting: not the Acme call, which is already recorded today.
    static let nextTitle = "Acme contract review"

    static let briefText = "Four meetings today. The Acme pricing call is the one that matters: Priya wants the revised tier table, and support hasn't been briefed yet. Two follow-ups from yesterday are still open."

    /// 7:00 and 7:05 this morning: a morning brief, not one stamped late in the day.
    private static func thisMorning(_ minuteOfDay: Int64, startOfToday: Int64, now: Int64) -> Int64 {
        min(startOfToday + minuteOfDay * 60_000, now)
    }

    static func routineRuns(now: Int64, minute: Int64, startOfToday: Int64) -> [PhoneRoutineRun] {
        [
            PhoneRoutineRun(id: 1, routineName: "Daily Brief", ranAtUnixMs: thisMorning(7 * 60, startOfToday: startOfToday, now: now), status: "success",
                            outputSummary: briefText, originDeviceId: "demo-mac-a"),
            PhoneRoutineRun(id: 2, routineName: "Meeting Prep", ranAtUnixMs: thisMorning(7 * 60 + 5, startOfToday: startOfToday, now: now), status: "success",
                            outputSummary: "Prepared 2 meetings.", originDeviceId: nil),
            PhoneRoutineRun(id: 3, routineName: "Inbox triage", ranAtUnixMs: now - 3 * 3_600_000, status: "success",
                            outputSummary: "Found 3 emails that need a reply today.", originDeviceId: "demo-mac-a"),
            PhoneRoutineRun(id: 4, routineName: "Daily Brief", ranAtUnixMs: thisMorning(7 * 60, startOfToday: startOfToday, now: now) - 86_400_000, status: "success",
                            outputSummary: "Two meetings yesterday. The hiring panel picked two finalists.", originDeviceId: "demo-mac-a"),
        ]
    }

    static func askTurns(now: Int64) -> [AskTurn] {
        let line = "claude-sonnet · your key"
        let call = CitationCard(kind: "transcript", id: 1, title: "Customer call: Acme pricing", subtitle: "Meeting",
                                tsUnixMs: now - 3_600_000, meetingId: 1, deviceId: "demo-mac-a", found: true)
        return [
            AskTurn(question: "What did we decide about Acme pricing?",
                    answer: "You agreed to ship the pricing change on Friday and keep the annual discount at 15%.\n\nOne thing is still open: whether existing customers keep their current price. Sam owes the updated pricing page, and Ann is briefing support.",
                    state: .done,
                    citations: [
                        call,
                        CitationCard(kind: "capture", id: 7, title: "Pricing v3.xlsx", subtitle: "Screen",
                                     tsUnixMs: now - 2 * 86_400_000, meetingId: nil, deviceId: "demo-mac-b", found: true),
                    ], modelLine: line),
            AskTurn(question: "When is support being briefed?",
                    answer: "Ann is briefing support on Thursday, the day before the pricing change ships.",
                    state: .done, citations: [call], modelLine: line),
        ]
    }
}
#endif
