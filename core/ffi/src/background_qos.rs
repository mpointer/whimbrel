//! Whether the calling thread runs at background priority. The Mac runs its after-meeting transcription pass at
//! utility priority on battery; whisper and diarization then use fewer threads, so the pass costs less battery
//! and leaves the rest of the machine responsive. On power the pass runs at its usual priority and thread
//! counts (perf review item 43).

/// Whisper threads for the batch pass at background priority (whisper's own default is up to 4).
#[allow(dead_code)]
pub(crate) const BATCH_WHISPER_THREADS_IN_BACKGROUND: i32 = 2;

/// `QOS_CLASS_UTILITY` from `<sys/qos.h>`; `QOS_CLASS_BACKGROUND` is lower.
#[cfg(target_os = "macos")]
const QOS_CLASS_UTILITY: u32 = 0x11;

/// True when the calling thread's QoS class is utility or background. False where QoS does not exist, and for a
/// thread with no class set.
#[allow(dead_code)]
pub(crate) fn on_background_qos() -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pthread_self() -> *mut std::ffi::c_void;
            fn pthread_get_qos_class_np(thread: *mut std::ffi::c_void, qos: *mut u32, relative: *mut i32) -> i32;
        }
        let (mut qos, mut relative) = (0u32, 0i32);
        // SAFETY: the current thread's handle, and two writable out-parameters.
        let rc = unsafe { pthread_get_qos_class_np(pthread_self(), &mut qos, &mut relative) };
        rc == 0 && qos != 0 && qos <= QOS_CLASS_UTILITY
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(qos: u32, relative: i32) -> i32;
    }

    fn at(qos: u32) -> bool {
        std::thread::spawn(move || {
            // SAFETY: sets only this new thread's own class.
            assert_eq!(unsafe { pthread_set_qos_class_self_np(qos, 0) }, 0);
            on_background_qos()
        })
        .join()
        .unwrap()
    }

    #[test]
    fn utility_and_background_threads_count_as_background() {
        assert!(at(0x11), "utility");
        assert!(at(0x09), "background");
    }

    #[test]
    fn user_initiated_and_default_threads_do_not() {
        assert!(!at(0x19), "user initiated");
        assert!(!at(0x15), "default");
    }
}
