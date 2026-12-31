//! Which owed items count on Home and which wait under "To review" (issue 1403). The rules
//! are here once: the topic page, the Topics list, Home and the phones all use [`assess`].
//!
//! An open item of an active topic counts when the person confirmed or edited it, when it has
//! a due date, or when it came from a meeting. Near-identical items count once.

use std::cmp::Reverse;

use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};

/// A due date from today to this many days ahead is due soon.
const DUE_SOON_DAYS: u64 = 3;

/// What an open item's due date says. It describes the date alone: an item that is not
/// counted can be `Overdue`, and must not color its topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DueState {
    Overdue,
    DueSoon,
    Later,
    /// Read from the screen and never confirmed or edited: never overdue or due soon.
    Check,
    /// No date (or not a date), or the item is not open.
    None,
}

impl DueState {
    /// As it is serialized.
    pub fn code(self) -> &'static str {
        match self {
            DueState::Overdue => "overdue",
            DueState::DueSoon => "due_soon",
            DueState::Later => "later",
            DueState::Check => "check",
            DueState::None => "none",
        }
    }
}

/// A due date that needs no check: overdue, due soon or later.
pub(crate) fn date_state(due: NaiveDate, today: NaiveDate) -> DueState {
    if due < today {
        DueState::Overdue
    } else if due <= today + Days::new(DUE_SOON_DAYS) {
        DueState::DueSoon
    } else {
        DueState::Later
    }
}

/// One step, as the rules read it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OwedItem<'a> {
    pub text: &'a str,
    /// `mine` or `owed`.
    pub direction: &'a str,
    /// `open`; anything else (done, dismissed) is closed.
    pub status: &'a str,
    pub source_kind: &'a str,
    pub due_date: Option<&'a str>,
    pub confirmed: bool,
    /// `origin = 'user'`: the person edited it.
    pub edited: bool,
    pub asked_at_unix_ms: i64,
    /// For a closed step, about when it was closed.
    pub updated_at_unix_ms: i64,
}

impl OwedItem<'_> {
    fn open(&self) -> bool {
        self.status == "open"
    }

    /// The person vouched for it.
    fn vouched(&self) -> bool {
        self.confirmed || self.edited
    }

    fn due(&self) -> Option<NaiveDate> {
        self.due_date?.parse().ok()
    }

    fn due_state(&self, today: NaiveDate) -> DueState {
        match self.due() {
            Some(_) if !self.open() => DueState::None,
            Some(_) if self.source_kind == "episode" && !self.vouched() => DueState::Check,
            Some(d) => date_state(d, today),
            None => DueState::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Assessed {
    /// An open item that counts. An open item that does not is "To review", or "Older" when
    /// the topic is stale.
    pub counted: bool,
    pub due_state: DueState,
}

/// Applies the rules to all of one topic's steps, dismissed ones included and hidden ones
/// (bulk mail) left out. `active`: the topic is not stale. One result per item, in order.
pub(crate) fn assess(items: &[OwedItem<'_>], active: bool, today: NaiveDate) -> Vec<Assessed> {
    let mut out: Vec<Assessed> = items
        .iter()
        .map(|i| Assessed { counted: false, due_state: i.due_state(today) })
        .collect();
    if !active {
        return out;
    }
    let mut order: Vec<usize> = (0..items.len())
        .filter(|&n| {
            let i = &items[n];
            i.open() && (i.vouched() || i.due().is_some() || i.source_kind == "meeting")
        })
        .collect();
    if order.is_empty() {
        return out;
    }
    // The copy to keep comes first: vouched for, then dated (a date still to check is worth
    // less than a trusted one), then from a meeting, then the newest.
    order.sort_by_key(|&n| {
        let i = &items[n];
        let dated = match out[n].due_state {
            DueState::None => 0,
            DueState::Check => 1,
            _ => 2,
        };
        Reverse((i.vouched(), dated, i.source_kind == "meeting", i.asked_at_unix_ms, Reverse(n)))
    });
    let words: Vec<Words> = items.iter().map(|i| Words::of(i.text)).collect();
    let same = |a: usize, b: usize| {
        items[a].direction == items[b].direction && words[a].nearly_same(&words[b])
    };
    let closed: Vec<usize> = (0..items.len()).filter(|&n| !items[n].open()).collect();
    let mut kept: Vec<usize> = Vec::new();
    for n in order {
        let i = &items[n];
        let silenced = closed.iter().any(|&c| {
            let closed_at = items[c].updated_at_unix_ms;
            i.asked_at_unix_ms <= closed_at
                // Confirming or editing the copy afterwards says it is still open.
                && !(i.vouched() && i.updated_at_unix_ms > closed_at)
                && same(n, c)
        });
        if !silenced && !kept.iter().any(|&k| same(n, k)) {
            out[n].counted = true;
            kept.push(n);
        }
    }
    out
}

/// A step's words, sorted: lower case, no punctuation. A word with a digit is a number.
struct Words {
    plain: Vec<String>,
    numbers: Vec<String>,
}

impl Words {
    fn of(text: &str) -> Words {
        // "don't" stays one word.
        let text = text.to_lowercase().replace(['\'', '\u{2019}'], "");
        let (mut numbers, mut plain): (Vec<String>, Vec<String>) = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .partition(|w| w.contains(|c: char| c.is_numeric()));
        numbers.sort_unstable();
        plain.sort_unstable();
        Words { plain, numbers }
    }

    /// Identical numbers, and at least 8 in 10 of the longer one's words shared.
    fn nearly_same(&self, other: &Words) -> bool {
        let n = self.numbers.len();
        let longer = n + self.plain.len().max(other.plain.len());
        let enough = |shared: usize| shared * 10 >= longer * 8;
        longer > 0
            && self.numbers == other.numbers
            && enough(n + self.plain.len().min(other.plain.len()))
            && enough(n + shared(&self.plain, &other.plain))
    }
}

/// How many words two sorted lists share, a repeated word as often as both have it.
fn shared(a: &[String], b: &[String]) -> usize {
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => (i, j, n) = (i + 1, j + 1, n + 1),
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 100 * DAY;

    fn today() -> NaiveDate {
        "2026-11-08".parse().unwrap()
    }

    fn item(text: &str) -> OwedItem<'_> {
        OwedItem {
            text,
            direction: "mine",
            status: "open",
            source_kind: "email",
            due_date: None,
            confirmed: false,
            edited: false,
            asked_at_unix_ms: NOW - DAY,
            updated_at_unix_ms: NOW - DAY,
        }
    }

    fn counted(items: &[OwedItem<'_>]) -> Vec<bool> {
        assess(items, true, today()).iter().map(|a| a.counted).collect()
    }

    fn state(i: OwedItem<'_>) -> DueState {
        assess(&[i], true, today())[0].due_state
    }

    #[test]
    fn four_ways_to_count_and_each_source_kind() {
        let i = item("Send the SOW");
        for kind in ["email", "episode", "capture", "calendar_event", "snapshot"] {
            let i = OwedItem { source_kind: kind, ..i };
            assert_eq!(counted(&[i]), [false], "{kind}: nothing vouches for it");
            assert_eq!(counted(&[OwedItem { confirmed: true, ..i }]), [true], "{kind}");
            assert_eq!(counted(&[OwedItem { edited: true, ..i }]), [true], "{kind}");
            assert_eq!(counted(&[OwedItem { due_date: Some("2026-11-20"), ..i }]), [true], "{kind}");
        }
        let meeting = OwedItem { source_kind: "meeting", ..i };
        assert_eq!(counted(&[meeting]), [true]);
        assert_eq!(counted(&[OwedItem { direction: "owed", ..meeting }]), [true]);
        assert_eq!(counted(&[OwedItem { status: "done", ..meeting }]), [false]);
        assert_eq!(counted(&[OwedItem { status: "dismissed", ..meeting }]), [false]);
        assert_eq!(counted(&[OwedItem { due_date: Some("soon"), ..i }]), [false], "not a date");
    }

    #[test]
    fn nothing_counts_on_a_stale_topic() {
        let i = OwedItem { confirmed: true, due_date: Some("2026-11-01"), ..item("Send the SOW") };
        assert!(!assess(&[i], false, today())[0].counted);
    }

    #[test]
    fn due_state_boundaries() {
        let on = |d| state(OwedItem { due_date: Some(d), ..item("Send the SOW") });
        assert_eq!(on("2026-11-07"), DueState::Overdue);
        assert_eq!(on("2026-11-08"), DueState::DueSoon);
        assert_eq!(on("2026-11-11"), DueState::DueSoon);
        assert_eq!(on("2026-11-12"), DueState::Later);
        assert_eq!(on("Friday"), DueState::None);
        assert_eq!(state(item("Send the SOW")), DueState::None);
        let done = OwedItem { status: "done", due_date: Some("2026-11-07"), ..item("Send the SOW") };
        assert_eq!(state(done), DueState::None);
    }

    #[test]
    fn an_unconfirmed_screen_date_counts_but_is_only_to_check() {
        let i = OwedItem {
            source_kind: "episode",
            due_date: Some("2026-11-01"),
            ..item("Send the SOW")
        };
        assert_eq!(
            assess(&[i], true, today()),
            [Assessed { counted: true, due_state: DueState::Check }]
        );
        assert_eq!(state(OwedItem { confirmed: true, ..i }), DueState::Overdue);
        assert_eq!(state(OwedItem { edited: true, ..i }), DueState::Overdue);
        assert_eq!(state(OwedItem { source_kind: "meeting", ..i }), DueState::Overdue);
    }

    #[test]
    fn near_duplicates_on_each_side_of_the_threshold() {
        let same = |a: &str, b: &str| Words::of(a).nearly_same(&Words::of(b));
        let ten = "one two three four five six seven eight nine ten";
        assert!(same(ten, "one two three four five six seven eight nope nah"), "8 of 10");
        assert!(!same(ten, "one two three four five six seven nope nah nay"), "7 of 10");
        assert!(same("Send the SOW to Dana.", "send the SOW, to Dana!"));
        assert!(same("Don't send it", "don\u{2019}t send it"));
        // Of the longer one's words: a short item is not a copy of a long one that holds it.
        assert!(!same("Send the SOW", "Send the SOW and the signed contract to Dana"));
        // A repeated word counts as often as both have it.
        assert!(!same("very very very very good", "very good plan for them"));
        assert!(!same("...", "!!!"), "no words");
        // Languages without spaces: only the same sentence.
        assert!(same("見積書を送る。", "見積書を送る"));
        assert!(!same("見積書を送る", "契約書を送る"));
    }

    #[test]
    fn numbers_must_be_identical() {
        let same = |a: &str, b: &str| Words::of(a).nearly_same(&Words::of(b));
        assert!(!same(
            "Send Dana the signed copy of invoice 1041 before the call",
            "Send Dana the signed copy of invoice 1042 before the call"
        ));
        assert!(!same("Review the Q3 plan with the whole team", "Review the Q4 plan with the whole team"));
        assert!(!same("Pay the $1.50 fee for the new card today", "Pay the $150 fee for the new card today"));
        assert!(!same(
            "Send the plan to Dana and Lee for the review",
            "Send the plan to Dana and Lee for the 2 review"
        ));
        assert!(same("Pay invoice 1041 for Dana", "pay invoice #1041 for Dana."));
    }

    #[test]
    fn once_each_keeps_the_best_copy() {
        let old = NOW - 9 * DAY;
        let meeting = OwedItem { source_kind: "meeting", ..item("Send the SOW to Dana") };
        let older = OwedItem { asked_at_unix_ms: old, ..meeting };
        assert_eq!(counted(&[older, meeting]), [false, true], "newest");
        let dated = OwedItem { source_kind: "email", due_date: Some("2026-11-20"), ..older };
        assert_eq!(counted(&[meeting, dated]), [false, true], "dated before a meeting");
        let dated_meeting = OwedItem { source_kind: "meeting", ..dated };
        let dated_new = OwedItem { asked_at_unix_ms: NOW, ..dated };
        assert_eq!(counted(&[dated_new, dated_meeting]), [false, true], "then the meeting");
        let confirmed = OwedItem { confirmed: true, ..item("send the SOW to Dana") };
        assert_eq!(counted(&[dated, confirmed]), [false, true], "confirmed before dated");
        // A newer screen copy whose date is still to check does not hide a trusted date.
        let screen = OwedItem { source_kind: "episode", due_date: Some("2026-11-01"), ..dated_new };
        assert_eq!(counted(&[screen, dated]), [false, true]);
        assert_eq!(counted(&[screen, meeting]), [true, false], "but is a date");
        // The other direction, and a different number, are other items.
        assert_eq!(counted(&[meeting, OwedItem { direction: "owed", ..meeting }]), [true, true]);
        let inv = |t| OwedItem { source_kind: "meeting", ..item(t) };
        assert_eq!(counted(&[inv("Pay invoice 7"), inv("Pay invoice 8")]), [true, true]);
        // Equal in every way: exactly one, the first.
        assert_eq!(counted(&[meeting, meeting, meeting]), [true, false, false]);
    }

    #[test]
    fn a_closed_item_silences_the_copies_asked_before_it_closed() {
        let open = OwedItem { source_kind: "meeting", ..item("Send the SOW to Dana") };
        for status in ["done", "dismissed"] {
            let closed = OwedItem { status, updated_at_unix_ms: NOW, ..item("send the SOW to Dana") };
            assert_eq!(counted(&[open, closed]), [false, false], "{status}");
            let at = OwedItem { asked_at_unix_ms: NOW, updated_at_unix_ms: NOW, ..open };
            assert_eq!(counted(&[at, closed]), [false, false], "{status}: at the same moment");
            let again = OwedItem { asked_at_unix_ms: NOW + 1, updated_at_unix_ms: NOW + 1, ..open };
            assert_eq!(counted(&[again, closed]), [true, false], "{status}: asked again later");
            let owed = OwedItem { direction: "owed", ..open };
            assert_eq!(counted(&[owed, closed]), [true, false], "{status}: other direction");
            // Confirmed before it closed says nothing about now; confirmed after does.
            let vouched = OwedItem { confirmed: true, ..open };
            assert_eq!(counted(&[vouched, closed]), [false, false], "{status}");
            let after = OwedItem { updated_at_unix_ms: NOW + 1, ..vouched };
            assert_eq!(counted(&[after, closed]), [true, false], "{status}: confirmed since");
        }
    }

    #[test]
    fn a_large_topic_is_quick_and_order_does_not_matter() {
        let texts: Vec<String> = (0..600).map(|n| format!("Send file {} to Dana today", n / 2)).collect();
        let items: Vec<OwedItem> = texts
            .iter()
            .enumerate()
            .map(|(n, t)| OwedItem { source_kind: "meeting", asked_at_unix_ms: n as i64, ..item(t) })
            .collect();
        let forward = counted(&items);
        assert_eq!(forward.iter().filter(|c| **c).count(), 300);
        let mut back = items.clone();
        back.reverse();
        let mut reversed = counted(&back);
        reversed.reverse();
        assert_eq!(forward, reversed);
    }

    #[test]
    fn codes_match_the_json() {
        use DueState::*;
        for s in [Overdue, DueSoon, Later, Check, None] {
            assert_eq!(serde_json::to_value(s).unwrap(), s.code());
        }
    }
}
