//! Per-process-tree CPU and memory sampling — the instrument for §4.1's "Chromium CPU
//! delta after Whimbrel attaches" column and NFR-PRF-1's ambient CPU/RSS budget.
//!
//! CPU is measured as kernel+user time consumed over a wall-clock window, summed over a
//! process tree (Chromium's cost lands in renderer children, not the browser process).
//! It is reported two ways because the two platforms' tools disagree: "% of one core"
//! (what macOS Activity Monitor shows, and so what NFR-PRF-1's 5% was written against)
//! and "% of the whole machine" (what Task Manager shows).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    pub parent: u32,
    /// Executable basename as Toolhelp reports it, lowercased (`msedge.exe`).
    pub exe: String,
}

/// Every process on the machine, one Toolhelp snapshot.
pub fn list_processes() -> Vec<ProcInfo> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                out.push(ProcInfo {
                    pid: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase(),
                });
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// `root` plus every descendant. Pure over a snapshot, so it is unit-testable. Guards
/// against parent-PID reuse cycles (Windows recycles PIDs; a stale parent id can point
/// at an unrelated newer process).
pub fn process_tree(root: u32, all: &[ProcInfo]) -> Vec<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in all {
        if p.pid != p.parent {
            children.entry(p.parent).or_default().push(p.pid);
        }
    }
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    let mut out = Vec::new();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        out.push(pid);
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    out
}

/// Roots of every tree of processes named `exe` — processes named `exe` whose parent is
/// not also named `exe`. For Edge that is the browser process(es); renderers hang off it.
pub fn tree_roots_named(exe: &str, all: &[ProcInfo]) -> Vec<u32> {
    let exe = exe.to_lowercase();
    let named: HashSet<u32> = all.iter().filter(|p| p.exe == exe).map(|p| p.pid).collect();
    all.iter()
        .filter(|p| p.exe == exe && !named.contains(&p.parent))
        .map(|p| p.pid)
        .collect()
}

fn filetime_100ns(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

struct ProcHandle(HANDLE);
impl Drop for ProcHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(pid: u32) -> Option<ProcHandle> {
    unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid)
            .or_else(|_| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid))
            .ok()
            .map(ProcHandle)
    }
}

/// Kernel + user CPU time consumed so far, in 100 ns units. `None` if the process is
/// gone or protected, or runs elevated while Whimbrel does not (an Ollama started by its
/// "Ollama Server" task does); [`system_processes`] still has its numbers.
pub fn cpu_time_100ns(pid: u32) -> Option<u64> {
    let h = open(pid)?;
    let (mut c, mut e, mut k, mut u) = Default::default();
    unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u).ok()? };
    Some(filetime_100ns(k) + filetime_100ns(u))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Memory {
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

pub fn memory(pid: u32) -> Option<Memory> {
    let h = open(pid)?;
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    unsafe {
        GetProcessMemoryInfo(
            h.0,
            &mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            pmc.cb,
        )
        .ok()?
    };
    Some(Memory {
        working_set_bytes: pmc.WorkingSetSize as u64,
        private_bytes: pmc.PrivateUsage as u64,
    })
}

/// One process's numbers as the system process list holds them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listed {
    /// Kernel + user CPU time, in 100 ns units.
    pub cpu_100ns: u64,
    pub memory: Memory,
}

// Offsets in a 64-bit SYSTEM_PROCESS_INFORMATION (x64 and ARM64 share the layout).
const SPI_NEXT_ENTRY: usize = 0x00;
const SPI_USER_TIME: usize = 0x28;
const SPI_KERNEL_TIME: usize = 0x30;
const SPI_PID: usize = 0x50;
const SPI_WORKING_SET: usize = 0x90;
const SPI_PRIVATE_PAGE_COUNT: usize = 0xC8;
const SPI_FIXED_LEN: usize = 0x100;

fn read_u32(buf: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(at..at + 4)?.try_into().ok()?))
}

fn read_u64(buf: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(buf.get(at..at + 8)?.try_into().ok()?))
}

/// Reads the buffer `NtQuerySystemInformation(SystemProcessInformation)` fills: entries
/// chained by `NextEntryOffset`, the last one's 0. Pure, so it is unit-testable; stops at
/// the first entry that would run past the buffer rather than read beyond it.
pub fn parse_system_process_info(buf: &[u8]) -> HashMap<u32, Listed> {
    let mut out = HashMap::new();
    let mut at = 0usize;
    loop {
        if at.checked_add(SPI_FIXED_LEN).map_or(true, |end| end > buf.len()) {
            break;
        }
        let field = |off: usize| read_u64(buf, at + off).unwrap_or(0);
        let pid = field(SPI_PID) as u32;
        out.insert(
            pid,
            Listed {
                cpu_100ns: field(SPI_KERNEL_TIME).saturating_add(field(SPI_USER_TIME)),
                memory: Memory { working_set_bytes: field(SPI_WORKING_SET), private_bytes: field(SPI_PRIVATE_PAGE_COUNT) },
            },
        );
        match read_u32(buf, at + SPI_NEXT_ENTRY) {
            Some(0) | None => break,
            Some(next) => at = at.saturating_add(next as usize),
        }
    }
    out
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut std::ffi::c_void, len: u32, return_len: *mut u32) -> i32;
}

/// Every process's CPU time and memory from the system process list. Unlike [`open`], this
/// needs no handle, so it reads elevated processes too, as Task Manager and `Get-Process` do.
/// Empty if Windows won't say.
pub fn system_processes() -> HashMap<u32, Listed> {
    const SYSTEM_PROCESS_INFORMATION: u32 = 5;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
    if cfg!(not(target_pointer_width = "64")) {
        return HashMap::new();
    }
    // u64s so the buffer is 8-byte aligned, as the kernel expects.
    let mut buf: Vec<u64> = vec![0; 128 * 1024];
    for _ in 0..5 {
        let len = (buf.len() * 8) as u32;
        let mut needed = 0u32;
        let status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buf.as_mut_ptr().cast(), len, &mut needed) };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            // Processes start between calls; leave room for them.
            let want = (needed.max(len) as usize).saturating_mul(2);
            buf = vec![0; want.div_ceil(8)];
            continue;
        }
        if status < 0 {
            return HashMap::new();
        }
        let filled = (needed as usize).min(buf.len() * 8);
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * 8) };
        return parse_system_process_info(&bytes[..if filled == 0 { bytes.len() } else { filled }]);
    }
    HashMap::new()
}

/// [`memory`] for each pid, from the system process list for the ones that can't be opened.
/// Pids found in neither are left out, so the length is how many were measured.
pub fn memory_of_each(pids: &[u32]) -> Vec<Memory> {
    let mut listed: Option<HashMap<u32, Listed>> = None;
    pids.iter()
        .filter_map(|&p| memory(p).or_else(|| listed.get_or_insert_with(system_processes).get(&p).map(|l| l.memory)))
        .collect()
}

pub fn logical_cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

/// CPU consumed by a set of processes over a window.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct CpuWindow {
    pub wall_secs: f64,
    pub cpu_secs: f64,
    /// 100% == one logical core fully busy (Activity Monitor convention).
    pub pct_of_one_core: f64,
    /// 100% == every logical core fully busy (Task Manager convention).
    pub pct_of_machine: f64,
    pub processes: usize,
}

/// A CPU-time snapshot of a set of PIDs, to diff against a later one. Processes that
/// exit between snapshots drop out of both sides (their time is not counted); ones that
/// start are counted from zero, which is correct for "cost incurred in the window".
#[derive(Debug, Clone)]
pub struct CpuSnapshot {
    at: Instant,
    per_pid: HashMap<u32, u64>,
}

impl CpuSnapshot {
    pub fn take(pids: &[u32]) -> Self {
        // Processes that can't be opened (elevated, say) are read from the system process list,
        // fetched at most once per snapshot and only if one is needed.
        let mut listed: Option<HashMap<u32, Listed>> = None;
        let per_pid = pids
            .iter()
            .filter_map(|&p| {
                cpu_time_100ns(p)
                    .or_else(|| listed.get_or_insert_with(system_processes).get(&p).map(|l| l.cpu_100ns))
                    .map(|t| (p, t))
            })
            .collect();
        Self { at: Instant::now(), per_pid }
    }

    pub fn since(&self, earlier: &CpuSnapshot) -> CpuWindow {
        let wall = self.at.duration_since(earlier.at).as_secs_f64().max(1e-9);
        let cpu_100ns: u64 = self
            .per_pid
            .iter()
            .map(|(pid, now)| now.saturating_sub(*earlier.per_pid.get(pid).unwrap_or(&0)))
            .sum();
        let cpu_secs = cpu_100ns as f64 / 1e7;
        let one_core = 100.0 * cpu_secs / wall;
        CpuWindow {
            wall_secs: wall,
            cpu_secs,
            pct_of_one_core: one_core,
            pct_of_machine: one_core / logical_cpus() as f64,
            processes: self.per_pid.len(),
        }
    }
}

/// Re-resolves the tree under `root` at both ends so renderers spawned mid-window count.
pub fn measure_tree_cpu(root: u32, window: Duration) -> CpuWindow {
    let before = CpuSnapshot::take(&process_tree(root, &list_processes()));
    std::thread::sleep(window);
    let after = CpuSnapshot::take(&process_tree(root, &list_processes()));
    after.since(&before)
}

pub fn tree_memory(root: u32) -> Memory {
    process_tree(root, &list_processes())
        .into_iter()
        .filter_map(memory)
        .fold(Memory::default(), |acc, m| Memory {
            working_set_bytes: acc.working_set_bytes + m.working_set_bytes,
            private_bytes: acc.private_bytes + m.private_bytes,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, exe: &str) -> ProcInfo {
        ProcInfo { pid, parent, exe: exe.into() }
    }

    #[test]
    fn tree_includes_root_and_all_descendants_only() {
        let all = vec![
            p(1, 0, "explorer.exe"),
            p(10, 1, "msedge.exe"),
            p(11, 10, "msedge.exe"),
            p(12, 10, "msedge.exe"),
            p(13, 12, "msedge.exe"),
            p(20, 1, "code.exe"),
        ];
        let mut t = process_tree(10, &all);
        t.sort();
        assert_eq!(t, vec![10, 11, 12, 13]);
    }

    #[test]
    fn tree_survives_a_pid_reuse_cycle() {
        // 5's recorded parent is 6 and 6's is 5 — a stale-parent cycle.
        let all = vec![p(5, 6, "a.exe"), p(6, 5, "b.exe")];
        let mut t = process_tree(5, &all);
        t.sort();
        assert_eq!(t, vec![5, 6]);
    }

    /// A 64-bit SYSTEM_PROCESS_INFORMATION entry with the fields we read; image name and
    /// threads left out, as `next` may skip past them.
    fn entry(next: u32, pid: u64, user: u64, kernel: u64, working_set: u64, private: u64) -> Vec<u8> {
        let mut e = vec![0u8; SPI_FIXED_LEN];
        e[SPI_NEXT_ENTRY..SPI_NEXT_ENTRY + 4].copy_from_slice(&next.to_le_bytes());
        for (off, v) in [
            (SPI_USER_TIME, user),
            (SPI_KERNEL_TIME, kernel),
            (SPI_PID, pid),
            (SPI_WORKING_SET, working_set),
            (SPI_PRIVATE_PAGE_COUNT, private),
        ] {
            e[off..off + 8].copy_from_slice(&v.to_le_bytes());
        }
        e
    }

    #[test]
    fn the_system_process_list_is_read_entry_by_entry() {
        let mut buf = entry(0x140, 0, 0, 5, 0, 0); // the idle process
        buf.resize(0x140, 0xAA); // threads after the fixed part, which `next` skips
        buf.extend(entry(0x100, 4242, 30, 12, 6_600 << 20, 19_400 << 20));
        buf.extend(entry(0, 4243, 1, 2, 3, 4));
        let read = parse_system_process_info(&buf);
        assert_eq!(read.len(), 3);
        assert_eq!(
            read[&4242],
            Listed { cpu_100ns: 42, memory: Memory { working_set_bytes: 6_600 << 20, private_bytes: 19_400 << 20 } }
        );
        assert_eq!(read[&4243], Listed { cpu_100ns: 3, memory: Memory { working_set_bytes: 3, private_bytes: 4 } });
        assert_eq!(read[&0].cpu_100ns, 5);
    }

    #[test]
    fn a_short_system_process_list_reads_safely() {
        assert!(parse_system_process_info(&[]).is_empty());
        // Points past the end: the first entry is read, nothing beyond.
        let read = parse_system_process_info(&entry(0x1000, 7, 1, 1, 1, 1));
        assert_eq!(read.keys().copied().collect::<Vec<_>>(), vec![7]);
        // A truncated entry is not read.
        assert!(parse_system_process_info(&entry(0, 7, 1, 1, 1, 1)[..SPI_FIXED_LEN - 1]).is_empty());
    }

    #[test]
    fn roots_are_named_processes_with_differently_named_parents() {
        let all = vec![
            p(1, 0, "explorer.exe"),
            p(10, 1, "msedge.exe"),
            p(11, 10, "msedge.exe"),
            p(30, 1, "msedge.exe"), // a second, independent Edge instance
        ];
        let mut r = tree_roots_named("MSEDGE.EXE", &all);
        r.sort();
        assert_eq!(r, vec![10, 30]);
    }
}
