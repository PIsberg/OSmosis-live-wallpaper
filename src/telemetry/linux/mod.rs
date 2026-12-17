//! Linux telemetry from `/proc`, without root.
//!
//! - Process table: `/proc/<pid>/stat` (parent, start time, CPU time, page faults, threads,
//!   resident set), every thread's `task/<tid>/status` (running state, context switches; the
//!   leader's also gives anonymous and swapped memory, the analogue of Windows private bytes) and
//!   `/proc/<pid>/io` (bytes that reached storage). Kernel threads (`PF_KTHREAD`) are folded
//!   into one "kernel" process at pid 2, the way Windows shows a single System process.
//! - Per-core time: the `cpuN` lines of `/proc/stat`. Memory and commit: `/proc/meminfo`.
//! - NIC throughput: `/proc/net/dev`, loopback excluded.
//! - TCP: `/proc/net/tcp` and `tcp6`, ESTABLISHED rows, joined to their owner through the
//!   `socket:[inode]` links in `/proc/<pid>/fd`. The fd scan only runs when a connection with an
//!   unknown inode appears, and stops once every new inode is found.
//! - Hostnames: reverse DNS through `getnameinfo` unless `--no-resolve`. Linux has no DNS
//!   cache that can be read without sending a query, so there is no cache step as on Windows.
//!
//! Without root, `/proc/<pid>/io` and `/proc/<pid>/fd` of other users' processes are not
//! readable: their disk rates read as zero and their connections are not shown.

mod dns;
pub mod parse;

use crate::model::*;
use crate::telemetry::TelemetryProvider;
use crate::telemetry::resolve::Resolver;
use std::collections::{HashMap, HashSet};
use std::io::Read;

pub struct ProcfsProvider {
    /// 100 ns units per clock tick.
    tick: u64,
    page: u64,
    buf: String,
    /// socket inode -> owning pid, kept while the connection lives.
    owners: HashMap<u64, u32>,
    /// Inodes a full fd scan could not attribute (another user's process); not searched again.
    unowned: HashSet<u64>,
    resolver: Option<Resolver>,
}

impl ProcfsProvider {
    pub fn new(resolve: bool) -> Self {
        // SAFETY: sysconf only reads configuration values.
        let (hz, page) = unsafe {
            (
                libc::sysconf(libc::_SC_CLK_TCK),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        let hz = if hz > 0 { hz as u64 } else { 100 };
        ProcfsProvider {
            tick: 10_000_000 / hz,
            page: if page > 0 { page as u64 } else { 4096 },
            buf: String::with_capacity(4096),
            owners: HashMap::new(),
            unowned: HashSet::new(),
            resolver: resolve.then(|| Resolver::new(dns::reverse)),
        }
    }

    /// Reads a /proc file into the reusable buffer. `None` when it is gone or not readable.
    fn read(&mut self, path: &str) -> Option<&str> {
        self.buf.clear();
        std::fs::File::open(path)
            .ok()?
            .read_to_string(&mut self.buf)
            .ok()?;
        Some(&self.buf)
    }

    /// One process, or `None` when it exited while being read.
    fn process(&mut self, pid: u32, kernel: &mut Option<ProcRaw>) -> Option<ProcRaw> {
        let st = parse::stat(self.read(&format!("/proc/{pid}/stat"))?)?;
        let cpu_time = (st.utime + st.stime) * self.tick;
        if st.flags & parse::PF_KTHREAD != 0 {
            let k = kernel.get_or_insert_with(|| ProcRaw {
                pid: 2,
                name: "kernel".into(),
                running_threads: Some(0),
                context_switches: Some(0),
                hard_faults: Some(0),
                create_time: u64::MAX,
                ..Default::default()
            });
            let ctxt = self
                .read(&format!("/proc/{pid}/status"))
                .map(|s| parse::status(s).ctxt)
                .unwrap_or(0);
            k.cpu_time += cpu_time;
            k.threads += 1;
            k.create_time = k.create_time.min(st.starttime);
            *k.running_threads.as_mut().unwrap() += (st.state == b'R') as u32;
            *k.context_switches.as_mut().unwrap() += ctxt;
            return None;
        }
        let (mut running, mut ctxt, mut private_kb, mut threads) = (0u32, 0u64, 0u64, 0u32);
        if let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) {
            for t in tasks.flatten() {
                let Some(tid) = t.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                    continue;
                };
                let Some(s) = self.read(&format!("/proc/{pid}/task/{tid}/status")) else {
                    continue;
                };
                let s = parse::status(s);
                threads += 1;
                running += s.running as u32;
                ctxt += s.ctxt;
                if tid == pid {
                    private_kb = s.rss_anon_kb + s.swap_kb;
                }
            }
        }
        let (io_r, io_w) = self
            .read(&format!("/proc/{pid}/io"))
            .map(parse::io)
            .unwrap_or((0, 0));
        Some(ProcRaw {
            pid,
            ppid: st.ppid,
            create_time: st.starttime,
            name: st.comm,
            working_set: st.rss_pages * self.page,
            private_bytes: private_kb * 1024,
            cpu_time,
            threads: threads.max(st.threads),
            running_threads: Some(running),
            context_switches: Some(ctxt),
            page_faults: st.minflt + st.majflt,
            hard_faults: Some(st.majflt),
            io_read_bytes: io_r,
            io_write_bytes: io_w,
        })
    }

    /// Finds the owners of `wanted` socket inodes by walking `/proc/<pid>/fd`, earlier owners
    /// first (a process that had one connection usually opens the next). Stops when all are found.
    fn find_owners(&mut self, mut wanted: HashSet<u64>) {
        let mut pids: Vec<u32> = pids();
        let likely: HashSet<u32> = self.owners.values().copied().collect();
        pids.sort_by_key(|p| !likely.contains(p));
        for pid in pids {
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                let Ok(link) = std::fs::read_link(fd.path()) else {
                    continue;
                };
                if let Some(inode) = link.to_str().and_then(parse::socket_inode)
                    && wanted.remove(&inode)
                {
                    self.owners.insert(inode, pid);
                }
            }
            if wanted.is_empty() {
                return;
            }
        }
        self.unowned.extend(wanted);
    }
}

fn pids() -> Vec<u32> {
    std::fs::read_dir("/proc")
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

impl TelemetryProvider for ProcfsProvider {
    fn caps(&self) -> Caps {
        Caps {
            provider: "procfs",
            threads: true,
            thread_states: true,
            context_switches: true,
            hard_faults: true,
            tcp: true,
            net_throughput: true,
            per_core: true,
            kernel_events: false,
        }
    }

    fn fast(&mut self) -> FastRaw {
        let tick = self.tick;
        let cores = self
            .read("/proc/stat")
            .map(parse::cpus)
            .unwrap_or_default()
            .into_iter()
            .map(|c| CoreRaw {
                busy: c.busy * tick,
                total: c.total * tick,
            })
            .collect();
        let m = self
            .read("/proc/meminfo")
            .map(parse::meminfo)
            .unwrap_or_default();
        let net = self.read("/proc/net/dev").map(parse::net_dev);
        FastRaw {
            cores,
            mem_total: m.total_kb * 1024,
            mem_used: m.total_kb.saturating_sub(m.available_kb) * 1024,
            commit_total: m.committed_kb * 1024,
            commit_limit: m.commit_limit_kb * 1024,
            net_rx: net.map(|n| n.0),
            net_tx: net.map(|n| n.1),
        }
    }

    fn procs(&mut self) -> Vec<ProcRaw> {
        let mut kernel = None;
        let mut out: Vec<ProcRaw> = pids()
            .into_iter()
            .filter_map(|pid| self.process(pid, &mut kernel))
            .collect();
        // Children of kthreadd are folded into the kernel row too, so nothing points at a pid
        // that is not in the table.
        out.extend(kernel);
        out
    }

    fn conns(&mut self) -> Vec<ConnRaw> {
        let mut rows = Vec::new();
        for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Some(s) = self.read(path) {
                rows.extend(parse::tcp(s));
            }
        }
        let live: HashSet<u64> = rows.iter().map(|r| r.inode).collect();
        self.owners.retain(|i, _| live.contains(i));
        self.unowned.retain(|i| live.contains(i));
        let wanted: HashSet<u64> = live
            .iter()
            .filter(|i| **i != 0 && !self.owners.contains_key(i) && !self.unowned.contains(i))
            .copied()
            .collect();
        if !wanted.is_empty() {
            self.find_owners(wanted);
        }
        let conns: Vec<ConnRaw> = rows
            .into_iter()
            .filter_map(|r| {
                Some(ConnRaw {
                    pid: *self.owners.get(&r.inode)?,
                    local_ip: r.local_ip,
                    local_port: r.local_port,
                    remote_ip: r.remote_ip,
                    remote_port: r.remote_port,
                })
            })
            .collect();
        if let Some(r) = self.resolver.as_mut() {
            for c in &conns {
                r.ask(c.remote_ip);
            }
        }
        conns
    }

    fn dns(&mut self) -> Vec<(std::net::IpAddr, String)> {
        self.resolver.as_mut().map(|r| r.take()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn me(p: &mut ProcfsProvider) -> ProcRaw {
        let pid = std::process::id();
        p.procs()
            .into_iter()
            .find(|r| r.pid == pid)
            .expect("the test process is in its own process table")
    }

    #[test]
    fn sees_its_own_process_threads_and_cpu_time() {
        let mut p = ProcfsProvider::new(false);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = stop.clone();
        let spinner = std::thread::spawn(move || {
            while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                std::hint::spin_loop();
            }
        });
        let a = me(&mut p);
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(300) {
            std::hint::spin_loop();
        }
        let b = me(&mut p);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        spinner.join().unwrap();
        assert!(b.threads >= 2, "threads: {}", b.threads);
        assert!(
            b.running_threads.unwrap() >= 1,
            "this thread is running while it reads"
        );
        // 300 ms of two spinning threads is at least 0.3 s of CPU, in 100 ns units
        assert!(
            b.cpu_time - a.cpu_time >= 2_000_000,
            "cpu time grew by {}",
            b.cpu_time - a.cpu_time
        );
        assert!(b.context_switches.unwrap() > 0);
        assert!(b.working_set > 0 && b.private_bytes > 0);
        assert_eq!(a.create_time, b.create_time, "start time is stable");
        assert_eq!(b.ppid, std::os::unix::process::parent_id());
    }

    #[test]
    fn touching_new_memory_counts_page_faults() {
        let mut p = ProcfsProvider::new(false);
        let before = me(&mut p).page_faults;
        let mut v = vec![0u8; 64 << 20];
        for i in (0..v.len()).step_by(4096) {
            v[i] = 1;
        }
        std::hint::black_box(&v);
        let after = me(&mut p).page_faults;
        // 64 MiB is 16384 pages of 4 KiB; huge pages may cut that, but never to under 30
        assert!(
            after - before >= 30,
            "page faults grew by {}",
            after - before
        );
    }

    #[test]
    fn a_loopback_connection_belongs_to_this_process_on_both_ends() {
        let mut p = ProcfsProvider::new(false);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let _c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let _s = l.accept().unwrap();
        let mine: Vec<ConnRaw> = p
            .conns()
            .into_iter()
            .filter(|c| c.local_port == port || c.remote_port == port)
            .collect();
        assert_eq!(mine.len(), 2, "both ends: {mine:?}");
        assert!(mine.iter().all(|c| c.pid == std::process::id()));
        // the owner is cached, so a second call finds it without a scan
        assert_eq!(p.conns().iter().filter(|c| c.local_port == port).count(), 1);
    }

    #[test]
    fn cores_cover_the_machine_and_advance() {
        let mut p = ProcfsProvider::new(false);
        let a = p.fast();
        std::thread::sleep(Duration::from_millis(120));
        let b = p.fast();
        let n = std::thread::available_parallelism().unwrap().get();
        assert!(
            b.cores.len() >= n,
            "{} cores for {n} threads",
            b.cores.len()
        );
        assert!(b.cores.iter().all(|c| c.busy <= c.total));
        let grew: u64 = b
            .cores
            .iter()
            .zip(&a.cores)
            .map(|(b, a)| b.total - a.total)
            .sum();
        assert!(grew > 0);
        assert!(b.mem_total > 0 && b.mem_used > 0 && b.mem_used <= b.mem_total);
        assert!(b.commit_limit > 0);
    }

    #[test]
    fn kernel_threads_fold_into_one_row_at_pid_2() {
        let mut p = ProcfsProvider::new(false);
        let rows = p.procs();
        let pids: HashSet<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids.len(), rows.len(), "one row per pid");
        match rows.iter().find(|r| r.pid == 2) {
            // a container's pid namespace shows no kernel threads at all
            None => assert!(rows.iter().all(|r| r.ppid != 2)),
            Some(k) => {
                assert_eq!(k.name, "kernel");
                assert!(k.threads >= 1);
                assert!(
                    rows.iter().all(|r| r.ppid != 2 || r.pid == 2),
                    "a kernel thread escaped the fold"
                );
            }
        }
    }
}
