//! Does work memory's text reading return a password field's text (#1546)? Point it at a window that shows a made-up
//! password and it says, for each reader, "yes", "dots" or "no". It never prints the window's text.
//!
//!   cargo run --example password_probe -- <title part> <made-up password> [another one ...]
//!
//! "before" is the pair of readers continuous capture used until #1546; "after" is the pair it uses now; `kept` is the share
//! of the words "before" returned that "after" still does. With PROBE_AGAIN=<seconds> it reads "after" once more, later, on the
//! same reader, for a page that shows its password in between.

use whimbrel_windows::capture::{merge, policy, uia};
use windows::core::{Interface, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};

struct Search {
    part: String,
    found: Option<HWND>,
}

unsafe extern "system" fn look(hwnd: HWND, param: LPARAM) -> BOOL {
    let s = &mut *(param.0 as *mut Search);
    let mut buf = [0u16; 512];
    let n = GetWindowTextW(hwnd, &mut buf) as usize;
    if IsWindowVisible(hwnd).as_bool() && String::from_utf16_lossy(&buf[..n]).contains(&s.part) {
        s.found = Some(hwnd);
        return BOOL(0);
    }
    BOOL(1)
}

/// "yes" when the text holds the password, "dots" when it holds a run of mask characters, else "no".
fn verdict(text: &str, password: &str) -> &'static str {
    let mask = |c: char| matches!(c, '•' | '●' | '*' | '\u{25CF}' | '\u{2022}');
    if text.contains(password) {
        "yes"
    } else if text.split(|c| !mask(c)).any(|run| run.chars().count() >= 4) {
        "dots"
    } else {
        "no"
    }
}

/// How long each way of looking for a password field takes on this window, twice over.
fn times(u: &uia::Uia, hwnd: HWND) {
    let a = u.automation();
    let clock = |name: &str, f: &dyn Fn() -> windows::core::Result<String>| {
        let started = std::time::Instant::now();
        let said = f().unwrap_or_else(|e| format!("failed {:#x}", e.code().0));
        println!("{name}: {:.2} s, {said}", started.elapsed().as_secs_f64());
    };
    let is = |id, v: VARIANT| unsafe { a.CreatePropertyCondition(id, &v) };
    let document = || unsafe { a.ElementFromHandle(hwnd)?.FindFirst(TreeScope_Subtree, &is(UIA_ControlTypePropertyId, VARIANT::from(UIA_DocumentControlTypeId.0))?) };
    for _ in 0..2 {
        clock("page text", &|| u.extract(hwnd, uia::Strategy::TextPattern).map(|e| format!("{} chars", e.chars_total)));
        clock("first password field", &|| unsafe {
            Ok(format!("found {}", document()?.FindFirst(TreeScope_Subtree, &is(UIA_IsPasswordPropertyId, VARIANT::from(true))?).is_ok()))
        });
        clock("typed-in fields", &|| unsafe {
            let cr = a.CreateCacheRequest()?;
            cr.AddProperty(UIA_NamePropertyId)?;
            cr.AddProperty(UIA_AutomationIdPropertyId)?;
            cr.SetAutomationElementMode(AutomationElementMode_None)?;
            let typed = a.CreateOrCondition(
                &is(UIA_ControlTypePropertyId, VARIANT::from(UIA_EditControlTypeId.0))?,
                &is(UIA_ControlTypePropertyId, VARIANT::from(UIA_ComboBoxControlTypeId.0))?,
            )?;
            Ok(format!("{} fields", document()?.FindAllBuildCache(TreeScope_Subtree, &typed, &cr)?.Length()?))
        });
        clock("walk", &|| u.extract(hwnd, uia::Strategy::CachedWalk).map(|e| format!("{} elements", e.units)));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [part, passwords @ ..] = args.as_slice() else { panic!("usage: password_probe <title part> <password>...") };
    let mut s = Search { part: part.clone(), found: None };
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&mut s as *mut _ as isize)) };
    let hwnd = s.found.unwrap_or_else(|| panic!("no window titled like {part:?}"));
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let u = uia::Uia::new().expect("UI Automation");
    // PROBE_TIMEOUT_MS: how long a call may wait for the window, instead of UI Automation's own limits.
    if let Some(ms) = std::env::var("PROBE_TIMEOUT_MS").ok().and_then(|s| s.parse().ok()) {
        let limited: IUIAutomation2 = u.automation().cast().expect("IUIAutomation2");
        unsafe {
            println!("limits were {:?} and {:?} ms", limited.ConnectionTimeout(), limited.TransactionTimeout());
            limited.SetConnectionTimeout(ms).expect("connection limit");
            limited.SetTransactionTimeout(ms).expect("transaction limit");
        }
    }
    // The first read starts a browser's accessibility support; the page's text arrives a moment later.
    // PROBE_FRESH=1: only the "after" readers, for a page so large that one read keeps the browser busy.
    let fresh = std::env::var("PROBE_FRESH").is_ok();
    let _ = u.extract(hwnd, if fresh { uia::Strategy::TextPattern } else { uia::Strategy::CachedWalk });
    std::thread::sleep(std::time::Duration::from_secs(4));

    if std::env::var("PROBE_TIMES").is_ok() {
        return times(&u, hwnd);
    }
    let before = if fresh { Vec::new() } else { vec![u.extract(hwnd, uia::Strategy::TextPattern), u.extract(hwnd, uia::Strategy::CachedWalk)] };
    let text = |e: &windows::core::Result<uia::Extraction>| e.as_ref().map(|e| e.text.clone()).unwrap_or_default();
    let said = |name: &str, e: &windows::core::Result<uia::Extraction>| match e {
        Ok(e) => println!("{name}: {} (chars {})", passwords.iter().map(|p| verdict(&e.text, p)).collect::<Vec<_>>().join(" "), e.chars_total),
        Err(e) => println!("{name}: failed {e}"),
    };
    for (name, e) in ["before text", "before walk"].iter().zip(&before) {
        said(name, e);
    }
    let all_before = before.iter().map(text).fold(String::new(), |all, t| merge::union_text(&all, &t));
    let again = std::env::var("PROBE_AGAIN").ok().and_then(|s| s.parse().ok());
    for wait in [Some(0), again].into_iter().flatten() {
        std::thread::sleep(std::time::Duration::from_secs(wait));
        let started = std::time::Instant::now();
        let after = u.read_skipping_passwords(hwnd);
        println!("read in {:.1} s", started.elapsed().as_secs_f64());
        said("after  text", &after.pattern);
        said("after  walk", &after.walk);
        let all = merge::union_text(&text(&after.pattern), &text(&after.walk));
        let exe = std::env::var("PROBE_EXE").unwrap_or_default();
        let document_found = after.pattern.as_ref().is_ok_and(|e| e.document_found) || after.walk.as_ref().is_ok_and(|e| e.document_found);
        let wants = policy::should_ocr(&policy::FallbackInput { app_id: &exe, exe: &exe, uia_chars: uia::count_chars(&all), document_found });
        println!(
            "password field: {}; picture taken: {}; kept: {:.0}%",
            after.password_field,
            wants && after.picture_allowed,
            100.0 * uia::ocr_word_recall(&all_before, &all).unwrap_or(1.0)
        );
        if wait > 0 {
            said("(unsafe walk now)", &u.extract(hwnd, uia::Strategy::CachedWalk));
        }
    }
}
