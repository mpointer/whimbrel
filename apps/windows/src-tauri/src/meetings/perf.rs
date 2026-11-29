//! CPU for the post-meeting pipeline (M3.3 Decision 4).
//!
//! Transcription is the one place Whimbrel may burst CPU (NFR-PRF-2), and it has a budget
//! to meet (NFR-PRF-5: a summary within 2 minutes of a meeting ending). Two things get in
//! the way on Windows: whisper.cpp and sherpa-onnx default to far fewer threads than a
//! laptop has, and a tray-resident process with no window is a power-throttling candidate
//! — M3.1 measured whisper at 74 s against 53 s for the same audio with throttling off.

use std::sync::Mutex;

use windows::Win32::System::Threading::{
    GetCurrentProcess, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling,
};

/// The most threads the pipeline asks for. M3.1's diarization bench gained little past 8
/// (1 → 8 threads is 3.1×), and leaving cores free keeps the rest of the machine usable.
pub const MAX_PIPELINE_THREADS: usize = 8;

/// How many threads to give whisper and sherpa-onnx: the performance cores, capped.
pub fn pipeline_threads() -> i32 {
    let cores = performance_cores().unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    cores.clamp(1, MAX_PIPELINE_THREADS) as i32
}

/// Physical performance cores (efficiency class above the lowest), or `None` if Windows
/// won't say. A machine with one efficiency class reports all of its cores.
pub fn performance_cores() -> Option<usize> {
    use windows::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };
    unsafe {
        let mut bytes = 0u32;
        let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut bytes);
        if bytes == 0 {
            return None;
        }
        let mut buffer = vec![0u8; bytes as usize];
        GetLogicalProcessorInformationEx(RelationProcessorCore, Some(buffer.as_mut_ptr().cast()), &mut bytes).ok()?;

        let mut classes: Vec<u8> = Vec::new();
        let mut offset = 0usize;
        while offset + std::mem::size_of::<u32>() * 2 <= bytes as usize {
            let info = &*(buffer.as_ptr().add(offset) as *const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX);
            let size = info.Size as usize;
            if size == 0 {
                break;
            }
            if info.Relationship == RelationProcessorCore {
                classes.push(info.Anonymous.Processor.EfficiencyClass);
            }
            offset += size;
        }
        (!classes.is_empty()).then(|| {
            let top = classes.iter().copied().max().unwrap_or(0);
            classes.iter().filter(|&&c| c == top).count()
        })
    }
}

/// How many [`FullSpeed`] holders are alive. The process-wide throttling switch is one flag, so
/// overlapping holders (the pipeline for one meeting, live transcription, a second pipeline) must
/// not turn it back on while any of them still runs: the first takes it off, the last puts it back.
static FULL_SPEED_HOLDERS: Mutex<usize> = Mutex::new(0);

/// Counts holders of a shared switch: `enter` says whether this is the first, `exit` whether it was
/// the last. Pure, so the order rules are tested without touching the process.
#[derive(Debug, Default)]
struct HolderCount(usize);

impl HolderCount {
    fn enter(&mut self) -> bool {
        self.0 += 1;
        self.0 == 1
    }

    fn exit(&mut self) -> bool {
        self.0 = self.0.saturating_sub(1);
        self.0 == 0
    }
}

/// Opts this process out of execution-speed throttling while any holder lives, and restores the
/// default when the last one is dropped. Held for the pipeline and live transcription: foreground
/// work that has a deadline. Ambient capture, sync and the polls opt their own threads into the
/// E-cores with [`background_thread`], so they stay throttled even while this is held.
pub struct FullSpeed(());

impl FullSpeed {
    pub fn acquire() -> Self {
        let mut holders = FULL_SPEED_HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        let mut count = HolderCount(*holders);
        if count.enter() {
            // ControlMask set, StateMask clear: this process asks to be left unthrottled. (Both set would be
            // the opposite, opting IN to EcoQoS, which is what `background_thread` does for one thread.)
            set_throttling(PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0);
        }
        *holders = count.0;
        FullSpeed(())
    }
}

impl Drop for FullSpeed {
    fn drop(&mut self) {
        let mut holders = FULL_SPEED_HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        let mut count = HolderCount(*holders);
        if count.exit() {
            // ControlMask 0: back to whatever Windows decides, the default.
            set_throttling(0, 0);
        }
        *holders = count.0;
    }
}

/// Marks the calling thread as background work: EcoQoS (the efficiency cores, a low clock) and
/// below-normal priority. Call it first thing on a thread that polls, syncs or indexes. Never on a
/// thread that records audio, transcribes live, or serves the window. Failures only log: an older
/// Windows without EcoQoS just keeps the priority change.
pub fn background_thread() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, ThreadPowerThrottling, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_BELOW_NORMAL,
    };
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
    };
    unsafe {
        let thread = GetCurrentThread();
        if let Err(e) = SetThreadInformation(
            thread,
            ThreadPowerThrottling,
            &state as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        ) {
            tracing::debug!(error = %e, "could not opt this thread into EcoQoS");
        }
        let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
    }
}

fn set_throttling(control_mask: u32, state_mask: u32) {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: control_mask,
        StateMask: state_mask,
    };
    unsafe {
        let result = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
        if let Err(e) = result {
            tracing::warn!(error = %e, "could not change power throttling");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_count_is_within_the_cap_on_this_machine() {
        let threads = pipeline_threads();
        assert!((1..=MAX_PIPELINE_THREADS as i32).contains(&threads), "got {threads}");
    }

    #[test]
    fn throttling_can_be_turned_off_and_back_on() {
        // Both calls must succeed on a real Windows session; a failure only logs.
        let full_speed = FullSpeed::acquire();
        drop(full_speed);
    }

    #[test]
    fn only_the_first_holder_turns_throttling_off_and_only_the_last_turns_it_back_on() {
        let mut count = HolderCount::default();
        assert!(count.enter(), "the first holder switches it");
        assert!(!count.enter(), "a second holder finds it already off");
        assert!(!count.exit(), "one leaving while another stays must not restore it");
        assert!(count.exit(), "the last one restores it");
        let mut fresh = HolderCount::default();
        fresh.exit();
        assert_eq!(fresh.0, 0);
    }

    #[test]
    fn overlapping_full_speed_holders_are_counted() {
        let a = FullSpeed::acquire();
        let b = FullSpeed::acquire();
        drop(a);
        assert!(*FULL_SPEED_HOLDERS.lock().unwrap() >= 1, "b still holds it");
        drop(b);
    }

    #[test]
    fn a_thread_can_be_marked_background() {
        std::thread::spawn(background_thread).join().unwrap();
    }
}
