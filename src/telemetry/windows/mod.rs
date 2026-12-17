//! Windows telemetry without admin rights.
//!
//! - Process table, threads, context switches, hard faults, IO: one
//!   `NtQuerySystemInformation(SystemProcessInformation)` call per second. No per-process
//!   `OpenProcess`, so it also sees protected and elevated processes.
//! - Per-core time: `SystemProcessorPerformanceInformation`.
//! - Memory and commit: `GetPerformanceInfo`.
//! - TCP: `GetExtendedTcpTable` (v4 and v6, owner PID), diffed by the engine. Connections that
//!   open and close between two polls are not seen; that needs ETW (admin), see README.
//! - NIC throughput: sysinfo's network counters.
//! - Hostnames: the DNS client cache, read without sending queries, plus reverse DNS for
//!   public addresses unless `--no-resolve` (`dns.rs`).

mod dns;
mod net;
mod nt;

use crate::model::*;
use crate::telemetry::TelemetryProvider;
use crate::telemetry::resolve::Resolver;

pub struct NtProvider {
    buf: Vec<u8>,
    networks: Option<sysinfo::Networks>,
    net_at: Option<std::time::Instant>,
    net: (Option<u64>, Option<u64>),
    resolver: Option<Resolver>,
}

impl NtProvider {
    pub fn new(resolve: bool) -> Self {
        NtProvider {
            buf: vec![0u8; 1 << 20],
            networks: sysinfo::Networks::new_with_refreshed_list().ok(),
            net_at: None,
            net: (None, None),
            resolver: resolve.then(|| Resolver::new(dns::reverse)),
        }
    }
}

impl TelemetryProvider for NtProvider {
    fn caps(&self) -> Caps {
        Caps {
            provider: "nt",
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
        let cores = nt::cores();
        let (mem_total, mem_used, commit_total, commit_limit) = nt::memory();
        // NIC counters cost ~7 ms per refresh (measured with `osmosis bench`), more than the
        // rest of the fast sample combined, so they refresh at 1 Hz and are reused in between.
        if self
            .net_at
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(950))
        {
            if let Some(n) = self.networks.as_mut() {
                n.refresh(false);
                self.net = (
                    Some(n.values().map(|d| d.total_received()).sum()),
                    Some(n.values().map(|d| d.total_transmitted()).sum()),
                );
            }
            self.net_at = Some(std::time::Instant::now());
        }
        FastRaw {
            cores,
            mem_total,
            mem_used,
            commit_total,
            commit_limit,
            net_rx: self.net.0,
            net_tx: self.net.1,
        }
    }

    fn procs(&mut self) -> Vec<ProcRaw> {
        nt::processes(&mut self.buf)
    }

    fn conns(&mut self) -> Vec<ConnRaw> {
        let conns = net::tcp_established();
        if let Some(r) = self.resolver.as_mut() {
            for c in &conns {
                r.ask(c.remote_ip);
            }
        }
        conns
    }

    fn dns(&mut self) -> Vec<(std::net::IpAddr, String)> {
        // reverse-DNS answers first, so a cached forward name (more specific) wins in the engine
        let mut names = self.resolver.as_mut().map(|r| r.take()).unwrap_or_default();
        names.extend(dns::cached_names());
        names
    }
}
