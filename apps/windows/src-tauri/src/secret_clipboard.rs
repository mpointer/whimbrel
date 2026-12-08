//! "Copy words" for the account recovery key (backups phase 3, task d2): the words go to the clipboard marked so
//! Windows clipboard history and the cloud clipboard skip them, and 60 seconds later the clipboard is emptied, but only
//! if it still holds what this put there (its sequence number is unchanged), so anything the person copied since is
//! left alone. The Mac does the same with its concealed and transient pasteboard types (Mike, 2026-12-03: 60 seconds).
//!
//! The words are the key. Nothing here logs or keeps them: the text lives in this call's argument and in the system
//! clipboard until it is cleared.

use std::sync::Arc;
use std::time::Duration;

/// How long the words stay on the clipboard.
pub const CLEAR_AFTER: Duration = Duration::from_secs(60);

/// The clipboard as far as clearing is concerned. A trait so the rule is tested without touching the real one.
pub trait ClipboardClock: Send + Sync + 'static {
    /// Changes each time anything puts something on the clipboard or empties it.
    fn sequence(&self) -> u32;
    fn empty(&self);
}

/// Empties the clipboard only if nothing has changed it since `mine` was read. True when it was emptied.
pub fn clear_if_unchanged(clipboard: &dyn ClipboardClock, mine: u32) -> bool {
    if clipboard.sequence() != mine {
        return false;
    }
    clipboard.empty();
    true
}

/// Waits `after`, then clears if unchanged. Runs on its own thread so the command returns at once.
pub fn clear_later(clipboard: Arc<dyn ClipboardClock>, mine: u32, after: Duration) {
    std::thread::Builder::new()
        .name("recovery-clipboard-clear".into())
        .spawn(move || {
            std::thread::sleep(after);
            clear_if_unchanged(&*clipboard, mine);
        })
        .ok();
}

/// The real clipboard.
pub struct SystemClipboard;

impl ClipboardClock for SystemClipboard {
    fn sequence(&self) -> u32 {
        // SAFETY: no arguments, no state.
        unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
    }

    fn empty(&self) {
        use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard};
        if open_with_retry() {
            // SAFETY: the clipboard is open on this thread.
            unsafe {
                let _ = EmptyClipboard();
                let _ = CloseClipboard();
            }
        }
    }
}

fn open_with_retry() -> bool {
    use windows::Win32::System::DataExchange::OpenClipboard;
    (0..5).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        // SAFETY: no window handle is needed to open the clipboard for this thread.
        unsafe { OpenClipboard(None).is_ok() }
    })
}

/// Puts `bytes` on the (open) clipboard under `format`. The system owns the memory once this succeeds.
///
/// # Safety
/// The clipboard must be open on this thread.
unsafe fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::SetClipboardData;
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).map_err(|e| e.to_string())?;
        let target = GlobalLock(memory);
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err("couldn't lock the clipboard memory".to_string());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(memory);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(e.to_string());
        }
    }
    Ok(())
}

/// Copies `text` as Unicode text, excluded from clipboard history and the cloud clipboard and from clipboard monitors
/// that honour the marker. Returns the clipboard's sequence number right after, for [`clear_if_unchanged`].
pub fn copy_secret(text: &str) -> Result<u32, String> {
    use windows::core::w;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, RegisterClipboardFormatW};
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    if !open_with_retry() {
        return Err(crate::l10n::tr("Another app is using the clipboard. Try again in a moment.", &[]));
    }
    // UTF-16 with the closing NUL the format needs.
    let wide: Vec<u8> = text.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect();
    let zero = 0u32.to_le_bytes();
    // SAFETY: the clipboard is open on this thread until CloseClipboard below.
    let result: Result<(), String> = unsafe {
        (|| {
            EmptyClipboard().map_err(|e| e.to_string())?;
            put(u32::from(CF_UNICODETEXT.0), &wide)?;
            // The markers Windows documents for apps that put secrets on the clipboard.
            put(RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")), &zero)?;
            put(RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")), &zero)?;
            put(RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")), &zero)?;
            Ok(())
        })()
    };
    // SAFETY: closes what was opened above.
    unsafe {
        let _ = CloseClipboard();
    }
    result?;
    Ok(SystemClipboard.sequence())
}

/// "Copy words": copies, then clears after [`CLEAR_AFTER`] if nothing else has used the clipboard.
pub fn copy_and_clear_later(text: &str) -> Result<(), String> {
    let mine = copy_secret(text)?;
    clear_later(Arc::new(SystemClipboard), mine, CLEAR_AFTER);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Fake {
        seq: AtomicU32,
        emptied: AtomicU32,
    }

    impl ClipboardClock for Fake {
        fn sequence(&self) -> u32 {
            self.seq.load(Ordering::SeqCst)
        }
        fn empty(&self) {
            self.emptied.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn the_clipboard_is_emptied_only_while_it_still_holds_what_was_put_there() {
        let c = Fake { seq: AtomicU32::new(7), emptied: AtomicU32::new(0) };
        assert!(clear_if_unchanged(&c, 7));
        assert_eq!(c.emptied.load(Ordering::SeqCst), 1);
        // The person copied something else in the meantime: leave it alone.
        c.seq.store(9, Ordering::SeqCst);
        assert!(!clear_if_unchanged(&c, 7));
        assert_eq!(c.emptied.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_clearing_runs_after_the_wait_and_not_before() {
        let c = Arc::new(Fake { seq: AtomicU32::new(3), emptied: AtomicU32::new(0) });
        clear_later(c.clone(), 3, Duration::from_millis(150));
        assert_eq!(c.emptied.load(Ordering::SeqCst), 0);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(c.emptied.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn sixty_seconds_is_the_wait() {
        assert_eq!(CLEAR_AFTER, Duration::from_secs(60));
    }
}
