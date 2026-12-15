//! Turns raw cumulative counters into rates, stable identities and events.
//!
//! Pure and deterministic: time is passed in, so every rule here is unit-tested with the mock
//! provider and hand-built snapshots (PID reuse, spawn and exit in one tick, counter resets).

use crate::model::*;
use std::collections::HashMap;
use std::net::IpAddr;

struct Prev {
    pid: u32,
    name: String,
    cpu_time: u64,
    cs: Option<u64>,
    io_r: u64,
    io_w: u64,
    pf: u64,
    hf: Option<u64>,
}

#[derive(Default, Clone, Copy, Debug)]
struct SysRates {
    cs: f32,
    pf: f32,
    hf: f32,
    io_r: f32,
    io_w: f32,
}

pub struct Engine {
    ncpu: usize,
    next_id: u64,
    ids: HashMap<(u32, u64), u64>,
    prev: HashMap<u64, Prev>,
    prev_t: Option<f64>,
    pid_to_id: HashMap<u32, u64>,
    /// Canonical connections (one half of each loopback pair) -> loopback peer pid (0 = none).
    conn_canon: HashMap<ConnRaw, u32>,
    primed_procs: bool,
    primed_conns: bool,
    prev_fast: Option<(f64, FastRaw)>,
    /// (t, rx, tx) when the NIC counters last changed, and the rate measured then.
    net_prev: Option<(f64, u64, u64)>,
    net_rate: (f32, f32),
    sys: SysRates,
    seq: u64,
    /// Remote IP -> hostname, learned from the provider's DNS cache. Sticky: a cache entry
    /// expires with its TTL long before a connection to that address closes.
    names: HashMap<IpAddr, String>,
}

/// Names kept before the map is pruned to the addresses still in use.
const MAX_NAMES: usize = 8192;

fn rate(cur: u64, prev: u64, dt: f64) -> f32 {
    // saturating: a counter that went backwards (reset, wrap, provider quirk) reads as 0, never as a spike
    (cur.saturating_sub(prev) as f64 / dt) as f32
}

/// Keeps every non-loopback connection, and one half of each loopback pair (the side with the
/// lower (local_port, pid)), mapped to the peer's pid. A loopback connection whose other end is
/// not in the table is kept with peer 0.
fn canonicalize(raws: &[ConnRaw]) -> HashMap<ConnRaw, u32> {
    let by_local: HashMap<(IpAddr, u16), u32> = raws
        .iter()
        .map(|c| ((c.local_ip, c.local_port), c.pid))
        .collect();
    let mut out = HashMap::with_capacity(raws.len());
    for c in raws {
        if !c.remote_ip.is_loopback() {
            out.insert(c.clone(), 0);
            continue;
        }
        match by_local.get(&(c.remote_ip, c.remote_port)) {
            Some(&peer) if (c.local_port, c.pid) > (c.remote_port, peer) => {}
            Some(&peer) => {
                out.insert(c.clone(), peer);
            }
            None => {
                out.insert(c.clone(), 0);
            }
        }
    }
    out
}

impl Engine {
    pub fn new(ncpu: usize) -> Self {
        Engine {
            ncpu: ncpu.max(1),
            next_id: 0,
            ids: HashMap::new(),
            prev: HashMap::new(),
            prev_t: None,
            pid_to_id: HashMap::new(),
            conn_canon: HashMap::new(),
            names: HashMap::new(),
            primed_procs: false,
            primed_conns: false,
            prev_fast: None,
            net_prev: None,
            net_rate: (0.0, 0.0),
            sys: SysRates::default(),
            seq: 0,
        }
    }

    pub fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Ingest a full process table taken at time `t` (seconds). Returns rows sorted by working set,
    /// and spawn/exit events (none for the very first table).
    pub fn procs(&mut self, t: f64, raws: &[ProcRaw]) -> (Vec<ProcRow>, Vec<Event>) {
        let dt = self.prev_t.map(|p| t - p).filter(|d| *d > 1e-6);

        let mut cur: HashMap<u64, usize> = HashMap::with_capacity(raws.len());
        let mut by_pid: HashMap<u32, (u64, u64)> = HashMap::with_capacity(raws.len());
        let mut new_ids = Vec::new();
        for (i, r) in raws.iter().enumerate() {
            let next_id = &mut self.next_id;
            let id = *self.ids.entry((r.pid, r.create_time)).or_insert_with(|| {
                *next_id += 1;
                new_ids.push(*next_id);
                *next_id
            });
            cur.insert(id, i);
            by_pid.insert(r.pid, (id, r.create_time));
        }

        let mut rows = Vec::with_capacity(raws.len());
        let mut parents = HashMap::with_capacity(raws.len());
        let mut sys = SysRates::default();
        for r in raws {
            let id = self.ids[&(r.pid, r.create_time)];
            // A parent must have started no later than its child, or the PID was reused.
            let parent = by_pid
                .get(&r.ppid)
                .filter(|(pid_id, pc)| *pid_id != id && *pc <= r.create_time)
                .map(|x| x.0)
                .unwrap_or(0);
            parents.insert(id, parent);
            let (mut cpu, mut cs, mut ior, mut iow, mut hf) = (0f32, 0f32, 0f32, 0f32, 0f32);
            if let (Some(dt), Some(p)) = (dt, self.prev.get(&id)) {
                cpu = ((r.cpu_time.saturating_sub(p.cpu_time) as f64 * 1e-7 / dt)
                    / self.ncpu as f64)
                    .clamp(0.0, 1.0) as f32;
                cs = match (r.context_switches, p.cs) {
                    (Some(c), Some(pc)) => rate(c, pc, dt),
                    _ => 0.0,
                };
                ior = rate(r.io_read_bytes, p.io_r, dt);
                iow = rate(r.io_write_bytes, p.io_w, dt);
                hf = match (r.hard_faults, p.hf) {
                    (Some(c), Some(pc)) => rate(c, pc, dt),
                    _ => 0.0,
                };
                sys.cs += cs;
                sys.pf += rate(r.page_faults, p.pf, dt);
                sys.hf += hf;
                sys.io_r += ior;
                sys.io_w += iow;
            }
            rows.push(ProcRow(
                id,
                parent,
                r.pid,
                r.name.clone(),
                r.working_set,
                cpu,
                r.threads,
                r.running_threads.unwrap_or(0),
                cs,
                ior,
                iow,
                hf,
                r.private_bytes,
            ));
        }
        rows.sort_by(|a, b| b.4.cmp(&a.4).then(a.0.cmp(&b.0)));

        let mut events = Vec::new();
        if self.primed_procs {
            for id in &new_ids {
                let r = &raws[cur[id]];
                events.push(Event::Spawn {
                    id: *id,
                    pid: r.pid,
                    parent: parents[id],
                    name: r.name.clone(),
                });
            }
            let mut gone: Vec<_> = self
                .prev
                .iter()
                .filter(|(id, _)| !cur.contains_key(id))
                .collect();
            gone.sort_by_key(|(id, _)| **id);
            for (id, p) in gone {
                events.push(Event::Exit {
                    id: *id,
                    pid: p.pid,
                    name: p.name.clone(),
                });
            }
        }

        self.ids.retain(|_, id| cur.contains_key(id));
        self.prev = raws
            .iter()
            .map(|r| {
                (
                    self.ids[&(r.pid, r.create_time)],
                    Prev {
                        pid: r.pid,
                        name: r.name.clone(),
                        cpu_time: r.cpu_time,
                        cs: r.context_switches,
                        io_r: r.io_read_bytes,
                        io_w: r.io_write_bytes,
                        pf: r.page_faults,
                        hf: r.hard_faults,
                    },
                )
            })
            .collect();
        self.pid_to_id = by_pid.into_iter().map(|(pid, (id, _))| (pid, id)).collect();
        if dt.is_some() {
            self.sys = sys;
        }
        self.prev_t = Some(t);
        self.primed_procs = true;
        (rows, events)
    }

    /// Ingest the established-connection table. Call after `procs` so PIDs map to current ids.
    /// Loopback pairs (both ends local) collapse into one row carrying the peer's process id.
    /// Learns (ip, hostname) pairs; later pairs for the same address win.
    pub fn learn_names(&mut self, pairs: Vec<(IpAddr, String)>) {
        self.names.extend(pairs);
        if self.names.len() > MAX_NAMES {
            let live: std::collections::HashSet<IpAddr> =
                self.conn_canon.keys().map(|c| c.remote_ip).collect();
            self.names.retain(|ip, _| live.contains(ip));
        }
    }

    fn host(&self, ip: &IpAddr) -> String {
        self.names.get(ip).cloned().unwrap_or_default()
    }

    pub fn conns(&mut self, raws: &[ConnRaw]) -> (Vec<ConnRow>, Vec<Event>) {
        let canon = canonicalize(raws);
        let id_of = |pid: u32| self.pid_to_id.get(&pid).copied().unwrap_or(0);
        let mut sorted: Vec<(&ConnRaw, &u32)> = canon.iter().collect();
        sorted.sort();
        let rows = sorted
            .iter()
            .map(|(c, peer)| {
                let peer_id = if **peer == 0 { 0 } else { id_of(**peer) };
                ConnRow(
                    id_of(c.pid),
                    c.remote_ip.to_string(),
                    c.remote_port,
                    c.local_port,
                    peer_id,
                    self.host(&c.remote_ip),
                )
            })
            .collect();

        let mut events = Vec::new();
        if self.primed_conns {
            for (c, _) in &sorted {
                if !self.conn_canon.contains_key(*c) {
                    events.push(Event::Open {
                        id: id_of(c.pid),
                        ip: c.remote_ip.to_string(),
                        port: c.remote_port,
                        lport: c.local_port,
                        host: self.host(&c.remote_ip),
                    });
                }
            }
            let mut closed: Vec<&ConnRaw> = self
                .conn_canon
                .keys()
                .filter(|c| !canon.contains_key(*c))
                .collect();
            closed.sort();
            for c in closed {
                events.push(Event::Close {
                    id: id_of(c.pid),
                    ip: c.remote_ip.to_string(),
                    port: c.remote_port,
                    lport: c.local_port,
                });
            }
        }
        self.conn_canon = canon;
        self.primed_conns = true;
        (rows, events)
    }

    /// Ingest the fast sample. System-wide rates that come from the process table (context
    /// switches, faults, IO) are the latest 1 Hz values.
    pub fn fast(&mut self, t: f64, f: FastRaw) -> TickBody {
        let mut cores = vec![0f32; f.cores.len()];
        if let Some((_, pf)) = &self.prev_fast
            && pf.cores.len() == f.cores.len()
        {
            for (i, (c, p)) in f.cores.iter().zip(&pf.cores).enumerate() {
                let total = c.total.saturating_sub(p.total);
                if total > 0 {
                    cores[i] = (c.busy.saturating_sub(p.busy) as f64 / total as f64).clamp(0.0, 1.0)
                        as f32;
                }
            }
        }
        // Providers may cache NIC counters between ticks, so measure across actual changes,
        // and fall to zero when the counters have not moved for a while.
        if let (Some(rx), Some(tx)) = (f.net_rx, f.net_tx) {
            match self.net_prev {
                Some((pt, prx, ptx)) if (rx, tx) != (prx, ptx) => {
                    let dt = t - pt;
                    if dt > 1e-6 {
                        self.net_rate = (rate(rx, prx, dt), rate(tx, ptx, dt));
                    }
                    self.net_prev = Some((t, rx, tx));
                }
                Some((pt, _, _)) if t - pt > 2.5 => self.net_rate = (0.0, 0.0),
                Some(_) => {}
                None => self.net_prev = Some((t, rx, tx)),
            }
        }
        let (rx, tx) = self.net_rate;
        let cpu = if cores.is_empty() {
            0.0
        } else {
            cores.iter().sum::<f32>() / cores.len() as f32
        };
        let body = TickBody {
            seq: 0,
            t: t * 1000.0,
            cores,
            cpu,
            mem_used: f.mem_used,
            mem_total: f.mem_total,
            commit: f.commit_total,
            commit_limit: f.commit_limit,
            cs: self.sys.cs,
            pf: self.sys.pf,
            hf: self.sys.hf,
            io_r: self.sys.io_r,
            io_w: self.sys.io_w,
            rx,
            tx,
            self_ms: 0.0,
            procs: self.prev.len(),
            conns: self.conn_canon.len(),
        };
        self.prev_fast = Some((t, f));
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::{TelemetryProvider, mock::MockProvider};
    use std::collections::HashSet;
    use std::net::Ipv4Addr;

    fn p(pid: u32, ppid: u32, create: u64, name: &str) -> ProcRaw {
        ProcRaw {
            pid,
            ppid,
            create_time: create,
            name: name.into(),
            threads: 1,
            ..Default::default()
        }
    }

    fn id_of(rows: &[ProcRow], pid: u32) -> u64 {
        rows.iter().find(|r| r.2 == pid).unwrap().0
    }

    #[test]
    fn first_table_is_silent_then_spawn_carries_parent() {
        let mut e = Engine::new(4);
        let (rows, ev) = e.procs(0.0, &[p(1, 0, 10, "init"), p(2, 1, 20, "shell")]);
        assert!(
            ev.is_empty(),
            "first snapshot must not report every process as spawned"
        );
        let shell = id_of(&rows, 2);
        let (rows, ev) = e.procs(
            1.0,
            &[
                p(1, 0, 10, "init"),
                p(2, 1, 20, "shell"),
                p(3, 2, 30, "app"),
            ],
        );
        assert_eq!(
            ev,
            vec![Event::Spawn {
                id: id_of(&rows, 3),
                pid: 3,
                parent: shell,
                name: "app".into()
            }]
        );
    }

    #[test]
    fn exit_is_reported_with_its_name() {
        let mut e = Engine::new(1);
        let (rows, _) = e.procs(0.0, &[p(1, 0, 10, "init"), p(7, 1, 20, "worker")]);
        let w = id_of(&rows, 7);
        let (_, ev) = e.procs(1.0, &[p(1, 0, 10, "init")]);
        assert_eq!(
            ev,
            vec![Event::Exit {
                id: w,
                pid: 7,
                name: "worker".into()
            }]
        );
    }

    #[test]
    fn pid_reuse_is_an_exit_plus_a_spawn_with_a_new_id() {
        let mut e = Engine::new(1);
        let (rows, _) = e.procs(0.0, &[p(1, 0, 10, "init"), p(7, 1, 20, "old")]);
        let old = id_of(&rows, 7);
        let (rows, ev) = e.procs(1.0, &[p(1, 0, 10, "init"), p(7, 1, 99, "new")]);
        let new = id_of(&rows, 7);
        assert_ne!(old, new);
        assert!(ev.contains(&Event::Exit {
            id: old,
            pid: 7,
            name: "old".into()
        }));
        assert!(
            ev.iter()
                .any(|x| matches!(x, Event::Spawn { id, .. } if *id == new))
        );
    }

    #[test]
    fn a_parent_younger_than_its_child_is_a_reused_pid_not_a_parent() {
        let mut e = Engine::new(1);
        // child (pid 5) claims ppid 3, but pid 3 now belongs to a process started later
        let (rows, _) = e.procs(0.0, &[p(3, 0, 500, "impostor"), p(5, 3, 100, "orphan")]);
        assert_eq!(rows.iter().find(|r| r.2 == 5).unwrap().1, 0);
    }

    #[test]
    fn cpu_is_a_fraction_of_the_whole_machine() {
        let mut e = Engine::new(4);
        let mut a = p(1, 0, 1, "busy");
        e.procs(0.0, std::slice::from_ref(&a));
        a.cpu_time = 10_000_000; // one full core-second
        let (rows, _) = e.procs(1.0, &[a]);
        assert!(
            (rows[0].5 - 0.25).abs() < 1e-6,
            "one core of four is 25%, got {}",
            rows[0].5
        );
    }

    #[test]
    fn counters_going_backwards_read_as_zero_not_a_spike() {
        let mut e = Engine::new(1);
        let mut a = p(1, 0, 1, "x");
        a.cpu_time = 50_000_000;
        a.io_read_bytes = 1 << 30;
        a.context_switches = Some(1_000_000);
        e.procs(0.0, std::slice::from_ref(&a));
        a.cpu_time = 10;
        a.io_read_bytes = 5;
        a.context_switches = Some(3);
        let (rows, _) = e.procs(1.0, &[a]);
        assert_eq!((rows[0].5, rows[0].8, rows[0].9), (0.0, 0.0, 0.0));
    }

    fn c(pid: u32, lip: [u8; 4], lport: u16, rip: [u8; 4], rport: u16) -> ConnRaw {
        ConnRaw {
            pid,
            local_ip: Ipv4Addr::from(lip).into(),
            local_port: lport,
            remote_ip: Ipv4Addr::from(rip).into(),
            remote_port: rport,
        }
    }

    #[test]
    fn hostnames_attach_to_connections_and_outlive_the_dns_cache() {
        let mut e = Engine::new(1);
        let (rows, _) = e.procs(0.0, &[p(10, 0, 1, "browser")]);
        let b = id_of(&rows, 10);
        let gh: IpAddr = "140.82.112.5".parse().unwrap();
        let other: IpAddr = "93.184.215.14".parse().unwrap();
        let c = |ip: IpAddr, lport| ConnRaw {
            pid: 10,
            local_ip: "10.0.0.2".parse().unwrap(),
            local_port: lport,
            remote_ip: ip,
            remote_port: 443,
        };
        let (rows, _) = e.conns(&[c(gh, 50000)]);
        assert_eq!(rows[0].5, "", "no name known yet");
        e.learn_names(vec![(gh, "github.com".into())]);
        let (rows, ev) = e.conns(&[c(gh, 50000), c(other, 50001)]);
        assert_eq!(
            rows.iter().map(|r| r.5.as_str()).collect::<Vec<_>>(),
            vec!["github.com", ""]
        );
        assert_eq!(
            ev,
            vec![Event::Open {
                id: b,
                ip: other.to_string(),
                port: 443,
                lport: 50001,
                host: String::new()
            }]
        );
        e.learn_names(vec![]); // the cache entry expired: the name stays
        let (rows, _) = e.conns(&[c(gh, 50000)]);
        assert_eq!(rows[0].5, "github.com");
    }

    #[test]
    fn loopback_pairs_collapse_into_one_row_naming_the_peer() {
        let mut e = Engine::new(1);
        let (rows, _) = e.procs(0.0, &[p(10, 0, 1, "editor"), p(20, 0, 2, "server")]);
        let (editor, server) = (id_of(&rows, 10), id_of(&rows, 20));
        let lo = [127, 0, 0, 1];
        let (rows, _) = e.conns(&[c(10, lo, 50000, lo, 8080), c(20, lo, 8080, lo, 50000)]);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = &rows[0];
        let ends = [row.0, row.4];
        assert!(ends.contains(&editor) && ends.contains(&server), "{row:?}");
    }

    #[test]
    fn connection_open_and_close_events() {
        let mut e = Engine::new(1);
        let (rows, _) = e.procs(0.0, &[p(10, 0, 1, "browser")]);
        let b = id_of(&rows, 10);
        let remote = c(10, [10, 0, 0, 2], 51000, [140, 82, 112, 3], 443);
        let (_, ev) = e.conns(&[]);
        assert!(ev.is_empty());
        let (_, ev) = e.conns(std::slice::from_ref(&remote));
        assert_eq!(
            ev,
            vec![Event::Open {
                id: b,
                ip: "140.82.112.3".into(),
                port: 443,
                lport: 51000,
                host: String::new()
            }]
        );
        let (_, ev) = e.conns(&[]);
        assert_eq!(
            ev,
            vec![Event::Close {
                id: b,
                ip: "140.82.112.3".into(),
                port: 443,
                lport: 51000
            }]
        );
    }

    #[test]
    fn core_load_is_busy_over_total_between_samples() {
        let mut e = Engine::new(2);
        let f = |b0, b1| FastRaw {
            cores: vec![
                CoreRaw {
                    busy: b0,
                    total: 1000,
                },
                CoreRaw {
                    busy: b1,
                    total: 1000,
                },
            ],
            ..Default::default()
        };
        e.fast(
            0.0,
            FastRaw {
                cores: vec![CoreRaw::default(), CoreRaw::default()],
                ..Default::default()
            },
        );
        let t = e.fast(0.25, f(250, 1000));
        assert_eq!(t.cores, vec![0.25, 1.0]);
        assert!((t.cpu - 0.625).abs() < 1e-6);
    }

    #[test]
    fn net_rate_survives_a_provider_that_caches_counters_between_ticks() {
        // NtProvider refreshes NIC counters at 1 Hz but is sampled at 4 Hz: repeated values
        // must not read as "0 B/s" on three ticks out of four.
        let mut e = Engine::new(1);
        let f = |rx| FastRaw {
            net_rx: Some(rx),
            net_tx: Some(0),
            ..Default::default()
        };
        e.fast(0.0, f(0));
        assert_eq!(e.fast(1.0, f(1000)).rx, 1000.0);
        assert_eq!(
            e.fast(1.25, f(1000)).rx,
            1000.0,
            "unchanged counter must keep the last rate"
        );
        assert_eq!(e.fast(1.5, f(1000)).rx, 1000.0);
        assert_eq!(
            e.fast(2.0, f(3000)).rx,
            2000.0,
            "rate is over the time since the counter last moved"
        );
    }

    #[test]
    fn mock_world_keeps_identities_and_events_consistent_over_many_ticks() {
        let mut m = MockProvider::new(42);
        let mut e = Engine::new(m.fast().cores.len());
        let mut alive: HashSet<u64> = HashSet::new();
        let (mut spawns, mut exits) = (0, 0);
        for step in 0..300 {
            let raws = m.procs();
            let (rows, ev) = e.procs(step as f64, &raws);
            let ids: HashSet<u64> = rows.iter().map(|r| r.0).collect();
            assert_eq!(ids.len(), rows.len(), "duplicate ids at step {step}");
            for x in &ev {
                match x {
                    Event::Spawn { id, .. } => {
                        spawns += 1;
                        assert!(!alive.contains(id), "spawned an id that was already alive");
                    }
                    Event::Exit { id, .. } => {
                        exits += 1;
                        assert!(alive.contains(id), "exit for an id never seen alive");
                    }
                    _ => {}
                }
            }
            for r in &rows {
                assert!(r.5 >= 0.0 && r.5 <= 1.0, "cpu out of range: {}", r.5);
                if r.1 != 0 {
                    assert!(ids.contains(&r.1), "parent id not in the table");
                }
            }
            alive = ids;
            e.conns(&m.conns());
        }
        assert!(
            spawns > 20 && exits > 20,
            "mock world too static: {spawns} spawns, {exits} exits"
        );
    }
}
