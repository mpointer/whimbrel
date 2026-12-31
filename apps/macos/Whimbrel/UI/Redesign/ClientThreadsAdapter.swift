import Foundation
import WhimbrelUI

/// The core's client threads read (`ClientThreadsSource`) to the `WClientThreadsModel` the WhimbrelUI Clients tab draws. The
/// core returns codes and numbers; every word is written here, from the string catalog. Pure: the same read, moment and
/// calendar always give the same model.
enum ClientThreadsAdapter {
    // MARK: Kept on this Mac, not synced

    static let lastTabKey = "home.lastTab"
    static let pinnedKey = "home.clientThreads.pinned"

    /// The tab Home opens on: the one used last, and Clients the first time.
    static func lastTab(_ defaults: UserDefaults = .standard) -> WHomeTab {
        defaults.string(forKey: lastTabKey).flatMap(WHomeTab.init(rawValue:)) ?? .clients
    }

    static func pinned(_ defaults: UserDefaults = .standard) -> Set<String> {
        Set(defaults.stringArray(forKey: pinnedKey) ?? [])
    }

    /// Pins the topic with this key, or lets it go again.
    static func togglePin(_ key: String, defaults: UserDefaults = .standard) -> Set<String> {
        var keys = pinned(defaults)
        if keys.contains(key) { keys.remove(key) } else { keys.insert(key) }
        defaults.set(keys.sorted(), forKey: pinnedKey)
        return keys
    }

    /// The sections of Home the person closed, on this computer only. Not synced.
    static let closedSectionsKey = "home.closedSections"

    static func closedSections(_ defaults: UserDefaults = .standard) -> Set<String> {
        Set(defaults.stringArray(forKey: closedSectionsKey) ?? [])
    }

    /// Closes the section with this id, or opens it again.
    static func toggleSection(_ id: String, defaults: UserDefaults = .standard) -> Set<String> {
        var ids = closedSections(defaults)
        if ids.contains(id) { ids.remove(id) } else { ids.insert(id) }
        defaults.set(ids.sorted(), forKey: closedSectionsKey)
        return ids
    }

    /// Today's sections with headers that collapse them, closed where the person closed them.
    static func collapsing(_ model: WHomeModel, closed: Set<String>) -> WHomeModel {
        var m = model
        m.sections = m.sections.map { $0.collapsing(closed: closed) }
        return m
    }

    // MARK: Codes

    /// A status the app does not know draws as on track: never red or amber by mistake.
    static func status(_ code: String) -> WThreadStatus {
        switch code {
        case "overdue": return .overdue
        case "due_soon": return .dueSoon
        case "waiting": return .waiting
        case "quiet": return .quiet
        default: return .onTrack
        }
    }

    /// Nil for a kind of mark this build does not know: it is left out, not drawn as something else.
    static func markKind(_ code: String) -> WThreadMarkKind? {
        switch code {
        case "meeting": return .meeting
        case "screen_work": return .screenWork
        case "email": return .email
        case "note": return .note
        case "next_meeting": return .nextMeeting
        case "due": return .due
        default: return nil
        }
    }

    static func tone(_ code: String?) -> WThreadTone? {
        switch code {
        case "overdue": return .overdue
        case "due_soon": return .dueSoon
        case "later": return .later
        default: return nil
        }
    }

    // MARK: Days

    /// The core's dates are Gregorian whatever calendar the Mac is set to (Buddhist, Japanese), in the same time zone.
    static func gregorian(_ calendar: Calendar) -> Calendar {
        var g = Calendar(identifier: .gregorian)
        g.timeZone = calendar.timeZone
        return g
    }

    /// A "YYYY-MM-DD" local date as the start of that day.
    static func date(_ day: String, calendar: Calendar) -> Date? {
        let parts = day.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3 else { return nil }
        return gregorian(calendar).date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2]))
    }

    /// Whole days from today to that day: negative is the past.
    static func dayOffset(_ day: Date, now: Date, calendar: Calendar) -> Int {
        calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: day)).day ?? 0
    }

    /// "Today", or "Wed, Jan 6".
    static func dayText(_ day: Date, now: Date, calendar: Calendar) -> String {
        if calendar.isDate(day, inSameDayAs: now) { return String(localized: "Today") }
        var style = Date.FormatStyle().weekday(.abbreviated).month(.abbreviated).day()
        style.calendar = calendar
        style.timeZone = calendar.timeZone
        if let locale = calendar.locale { style.locale = locale }
        return day.formatted(style)
    }

    /// "Fri": the day a row is due, in its status words.
    static func weekdayText(_ day: Date, calendar: Calendar) -> String {
        var style = Date.FormatStyle().weekday(.abbreviated)
        style.calendar = calendar
        style.timeZone = calendar.timeZone
        if let locale = calendar.locale { style.locale = locale }
        return day.formatted(style)
    }

    // MARK: Words

    static func markKindTitle(_ kind: WThreadMarkKind) -> String {
        switch kind {
        case .meeting: return String(localized: "Meeting")
        case .screenWork: return String(localized: "Screen work", comment: "Client threads on Home: the name of the mark for work Whimbrel saw on screen.")
        case .email: return String(localized: "Email")
        case .note: return String(localized: "Note")
        case .nextMeeting: return String(localized: "Coming meeting", comment: "Client threads on Home: the name of the mark for a meeting that is still to come.")
        case .due: return String(localized: "Due")
        }
    }

    /// The word under a row's name. A topic of the customer kind is called by the chosen word when that word is a name
    /// for a customer, and "Customer" otherwise.
    static func kindLabel(_ kind: String?, word: WorkWord = .stored) -> String? {
        switch kind {
        case "customer": return word.customerKindLabel
        case "product": return String(localized: "Product")
        case "project": return String(localized: "Project")
        case "subject": return String(localized: "Subject")
        default: return nil
        }
    }

    static func overdueText(_ count: Int64) -> String {
        String(localized: "\(count) overdue", comment: "Client threads on Home: how many things a client is owed that are past their date. The placeholder is the number.")
    }

    static func statusText(_ row: CoreThreadRow, status: WThreadStatus, now: Date, calendar: Calendar) -> String {
        switch status {
        case .overdue: return overdueText(max(1, row.overdue))
        case .dueSoon:
            guard let due = row.dueDate.flatMap({ date($0, calendar: calendar) }) else { return String(localized: "Due") }
            return String(localized: "Due \(weekdayText(due, calendar: calendar))")
        case .waiting: return String(localized: "Waiting on them")
        case .onTrack: return String(localized: "On track", comment: "Client threads on Home: a client with nothing late and nothing due soon.")
        case .quiet:
            if row.quietHereOnly {
                return String(localized: "Quiet on this computer", comment: "Client threads on Home: nothing has happened with this client on this computer for a while, but another computer may hold more.")
            }
            let days = row.quietDays ?? row.lastActivityUnixMs.map { last in
                Int64(dayOffset(now, now: Date(timeIntervalSince1970: Double(last) / 1000), calendar: calendar))
            } ?? 10
            return String(localized: "Quiet \(days) days", comment: "Client threads on Home: how many days nothing has happened with a client. The placeholder is the number of days.")
        }
    }

    static func markSpoken(kind: WThreadMarkKind, title: String, count: Int64, day: String) -> String {
        let name = markKindTitle(kind)
        if count > 1 {
            return String(localized: "\(name): \(count), \(day)", comment: "Client threads on Home, spoken and shown as help: several things of one kind on one day. The placeholders are the kind (Meeting, Screen work), how many, and the day.")
        }
        return String(localized: "\(name): \(title), \(day)", comment: "Client threads on Home, spoken and shown as help: one thing on one day. The placeholders are the kind (Meeting, Screen work), its title, and the day.")
    }

    /// The row as one sentence: "Acme Co. 1 overdue. You owe 2, owed to you 1. Next meeting Jan 13, 2027 at 2:00 PM."
    static func rowSpoken(_ row: CoreThreadRow, statusText: String, calendar: Calendar) -> String {
        var text = String(localized: "\(row.topic.name). \(statusText). You owe \(row.youOwe), owed to you \(row.owedToYou).", comment: "Client threads on Home, spoken: one client as a sentence. The placeholders are the client's name, its status words, how many things you owe and how many are owed to you.")
        if let next = row.nextMeeting {
            var style = Date.FormatStyle(date: .abbreviated, time: .shortened)
            style.calendar = calendar
            style.timeZone = calendar.timeZone
            if let locale = calendar.locale { style.locale = locale }
            let when = Date(timeIntervalSince1970: Double(next.startUnixMs) / 1000).formatted(style)
            text += " " + String(localized: "Next meeting \(when).", comment: "Client threads on Home, spoken after a client's sentence. The placeholder is a date and a time.")
        }
        return text
    }

    // MARK: Model

    static func mark(_ m: CoreThreadMark, now: Date, calendar: Calendar) -> WThreadMark? {
        guard let kind = markKind(m.kind), let day = date(m.day, calendar: calendar) else { return nil }
        return WThreadMark(
            id: m.day + ":" + m.kind, dayOffset: dayOffset(day, now: now, calendar: calendar), kind: kind, count: Int(max(1, m.count)),
            tone: kind == .due ? tone(m.tone) ?? .later : nil,
            spoken: markSpoken(kind: kind, title: m.title, count: m.count, day: dayText(day, now: now, calendar: calendar)),
            // A calendar event and an email have no page, so their marks only name them. A note opens by its id.
            opens: m.open != nil || (kind == .note && m.noteId != nil))
    }

    static func row(_ r: CoreThreadRow, pinned: Set<String>, now: Date, word: WorkWord = .stored, calendar: Calendar) -> WThreadRow {
        let status = status(r.status)
        let words = statusText(r, status: status, now: now, calendar: calendar)
        let isPinned = pinned.contains(r.topic.key)
        return WThreadRow(
            id: r.topic.key, name: r.topic.name, kindLabel: kindLabel(r.kind, word: word), status: status, statusText: words,
            marks: r.marks.compactMap { mark($0, now: now, calendar: calendar) }.sorted { $0.dayOffset < $1.dayOffset },
            spoken: rowSpoken(r, statusText: words, calendar: calendar), isPinned: isPinned,
            pinTitle: isPinned
                ? String(localized: "Unpin", comment: "Client threads on Home: the menu entry that lets a pinned client go back to its place in the list.")
                : String(localized: "Pin to top", comment: "Client threads on Home: the menu entry that keeps a client at the top of the list."),
            badge: r.excluded ? String(localized: "Not sent to hosted AI", comment: "Client threads on Home: beside the name of a client that is excluded from hosted AI models.") : nil)
    }

    // MARK: One client, opened

    static let noDateText = String(localized: "No date", comment: "Client threads on Home, an owed item: it has no date. Also the button that removes an item's date.")

    static func nextTitle(_ title: String) -> String {
        String(localized: "Next: \(title)", comment: "Client threads on Home: the next meeting today. The placeholder is the meeting's title.")
    }

    static func followupDoneName(_ text: String) -> String {
        String(localized: "Done, \(text)", comment: "Spoken name of the Done button on a follow-up. The placeholder is the follow-up.")
    }

    /// "Jan 13, 2027 at 2:00 PM".
    static func dateTimeText(ms: Int64, calendar: Calendar) -> String {
        var style = Date.FormatStyle(date: .abbreviated, time: .shortened)
        style.calendar = calendar
        style.timeZone = calendar.timeZone
        if let locale = calendar.locale { style.locale = locale }
        return Date(timeIntervalSince1970: Double(ms) / 1000).formatted(style)
    }

    /// One owed item. The core says how close its date is (`due_state`); the words are written here.
    static func item(_ i: CoreThreadItem, now: Date, calendar: Calendar) -> WThreadItem {
        let due = i.dueDate.flatMap { date($0, calendar: calendar) }
        var text = noDateText
        var tone: WThreadTone?
        var check: String?
        if let due, i.dueState != "none" {
            let day = dayText(due, now: now, calendar: calendar)
            let plain = i.direction == "owed"
                ? String(localized: "Expected \(day)", comment: "Client threads on Home, an item owed to you: the day it is expected. The placeholder is the day.")
                : String(localized: "Due \(day)")
            switch i.dueState {
            case "overdue":
                text = String(localized: "Overdue, was due \(day)", comment: "Client threads on Home, an owed item that is past its date. The placeholder is the day it was due.")
                tone = .overdue
            case "due_soon":
                text = plain
                tone = .dueSoon
            case "check":
                // Read from the screen and never confirmed: shown, never as overdue or due soon.
                text = plain
                check = String(localized: "Check date")
            default: text = plain
            }
        }
        return WThreadItem(id: i.key, text: i.text, dateText: text, tone: tone, checkDate: check, sourceTitle: i.sourceTitle, sourceOpens: i.open != nil, due: due)
    }

    /// The open row. `read` nil with `failed` false is the first load. `row` is the list's row for the same client.
    static func detail(
        key: String, row: CoreThreadRow, read: CoreClientThreadDetail?, failed: Bool, actionFailed: Bool, followups: [ClientFollowup],
        hasBrief: Bool, now: Date, word: WorkWord = .stored, calendar: Calendar = .current
    ) -> WThreadDetail {
        var d = WThreadDetail(id: key)
        d.youOweTitle = String(localized: "You owe")
        d.owedTitle = String(localized: "Owed to you")
        d.emptyText = String(localized: "Nothing open.", comment: "Client threads on Home, an opened client: nothing is owed in this direction.")
        d.followupsTitle = String(localized: "Follow-ups")
        d.openPageTitle = String(localized: "Open page", comment: "Client threads on Home, an opened client: opens the client's full page.")
        d.showOnlyTitle = word.showOnlyTitle(name: row.topic.name)
        d.doneTitle = String(localized: "Done")
        d.changeDateTitle = String(localized: "Change date")
        d.noDateTitle = noDateText
        d.confirmTitle = String(localized: "Confirm")
        d.dismissTitle = String(localized: "Dismiss")
        d.cancelTitle = String(localized: "Cancel")
        d.reasons = [
            WThreadReason(id: "not_mine", title: String(localized: "Not mine")),
            WThreadReason(id: "not_task", title: String(localized: "Not a task")),
        ]
        d.followups = followups.filter { $0.topicKey == key }.map {
            WThreadFollowup(id: String($0.id), text: $0.text, doneName: followupDoneName($0.text))
        }
        if actionFailed { d.actionError = String(localized: "Could not update that step.") }
        // The newest read of the row: the detail's own once it has landed.
        let r = read?.row ?? row
        if let next = r.nextMeeting {
            d.nextMeeting = nextTitle(next.title)
            d.nextWhen = dateTimeText(ms: next.startUnixMs, calendar: calendar)
            d.briefTitle = hasBrief ? String(localized: "Open brief") : nil
        }
        if let contact = r.lastContactUnixMs {
            let day = dayText(Date(timeIntervalSince1970: Double(contact) / 1000), now: now, calendar: calendar)
            d.lastContact = String(localized: "Last contact \(day)", comment: "Client threads on Home, an opened client: the day of the newest meeting or email. The placeholder is the day.")
        } else if let activity = r.lastActivityUnixMs {
            let day = dayText(Date(timeIntervalSince1970: Double(activity) / 1000), now: now, calendar: calendar)
            d.lastContact = String(localized: "Last activity \(day)", comment: "Client threads on Home, an opened client with no meeting or email: the day of the newest thing of any kind. The placeholder is the day.")
        }
        if r.toReview > 0 {
            d.toReview = String(localized: "\(r.toReview) more to review.", comment: "Client threads on Home, an opened client: how many more open items are on its page, not counted here. The placeholder is the number.")
        }
        guard let read else {
            d.load = failed ? .failed(title: word.loadError, help: "") : .loading
            return d
        }
        d.youOwe = read.youOwe.map { item($0, now: now, calendar: calendar) }
        d.owedToYou = read.owedToYou.map { item($0, now: now, calendar: calendar) }
        return d
    }

    /// The date a person picked, as the step action takes it: the local day, YYYY-MM-DD.
    static func dayCode(_ date: Date, calendar: Calendar = .current) -> String {
        let c = gregorian(calendar).dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0)
    }

    /// The step action that gives an item of the open row another date, or none. Nil when the item is not there.
    static func changeDate(itemKey: String, to date: Date?, in read: CoreClientThreadDetail?, calendar: Calendar = .current) -> TopicStepAction? {
        guard let item = read.flatMap({ $0.youOwe + $0.owedToYou })?.first(where: { $0.key == itemKey }) else { return nil }
        return .edit(text: item.text, dueDate: date.map { dayCode($0, calendar: calendar) })
    }

    /// What an item's source link opens.
    static func itemOpenTarget(itemKey: String, in read: CoreClientThreadDetail?) -> TopicOpenTarget? {
        read.flatMap { $0.youOwe + $0.owedToYou }?.first { $0.key == itemKey }?.open
    }

    // MARK: Follow-ups

    /// The follow-ups that leave Today: those whose meeting belongs to a client in the list. They show under that
    /// client. One whose meeting has no topic, or a topic that is not in the list, stays on Today.
    static func followupsUnderClients(_ followups: [ClientFollowup], rows: [CoreThreadRow]) -> Set<Int64> {
        let keys = Set(rows.map(\.topic.key))
        return Set(followups.filter { $0.topicKey.map(keys.contains) ?? false }.map(\.id))
    }

    // MARK: Show only this client

    static func filterChip(name: String) -> String {
        String(localized: "Only \(name). Show everyone", comment: "Home: the chip shown while Home is filtered to one client. Choosing it shows everyone again. The placeholder is the client's name.")
    }

    /// Today for one client: its meetings stay (by the topic of each event and meeting). What belongs to no client
    /// (approvals, open threads) and the follow-ups, which sit under their clients, are left out.
    static func today(_ content: TodayContent, only key: String) -> TodayContent {
        var c = content
        c.events = content.events.filter { content.topicsByEvent[$0.id]?.key == key }
        c.upcomingWeek = content.upcomingWeek.filter { content.topicsByEvent[$0.id]?.key == key }
        c.recentMeetings = content.recentMeetings.filter { content.topicsByMeeting[$0.id]?.key == key || $0.id == content.activeMeetingId }
        c.followups = []
        c.attentionThreads = []
        c.pendingApprovalCount = 0
        return c
    }

    /// Today's screen work for one client. Memory blocks have no topic, so the row's screen-work marks for today
    /// decide: a block stays when one of them falls inside it.
    static func blocks(_ blocks: [CoreDayBlock], row: CoreThreadRow, now: Date, calendar: Calendar = .current) -> [CoreDayBlock] {
        let today = dayCode(now, calendar: calendar)
        let times = row.marks.filter { $0.kind == "screen_work" && $0.day == today }.map(\.atUnixMs)
        return blocks.filter { block in times.contains { $0 >= block.startUnixMs && $0 <= block.endUnixMs } }
    }

    /// What is owed each way for one client, for the next meeting's line: "You owe 2, Owed to you 1".
    static func countsText(_ row: CoreThreadRow) -> String {
        [
            String(localized: "You owe \(row.youOwe)", comment: "Client threads on Home: how many things you owe a client. The placeholder is the number."),
            String(localized: "Owed to you \(row.owedToYou)", comment: "Client threads on Home: how many things a client owes you. The placeholder is the number."),
        ].joined(separator: ", ")
    }

    /// The next meeting's line at the top of the tab, from the meeting Today already shows as next. `eventRow` is the thread
    /// row whose next meeting is that event, when there is one.
    static func next(id: String, title: String, timeText: String, relative: String?, attendees: [String], startTitle: String?, briefTitle: String?, eventRow: CoreThreadRow?) -> WThreadsNext {
        let firstTwo = attendees.prefix(2).joined(separator: ", ")
        let extra = attendees.count - 2
        let people: String? = attendees.isEmpty ? nil
            : extra > 0 ? String(localized: "with \(firstTwo) +\(extra)", comment: "Client threads on Home, the next meeting: the first two people, then how many more. For example: with Dana, Lee +2.")
            : String(localized: "with \(firstTwo)", comment: "Client threads on Home, the next meeting: the one or two people in it. For example: with Dana, Lee.")
        return WThreadsNext(
            id: id, title: nextTitle(title),
            when: [timeText, relative].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", "),
            people: people, counts: eventRow.map(countsText),
            overdue: eventRow.flatMap { $0.overdue > 0 ? overdueText($0.overdue) : nil },
            startTitle: startTitle, briefTitle: briefTitle)
    }

    /// `notesOn` false leaves New note out.
    static func topBar(selection: WHomeTab, notesOn: Bool = false, word: WorkWord = .stored) -> WHomeTopBarModel {
        WHomeTopBarModel(
            selection: selection,
            clientsTitle: word.tabTitle,
            todayTitle: String(localized: "Today"),
            startRecordingTitle: String(localized: "Start recording"),
            askWindowTitle: String(localized: "Ask about this window"),
            newNoteTitle: notesOn ? newNoteTitle : nil)
    }

    static let newNoteTitle = String(localized: "New note")

    /// How many notes "Recent notes" lists.
    static let recentNotesShown = 5

    /// The notes edited last, newest first, for "Recent notes". Under "Show only this client", that client's notes alone.
    static func recentNotes(_ notes: [StoredNoteSummary], only: String? = nil, now: Date = Date(), calendar: Calendar = .current) -> [WRecentNote] {
        notes.filter { only == nil || $0.topicKeys.contains(only ?? "") }
            .sorted { $0.editedMs > $1.editedMs }
            .prefix(recentNotesShown)
            .map { note in
                WRecentNote(
                    id: note.id, title: note.title.isEmpty ? String(localized: "Note") : note.title,
                    dayText: dayText(Date(timeIntervalSince1970: Double(note.editedMs) / 1000), now: now, calendar: calendar))
            }
    }

    /// How many lines of today's work first use lists.
    static let firstUseWorkShown = 5

    /// What the person worked on today, for first use: today's meetings, then what Whimbrel saw on screen, each once.
    static func todayWork(meetings: [String], blocks: [CoreDayBlock]) -> [String] {
        var seen = Set<String>()
        let all = meetings + blocks.flatMap { $0.apps.flatMap(\.items) }
        return Array(all.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty && seen.insert($0).inserted }.prefix(firstUseWorkShown))
    }

    /// The Clients tab before there are named topics. Nil once the person has named one, or while nothing was read.
    static func firstUse(read: ClientThreadsSource.Read?, suggestions: [TopicSuggestion], todayWork: [String], failed: Bool = false) -> WThreadsFirstUse? {
        guard let read, read.threads.namedTopics == 0 else { return nil }
        var f = WThreadsFirstUse()
        f.intro = String(localized: "Name what you work on and it shows here.", comment: "Home, Clients tab, before any topic is named: the line over today's work and the suggested topics.")
        f.todayTitle = String(localized: "Today")
        f.todayWork = todayWork
        f.suggestedTitle = String(localized: "Suggested")
        f.suggestions = suggestions.prefix(ClientThreadsController.suggestionsShown).map { WThreadSuggestion(id: String($0.topicId), name: $0.name) }
        f.nameItTitle = String(localized: "Name it", comment: "Home, Clients tab, a suggested topic: makes it a named topic.")
        f.notThisTitle = String(localized: "Not this", comment: "Home, Clients tab, a suggested topic: it is not offered again.")
        f.startRecordingTitle = String(localized: "Start recording")
        if todayWork.isEmpty, suggestions.isEmpty {
            f.nothingSaved = String(localized: "Nothing saved yet.", comment: "Home, Clients tab, before anything was recorded or remembered: the one line over Start recording.")
        }
        f.actionError = failed ? String(localized: "Could not add that topic.") : nil
        return f
    }

    /// What a mark is, when it is a note: the note's id. A note mark has no `open`.
    static func noteToOpen(rowId: String, markId: String, in threads: CoreClientThreads) -> String? {
        guard let mark = threads.rows.first(where: { $0.topic.key == rowId })?.marks.first(where: { $0.day + ":" + $0.kind == markId }),
              mark.kind == "note" else { return nil }
        return mark.noteId
    }

    static var loadErrorTitle: String { WorkWord.stored.loadError }

    /// `read` nil with `failed` false is the first load: the tab draws its frame and the loading line.
    static func model(
        read: ClientThreadsSource.Read?, failed: Bool, pinned: Set<String>, next: WThreadsNext?, only: String? = nil,
        detail: WThreadDetail? = nil, notes: [StoredNoteSummary] = [], notesOn: Bool = true, closed: Set<String> = [], now: Date = Date(),
        word: WorkWord = .stored, calendar: Calendar = .current
    ) -> WClientThreadsModel {
        var m = WClientThreadsModel()
        m.closed = closed
        m.next = next
        if notesOn {
            m.recentNotesTitle = String(localized: "Recent notes", comment: "Home, Clients tab: heading of the short list of the notes edited last.")
            m.recentNotes = recentNotes(notes, only: only, now: read?.now ?? now, calendar: calendar)
            m.recentNotesCount = String(m.recentNotes.count)
        }
        m.heading = word.heading
        m.columnName = String(localized: "Name")
        m.columnLastWeek = String(localized: "Last week")
        m.columnToday = String(localized: "Today")
        m.columnNextWeek = String(localized: "Next week", comment: "Client threads on Home: column head over the seven days after today.")
        m.columnStatus = String(localized: "Status", comment: "Client threads on Home: column head over the words that say where each client stands.")
        m.showAllTitle = String(localized: "Show all", comment: "Client threads on Home: shows the clients beyond the first eight.")
        m.showLessTitle = String(localized: "Show less")
        // With notes off there are no note marks, so the key does not name one.
        m.key = WThreadMarkKind.allCases.filter { notesOn || $0 != .note }.map { WThreadKeyEntry(kind: $0, title: markKindTitle($0)) }
        guard let read else {
            m.load = failed ? .failed(title: word.loadError, help: "") : .loading
            return m
        }
        m.rows = WClientThreadsModel.pinnedFirst(read.threads.rows.map { row($0, pinned: pinned, now: read.now, word: word, calendar: calendar) })
        if !notesOn { m.rows = m.rows.map { $0.without(.note) } }
        // "Show only this client": that row alone, with the chip that shows everyone again.
        if let only, let kept = m.rows.first(where: { $0.id == only }) {
            m.rows = [kept]
            m.filterChip = filterChip(name: kept.name)
        }
        m.detail = detail.flatMap { open in m.rows.contains { $0.id == open.id } ? open : nil }
        m.openCount = String(localized: "\(read.threads.rows.count) open", comment: "Home: the count beside a section's heading. The placeholder is the number.")
        let overdue = read.threads.rows.reduce(Int64(0)) { $0 + $1.overdue }
        m.overdueCount = overdue > 0 ? overdueText(overdue) : nil
        return m
    }

    /// What a mark opens: the window and the value `openWindow` takes. Nil when the mark only names something.
    static func openTarget(rowId: String, markId: String, in threads: CoreClientThreads) -> TopicOpenTarget? {
        threads.rows.first { $0.topic.key == rowId }?.marks.first { $0.day + ":" + $0.kind == markId }?.open
    }
}
