import Foundation

/// What Today's selector shows. The raw values are the demo launch argument's.
enum Look: String, CaseIterable {
    case today, tomorrow, thisWeek, nextWeek
}

/// A coming meeting as a look-ahead view shows it.
struct LookMeeting: Identifiable, Equatable {
    /// Start second and title: what makes two rows one meeting, so it is unique within a day.
    let id: String
    let event: PhoneCalendarEvent
    let prep: PhoneMeetingPrep?
    let last: PhoneLastRecording?
}

/// One day heading and its meetings, soonest first.
struct LookDay: Identifiable, Equatable {
    let date: Date
    let meetings: [LookMeeting]
    var id: Date { date }
}

/// A look-ahead view as read for `look` when the day was `today`.
struct Ahead: Equatable {
    let look: Look
    let today: Date
    let days: [LookDay]
}

/// The days behind each view; the twin of Android's `LookAhead.kt`. A day is the `Date` it starts at.
/// Weeks run Monday to Sunday whatever the calendar's `firstWeekday` says, and everything counts calendar
/// days in local time, never steps of 24 hours, so a clock change moves no meeting to another day.
enum LookAhead {
    /// `.thisWeek` is the days after tomorrow up to Sunday, so it can be empty.
    static func days(_ look: Look, today: Date, calendar: Calendar) -> [Date] {
        let start = calendar.startOfDay(for: today)
        func day(_ offset: Int) -> Date { calendar.startOfDay(for: calendar.date(byAdding: .day, value: offset, to: start) ?? start) }
        func through(_ first: Int, _ last: Int) -> [Date] { first <= last ? (first...last).map(day) : [] }
        // Weekday 1 is Sunday.
        let toSunday = (8 - calendar.component(.weekday, from: start)) % 7
        switch look {
        case .today: return [start]
        case .tomorrow: return [day(1)]
        case .thisWeek: return through(2, toSunday)
        case .nextWeek: return through(toSunday + 1, toSunday + 7)
        }
    }

    /// The views to offer: those with at least one day.
    static func visible(today: Date, calendar: Calendar) -> [Look] {
        Look.allCases.filter { !days($0, today: today, calendar: calendar).isEmpty }
    }

    /// "This week" runs out as the week does; a selection that is no longer offered shows Today.
    static func effective(_ selected: Look, today: Date, calendar: Calendar) -> Look {
        days(selected, today: today, calendar: calendar).isEmpty ? .today : selected
    }

    /// The days that get a heading: every weekday, and a weekend day only when it has a meeting.
    static func shown(_ days: [Date], byDay: [Date: [PhoneCalendarEvent]], calendar: Calendar) -> [Date] {
        days.filter { day in
            let weekday = calendar.component(.weekday, from: day)
            return (weekday != 1 && weekday != 7) || !(byDay[day] ?? []).isEmpty
        }
    }

    /// `day` as `[from, until)` milliseconds: its start and the next day's, 23 to 25 hours apart.
    static func bounds(_ day: Date, calendar: Calendar) -> (from: Int64, until: Int64) {
        let start = calendar.startOfDay(for: day)
        let next = calendar.startOfDay(for: calendar.date(byAdding: .day, value: 1, to: start) ?? start)
        return (Int64(start.timeIntervalSince1970 * 1000), Int64(next.timeIntervalSince1970 * 1000))
    }

    /// What an empty stretch says. Past tomorrow a computer may not have sent the day yet, so it is never
    /// called free. Tomorrow is, including a weekend one that gets no heading.
    static func emptyLine(_ look: Look) -> String {
        look == .tomorrow ? String(localized: "No meetings") : String(localized: "No meetings synced for this day.")
    }

    /// The date in "Last time": the year shows only when it is not the current one.
    static func lastTimeDay(_ unixMs: Int64, now: Date, calendar: Calendar) -> String {
        let date = Date(timeIntervalSince1970: Double(unixMs) / 1000)
        var style = Date.FormatStyle(calendar: calendar, timeZone: calendar.timeZone).month(.abbreviated).day()
        if !calendar.isDate(date, equalTo: now, toGranularity: .year) { style = style.year() }
        return date.formatted(style)
    }
}
