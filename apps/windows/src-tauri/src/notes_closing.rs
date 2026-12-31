//! Notes and the window going away (issue 1402, Task 4). Closing the main window destroys its page, and Quit never asks it, so text
//! typed in the last second and a half, or a delete still inside its ten seconds of Undo, would be lost with it.
//!
//! The page says when it holds such work (`notes_unsaved`). A close or a quit then asks it to finish (`notes-save-now`)
//! and waits [`WAIT`] at most. (An update starts from a button on the page, which saves first by itself.) If the page says a note could not be saved, the window stays, with the text and the reason on it; the
//! next try goes through. A page that never answers does not keep the app open.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

use crate::app::MAIN_WINDOW;

pub const SAVE_NOW_EVENT: &str = "notes-save-now";
const WAIT: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Closing {
    unsaved: bool,
    /// The last request made; an answer to an earlier one is ignored.
    request: u64,
    answer: Option<bool>,
    waiting: bool,
}

struct Desk {
    state: Mutex<Closing>,
    changed: Condvar,
}

impl Desk {
    const fn new() -> Self {
        Desk { state: Mutex::new(Closing { unsaved: false, request: 0, answer: None, waiting: false }), changed: Condvar::new() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Closing> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set_unsaved(&self, unsaved: bool) {
        self.lock().unsaved = unsaved;
    }

    fn begin(&self) -> Begin {
        let mut s = self.lock();
        if s.waiting {
            return Begin::Already;
        }
        if !s.unsaved {
            return Begin::Nothing;
        }
        s.request += 1;
        s.answer = None;
        s.waiting = true;
        Begin::Ask(s.request)
    }

    fn answered(&self, request: u64, saved: bool) {
        let mut s = self.lock();
        if s.waiting && s.request == request {
            s.answer = Some(saved);
            self.changed.notify_all();
        }
    }

    /// Whether the window may go. Either way the next try is not held: the person has been told, or the page is not answering.
    fn wait(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        let mut s = self.lock();
        while s.answer.is_none() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = self.changed.wait_timeout(s, left).unwrap_or_else(|p| p.into_inner()).0;
        }
        let may_go = s.answer.take().unwrap_or(true);
        s.waiting = false;
        s.unsaved = false;
        may_go
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Begin {
    Nothing,
    /// A close or quit is already waiting for the page.
    Already,
    Ask(u64),
}

static DESK: Desk = Desk::new();

pub fn set_unsaved(unsaved: bool) {
    DESK.set_unsaved(unsaved);
}

pub fn answered(request: u64, saved: bool) {
    DESK.answered(request, saved);
}

fn ask(app: &AppHandle, request: u64) -> bool {
    if app.get_webview_window(MAIN_WINDOW).is_none() || app.emit_to(MAIN_WINDOW, SAVE_NOW_EVENT, request).is_err() {
        DESK.answered(request, true);
    }
    let may_go = DESK.wait(WAIT);
    if !may_go {
        tracing::warn!("a note could not be saved, so the window stays");
        crate::app::show_main_window(app);
    }
    may_go
}

/// Called on the event loop when the window closes or the app exits. `true`: hold it; `go` runs once the page has finished.
pub fn hold(app: &AppHandle, go: impl FnOnce(&AppHandle) + Send + 'static, stay: impl FnOnce() + Send + 'static) -> bool {
    let request = match DESK.begin() {
        Begin::Nothing => return false,
        Begin::Already => return true,
        Begin::Ask(request) => request,
    };
    let app = app.clone();
    // Not on the event loop: the page's answer comes through it.
    std::thread::spawn(move || if ask(&app, request) { go(&app) } else { stay() });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(20);

    #[test]
    fn nothing_unsaved_holds_nothing() {
        assert_eq!(Desk::new().begin(), Begin::Nothing);
    }

    #[test]
    fn a_page_that_saved_lets_the_window_go() {
        let d = Desk::new();
        d.set_unsaved(true);
        assert_eq!(d.begin(), Begin::Ask(1));
        assert_eq!(d.begin(), Begin::Already, "a second Quit waits for the first");
        d.answered(1, true);
        assert!(d.wait(SHORT));
        assert_eq!(d.begin(), Begin::Nothing);
    }

    #[test]
    fn a_failed_save_keeps_the_window_once() {
        let d = Desk::new();
        d.set_unsaved(true);
        d.begin();
        d.answered(1, false);
        assert!(!d.wait(SHORT));
        assert_eq!(d.begin(), Begin::Nothing, "the next try goes through");
        d.set_unsaved(true);
        assert_eq!(d.begin(), Begin::Ask(2), "more typing is asked about again");
    }

    #[test]
    fn a_page_that_does_not_answer_does_not_hold_the_app_and_a_late_answer_is_ignored() {
        let d = Desk::new();
        d.set_unsaved(true);
        d.begin();
        assert!(d.wait(SHORT));
        d.set_unsaved(true);
        assert_eq!(d.begin(), Begin::Ask(2));
        d.answered(1, false);
        assert!(d.wait(SHORT), "the answer was to the first request");
    }
}
