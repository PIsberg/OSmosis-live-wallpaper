//! Portable provider on top of the `sysinfo` crate: the Linux / macOS path until a native
//! provider (procfs + eBPF on Linux) lands, and a cross-check on Windows (`--provider portable`).
//!
//! sysinfo reports usage percentages rather than cumulative times, so this adapter integrates
//! them back into cumulative counters to keep the engine OS-neutral. No thread states, no
//! context switches, no hard faults, no TCP table: the frontend is told via `Caps`.

use crate::model::*;
use crate::telemetry::TelemetryProvider;
use std::time::Instant;
use sysinfo::{Networks, ProcessRefreshKind, ProcessesToUpdate, System};

/// Only what the engine uses. sysinfo's default refresh also reads command lines, executable
/// paths and environments: measured on Windows with `osmosis bench --provider portable`, that
/// was 43 ms per process-table refresh.
fn refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_disk_usage()
}

pub struct PortableProvider {
    sys: System,
    networks: Option<Networks>,
    net_at: Option<Instant>,
    net: (Option<u64>, Option<u64>),
    last_fast: Instant,
    last_procs: Instant,
    cores: Vec<CoreRaw>,
    cpu_time: std::collections::HashMap<(u32, u64), u64>,
}

impl PortableProvider {
    pub fn new() -> Self {
        let mut sys = System::new().expect("sysinfo: cannot read system information");
        sys.refresh_cpu_usage();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        let n = sys.cpus().len();
        PortableProvider {
            sys,
            networks: Networks::new_with_refreshed_list().ok(),
            net_at: None,
            net: (None, None),
            last_fast: Instant::now(),
            last_procs: Instant::now(),
            cores: vec![CoreRaw::default(); n],
            cpu_time: Default::default(),
        }
    }
}

impl TelemetryProvider for PortableProvider {
    fn caps(&self) -> Caps {
        Caps {
            provider: "portable",
            threads: false,
            thread_states: false,
            context_switches: false,
            hard_faults: false,
            tcp: false,
            net_throughput: true,
            per_core: true,
            kernel_events: false,
        }
    }

    fn fast(&mut self) -> FastRaw {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let dt = (self.last_fast.elapsed().as_secs_f64() * 1e7) as u64;
        self.last_fast = Instant::now();
        for (c, cpu) in self.cores.iter_mut().zip(self.sys.cpus()) {
            c.busy += (cpu.usage() as f64 / 100.0 * dt as f64) as u64;
            c.total += dt;
        }
        // NIC counters refresh at 1 Hz (about 7 ms each on Windows); the engine handles repeats.
        if self.net_at.is_none_or(|t| t.elapsed().as_millis() >= 950) {
            if let Some(n) = self.networks.as_mut() {
                n.refresh(false);
                self.net = (
                    Some(n.values().map(|d| d.total_received()).sum()),
                    Some(n.values().map(|d| d.total_transmitted()).sum()),
                );
            }
            self.net_at = Some(Instant::now());
        }
        let (rx, tx) = self.net;
        FastRaw {
            cores: self.cores.clone(),
            mem_total: self.sys.total_memory(),
            mem_used: self.sys.used_memory(),
            commit_total: self.sys.used_memory() + self.sys.used_swap(),
            commit_limit: self.sys.total_memory() + self.sys.total_swap(),
            net_rx: rx,
            net_tx: tx,
        }
    }

    fn procs(&mut self) -> Vec<ProcRaw> {
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        let dt = self.last_procs.elapsed().as_secs_f64();
        self.last_procs = Instant::now();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (pid, p) in self.sys.processes() {
            let pid = pid.as_u32();
            // On Linux sysinfo also lists every thread (a task) as a process.
            if pid == 0 || p.thread_kind().is_some() {
                continue;
            }
            let key = (pid, p.start_time());
            seen.insert(key);
            let acc = self.cpu_time.entry(key).or_insert(0);
            *acc += (p.cpu_usage() as f64 / 100.0 * dt * 1e7) as u64;
            let du = p.disk_usage();
            out.push(ProcRaw {
                pid,
                ppid: p.parent().map(|x| x.as_u32()).unwrap_or(0),
                create_time: p.start_time(),
                name: p.name().to_string_lossy().into_owned(),
                working_set: p.memory(),
                private_bytes: p.memory(),
                cpu_time: *acc,
                threads: 1,
                running_threads: None,
                context_switches: None,
                page_faults: 0,
                hard_faults: None,
                io_read_bytes: du.total_read_bytes,
                io_write_bytes: du.total_written_bytes,
            });
        }
        self.cpu_time.retain(|k, _| seen.contains(k));
        out
    }

    fn conns(&mut self) -> Vec<ConnRaw> {
        Vec::new()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// sysinfo lists every Linux thread as a process of its own; measured under load before the
    /// fix: 1310 "processes" for 310 real ones.
    #[test]
    fn threads_are_not_listed_as_processes() {
        let (tid_tx, tid_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let h = std::thread::spawn(move || {
            // SAFETY: gettid has no preconditions.
            tid_tx.send(unsafe { libc::gettid() } as u32).unwrap();
            let _ = done_rx.recv();
        });
        let tid = tid_rx.recv().unwrap();
        let pids: Vec<u32> = PortableProvider::new()
            .procs()
            .iter()
            .map(|r| r.pid)
            .collect();
        drop(done_tx);
        h.join().unwrap();
        assert!(pids.contains(&std::process::id()));
        assert!(!pids.contains(&tid), "thread {tid} is listed as a process");
    }
}
