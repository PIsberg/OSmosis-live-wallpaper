//! `NtQuerySystemInformation` structures and walkers.
//!
//! Layouts follow the x64 definitions in phnt (ntexapi.h). They are not in the public SDK, so
//! the offsets are pinned by tests below, and a live test checks the values make sense.
#![allow(non_snake_case, non_camel_case_types)]

use crate::model::{CoreRaw, ProcRaw};
use crate::win32::*;
use std::ffi::c_void;

const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION_CLASS: u32 = 8;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
const THREAD_STATE_RUNNING: u32 = 2;

#[repr(C)]
pub struct UNICODE_STRING {
    pub Length: u16,
    pub MaximumLength: u16,
    pub Buffer: *const u16,
}

#[repr(C)]
pub struct SYSTEM_PROCESS_INFORMATION {
    pub NextEntryOffset: u32,
    pub NumberOfThreads: u32,
    pub WorkingSetPrivateSize: i64,
    pub HardFaultCount: u32,
    pub NumberOfThreadsHighWatermark: u32,
    pub CycleTime: u64,
    pub CreateTime: i64,
    pub UserTime: i64,
    pub KernelTime: i64,
    pub ImageName: UNICODE_STRING,
    pub BasePriority: i32,
    pub UniqueProcessId: usize,
    pub InheritedFromUniqueProcessId: usize,
    pub HandleCount: u32,
    pub SessionId: u32,
    pub UniqueProcessKey: usize,
    pub PeakVirtualSize: usize,
    pub VirtualSize: usize,
    pub PageFaultCount: u32,
    pub PeakWorkingSetSize: usize,
    pub WorkingSetSize: usize,
    pub QuotaPeakPagedPoolUsage: usize,
    pub QuotaPagedPoolUsage: usize,
    pub QuotaPeakNonPagedPoolUsage: usize,
    pub QuotaNonPagedPoolUsage: usize,
    pub PagefileUsage: usize,
    pub PeakPagefileUsage: usize,
    pub PrivatePageCount: usize,
    pub ReadOperationCount: i64,
    pub WriteOperationCount: i64,
    pub OtherOperationCount: i64,
    pub ReadTransferCount: i64,
    pub WriteTransferCount: i64,
    pub OtherTransferCount: i64,
}

#[repr(C)]
pub struct SYSTEM_THREAD_INFORMATION {
    pub KernelTime: i64,
    pub UserTime: i64,
    pub CreateTime: i64,
    pub WaitTime: u32,
    pub StartAddress: usize,
    pub UniqueProcess: usize,
    pub UniqueThread: usize,
    pub Priority: i32,
    pub BasePriority: i32,
    pub ContextSwitches: u32,
    pub ThreadState: u32,
    pub WaitReason: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION {
    pub IdleTime: i64,
    pub KernelTime: i64,
    pub UserTime: i64,
    pub DpcTime: i64,
    pub InterruptTime: i64,
    pub InterruptCount: u32,
}

/// Fills `buf` (grown as needed) with the process table and walks it.
pub fn processes(buf: &mut Vec<u8>) -> Vec<ProcRaw> {
    loop {
        let mut needed = 0u32;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION_CLASS,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            let grow = (needed as usize).max(buf.len()) + (256 << 10); // processes appear between calls
            buf.resize(grow, 0);
            continue;
        }
        if status < 0 {
            return Vec::new();
        }
        break;
    }
    let mut out = Vec::with_capacity(400);
    let base = buf.as_ptr();
    let mut off = 0usize;
    loop {
        // SAFETY: the kernel wrote a chain of SYSTEM_PROCESS_INFORMATION records into buf,
        // each followed by NumberOfThreads SYSTEM_THREAD_INFORMATION records. The buffer is
        // 8-byte aligned at its start (Vec<u8> from the global allocator), and every record
        // offset the kernel produces is 8-byte aligned.
        let p = unsafe { &*(base.add(off) as *const SYSTEM_PROCESS_INFORMATION) };
        let pid = p.UniqueProcessId as u32;
        if pid != 0 {
            let name = if p.ImageName.Buffer.is_null() || p.ImageName.Length == 0 {
                if pid == 4 {
                    "System".to_string()
                } else {
                    format!("pid {pid}")
                }
            } else {
                let s = unsafe {
                    std::slice::from_raw_parts(p.ImageName.Buffer, p.ImageName.Length as usize / 2)
                };
                String::from_utf16_lossy(s)
            };
            let threads = unsafe {
                std::slice::from_raw_parts(
                    base.add(off + std::mem::size_of::<SYSTEM_PROCESS_INFORMATION>())
                        as *const SYSTEM_THREAD_INFORMATION,
                    p.NumberOfThreads as usize,
                )
            };
            let mut cs = 0u64;
            let mut running = 0u32;
            for t in threads {
                cs += t.ContextSwitches as u64;
                if t.ThreadState == THREAD_STATE_RUNNING {
                    running += 1;
                }
            }
            out.push(ProcRaw {
                pid,
                ppid: p.InheritedFromUniqueProcessId as u32,
                create_time: p.CreateTime as u64,
                name,
                working_set: p.WorkingSetSize as u64,
                private_bytes: p.PagefileUsage as u64,
                cpu_time: (p.UserTime + p.KernelTime) as u64,
                threads: p.NumberOfThreads,
                running_threads: Some(running),
                context_switches: Some(cs),
                page_faults: p.PageFaultCount as u64,
                hard_faults: Some(p.HardFaultCount as u64),
                io_read_bytes: p.ReadTransferCount as u64,
                io_write_bytes: p.WriteTransferCount as u64,
            });
        }
        if p.NextEntryOffset == 0 {
            break;
        }
        off += p.NextEntryOffset as usize;
    }
    out
}

/// Cumulative busy/total per logical core (current processor group).
pub fn cores() -> Vec<CoreRaw> {
    let mut info = vec![SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION::default(); 256];
    let mut ret = 0u32;
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION_CLASS,
            info.as_mut_ptr() as *mut c_void,
            (info.len() * std::mem::size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>()) as u32,
            &mut ret,
        )
    };
    if status < 0 {
        return Vec::new();
    }
    let n = ret as usize / std::mem::size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>();
    info[..n]
        .iter()
        .map(|c| {
            // KernelTime includes idle time.
            let total = (c.KernelTime + c.UserTime) as u64;
            CoreRaw {
                busy: total.saturating_sub(c.IdleTime as u64),
                total,
            }
        })
        .collect()
}

/// (physical total, physical used, commit total, commit limit) in bytes.
pub fn memory() -> (u64, u64, u64, u64) {
    let mut pi = PERFORMANCE_INFORMATION {
        cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    if unsafe { K32GetPerformanceInfo(&mut pi, pi.cb) } == 0 {
        return (0, 0, 0, 0);
    }
    let pg = pi.PageSize as u64;
    (
        pi.PhysicalTotal as u64 * pg,
        (pi.PhysicalTotal - pi.PhysicalAvailable) as u64 * pg,
        pi.CommitTotal as u64 * pg,
        pi.CommitLimit as u64 * pg,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn process_information_layout_matches_x64_phnt() {
        assert_eq!(size_of::<SYSTEM_PROCESS_INFORMATION>(), 0x100);
        assert_eq!(offset_of!(SYSTEM_PROCESS_INFORMATION, HardFaultCount), 0x10);
        assert_eq!(offset_of!(SYSTEM_PROCESS_INFORMATION, CreateTime), 0x20);
        assert_eq!(offset_of!(SYSTEM_PROCESS_INFORMATION, ImageName), 0x38);
        assert_eq!(
            offset_of!(SYSTEM_PROCESS_INFORMATION, UniqueProcessId),
            0x50
        );
        assert_eq!(
            offset_of!(SYSTEM_PROCESS_INFORMATION, InheritedFromUniqueProcessId),
            0x58
        );
        assert_eq!(offset_of!(SYSTEM_PROCESS_INFORMATION, PageFaultCount), 0x80);
        assert_eq!(offset_of!(SYSTEM_PROCESS_INFORMATION, WorkingSetSize), 0x90);
        assert_eq!(
            offset_of!(SYSTEM_PROCESS_INFORMATION, ReadTransferCount),
            0xE8
        );
        assert_eq!(size_of::<SYSTEM_THREAD_INFORMATION>(), 0x50);
        assert_eq!(offset_of!(SYSTEM_THREAD_INFORMATION, ContextSwitches), 0x40);
        assert_eq!(offset_of!(SYSTEM_THREAD_INFORMATION, ThreadState), 0x44);
        assert_eq!(size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>(), 48);
    }

    #[test]
    fn live_table_contains_this_process_with_sane_values() {
        let mut buf = vec![0u8; 4096]; // deliberately small: exercises the grow path
        let procs = processes(&mut buf);
        assert!(procs.len() > 20, "only {} processes", procs.len());
        let me = procs
            .iter()
            .find(|p| p.pid == std::process::id())
            .expect("own pid missing");
        assert!(
            me.name.to_lowercase().starts_with("osmosis"),
            "own name read as {:?}",
            me.name
        );
        assert!(me.threads >= 1);
        assert!(me.working_set > 1 << 20, "working set {}", me.working_set);
        assert!(me.create_time > 0);
        let parent = procs
            .iter()
            .find(|p| p.pid == me.ppid)
            .expect("parent of the test process missing");
        assert!(parent.create_time <= me.create_time);
        let total_pf: u64 = procs.iter().map(|p| p.page_faults).sum();
        let total_hf: u64 = procs.iter().map(|p| p.hard_faults.unwrap()).sum();
        assert!(
            total_hf <= total_pf,
            "hard faults ({total_hf}) exceed all faults ({total_pf}): HardFaultCount offset is wrong"
        );
        assert!(procs.iter().any(|p| p.name == "System" && p.pid == 4));
    }

    #[test]
    fn cores_and_memory_are_plausible() {
        let c = cores();
        assert_eq!(c.len(), std::thread::available_parallelism().unwrap().get());
        assert!(c.iter().all(|c| c.busy <= c.total && c.total > 0));
        let (total, used, commit, limit) = memory();
        assert!(
            total > 1 << 30 && used > 0 && used < total && commit <= limit,
            "{total} {used} {commit} {limit}"
        );
    }
}
