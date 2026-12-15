//! A deterministic synthetic machine. Drives the engine tests and `osmosis --provider mock`,
//! which renders a believable culture on any OS (useful for frontend work and screenshots).

use crate::model::*;
use crate::telemetry::TelemetryProvider;
use std::net::{IpAddr, Ipv4Addr};

struct MockProc {
    pid: u32,
    ppid: u32,
    create: u64,
    name: String,
    ws: u64,
    cpu_time: u64,
    heat: f64,
    threads: u32,
    cs: u64,
    pf: u64,
    hf: u64,
    ior: u64,
    iow: u64,
    io_bias: f64,
    sticky: bool,
    /// Fixed CPU heat (cores) instead of a random walk.
    pinned_heat: Option<f64>,
    /// Private bytes grow by this much per step (a leak).
    leak: u64,
    /// Steps left before the process exits (0 = lives on).
    ttl: u32,
}

pub struct MockProvider {
    rng: u64,
    clock: u64,
    next_pid: u32,
    procs: Vec<MockProc>,
    conns: Vec<ConnRaw>,
    cores: Vec<CoreRaw>,
    rx: u64,
    tx: u64,
    clock_steps: u64,
}

const NCPU: usize = 12;

impl MockProvider {
    pub fn new(seed: u64) -> Self {
        let mut m = MockProvider {
            rng: seed | 1,
            clock: 1_000,
            next_pid: 100,
            procs: Vec::new(),
            conns: Vec::new(),
            cores: vec![CoreRaw::default(); NCPU],
            rx: 0,
            tx: 0,
            clock_steps: 0,
        };
        let sys = m.add(0, "System", 2 << 20, true);
        let smss = m.add(sys, "smss.exe", 1 << 20, true);
        let wininit = m.add(smss, "wininit.exe", 6 << 20, true);
        let services = m.add(wininit, "services.exe", 12 << 20, true);
        for i in 0..22 {
            let ws = if i % 5 == 0 {
                60 << 20
            } else {
                (4 + (i * 3) % 18) << 20
            };
            m.add(services, "svchost.exe", ws, true);
        }
        m.add(services, "MsMpEng.exe", 310 << 20, true);
        m.add(sys, "Memory Compression", 420 << 20, true);
        let explorer = m.add(wininit, "explorer.exe", 260 << 20, true);
        let chrome = m.add(explorer, "chrome.exe", 380 << 20, true);
        for i in 0..9 {
            m.add(chrome, "chrome.exe", (40 + i * 37) << 20, false);
        }
        let code = m.add(explorer, "Code.exe", 520 << 20, true);
        for i in 0..5 {
            m.add(code, "Code.exe", (90 + i * 60) << 20, false);
        }
        let term = m.add(explorer, "WindowsTerminal.exe", 140 << 20, true);
        let shell = m.add(term, "pwsh.exe", 90 << 20, true);
        m.add(shell, "node.exe", 230 << 20, true);
        m.add(explorer, "Spotify.exe", 300 << 20, true);
        // Cases for the doctor: a slow leak (diagnosed after 2 min), a CPU hog (after 30 s),
        // and a build tool that periodically spawns a storm of compiler processes.
        let leaky = m.add(explorer, "Electron.exe", 180 << 20, true);
        m.find(leaky).leak = 3 << 19; // 1.5 MiB/s
        let hog = m.add(shell, "ffmpeg.exe", 120 << 20, true);
        m.find(hog).pinned_heat = Some(1.6);
        m.add(shell, "msbuild.exe", 70 << 20, true);
        m
    }

    fn rand(&mut self) -> f64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn add(&mut self, ppid: u32, name: &str, ws: u64, sticky: bool) -> u32 {
        let pid = if name == "System" {
            4
        } else {
            self.next_pid += 4;
            self.next_pid
        };
        self.clock += 1;
        let heat = self.rand().powi(3) * 0.4;
        let io_bias = self.rand();
        let threads = 2 + (self.rand() * 40.0) as u32;
        self.procs.push(MockProc {
            pid,
            ppid,
            create: self.clock,
            name: name.into(),
            ws,
            cpu_time: 0,
            heat,
            threads,
            cs: 0,
            pf: 0,
            hf: 0,
            ior: 0,
            iow: 0,
            io_bias,
            sticky,
            pinned_heat: None,
            leak: 0,
            ttl: 0,
        });
        pid
    }

    fn find(&mut self, pid: u32) -> &mut MockProc {
        self.procs
            .iter_mut()
            .find(|p| p.pid == pid)
            .expect("mock pid")
    }

    fn step(&mut self) {
        let n = self.procs.len();
        for i in 0..n {
            let r1 = self.rand();
            let r2 = self.rand();
            let r3 = self.rand();
            let p = &mut self.procs[i];
            p.heat = (p.heat + (r1 - 0.5) * 0.08).clamp(0.0, 1.2);
            if r2 < 0.01 {
                p.heat = 1.0; // a burst
            }
            if let Some(h) = p.pinned_heat {
                p.heat = h;
            }
            p.ws += p.leak;
            // heat 1.0 = a quarter of a core, so only the pinned hog crosses the doctor's line
            let core_scale = if p.pinned_heat.is_some() { 1e7 } else { 2.5e6 };
            p.cpu_time += (p.heat * core_scale) as u64;
            p.cs += (200.0 + p.heat * 30_000.0 * r3) as u64;
            p.pf += (r3 * 500.0) as u64;
            if r3 < 0.05 {
                p.hf += (r2 * 40.0) as u64;
            }
            if p.io_bias > 0.7 {
                p.ior += (r1 * 4e6 * p.io_bias) as u64;
                p.iow += (r2 * 1e6 * p.io_bias) as u64;
            }
            p.ws = ((p.ws as f64) * (1.0 + (r2 - 0.5) * 0.02)).max(1e6) as u64;
        }
        // a build every 90 steps: msbuild spawns 3 short-lived compilers per step for 10 steps
        self.clock_steps += 1;
        if self.clock_steps % 90 < 10
            && let Some(mb) = self
                .procs
                .iter()
                .find(|p| p.name == "msbuild.exe")
                .map(|p| p.pid)
        {
            for _ in 0..3 {
                let pid = self.add(mb, "cl.exe", 30 << 20, false);
                self.find(pid).ttl = 4;
            }
        }
        self.procs.retain_mut(|p| {
            if p.ttl == 0 {
                return true;
            }
            p.ttl -= 1;
            p.ttl > 0
        });
        // births
        if self.rand() < 0.45 {
            let parent_idx = (self.rand() * self.procs.len() as f64) as usize;
            let ppid = self.procs[parent_idx].pid;
            let names = [
                "chrome.exe",
                "conhost.exe",
                "git.exe",
                "rustc.exe",
                "node.exe",
                "SearchProtocolHost.exe",
                "dllhost.exe",
            ];
            let name = names[(self.rand() * names.len() as f64) as usize];
            let ws = ((4.0 + self.rand().powi(2) * 300.0) * (1 << 20) as f64) as u64;
            self.add(ppid, name, ws, false);
        }
        // deaths: only non-sticky leaves
        if self.rand() < 0.4 {
            let leaves: Vec<usize> = (0..self.procs.len())
                .filter(|&i| {
                    !self.procs[i].sticky && !self.procs.iter().any(|c| c.ppid == self.procs[i].pid)
                })
                .collect();
            if !leaves.is_empty() {
                let k = leaves[(self.rand() * leaves.len() as f64) as usize];
                let pid = self.procs[k].pid;
                self.procs.remove(k);
                self.conns.retain(|c| c.pid != pid);
            }
        }
        // connections: browsers and node talk to the world, Code talks to node over loopback
        if self.rand() < 0.5 {
            let talkers: Vec<u32> = self
                .procs
                .iter()
                .filter(|p| {
                    p.name == "chrome.exe" || p.name == "node.exe" || p.name == "Spotify.exe"
                })
                .map(|p| p.pid)
                .collect();
            if !talkers.is_empty() {
                let pid = talkers[(self.rand() * talkers.len() as f64) as usize];
                let nets = [
                    [140, 82],
                    [142, 250],
                    [151, 101],
                    [104, 16],
                    [13, 107],
                    [35, 186],
                ];
                let net = nets[(self.rand() * nets.len() as f64) as usize];
                let ip = Ipv4Addr::new(
                    net[0],
                    net[1],
                    (self.rand() * 255.0) as u8,
                    (self.rand() * 255.0) as u8,
                );
                let port = if self.rand() < 0.85 { 443 } else { 80 };
                let lport = 49152 + (self.rand() * 16000.0) as u16;
                self.conns.push(ConnRaw {
                    pid,
                    local_ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 23)),
                    local_port: lport,
                    remote_ip: IpAddr::V4(ip),
                    remote_port: port,
                });
            }
        }
        if self.conns.len() > 6 && self.rand() < 0.45 {
            let k = (self.rand() * self.conns.len() as f64) as usize;
            if !self.conns[k].remote_ip.is_loopback() {
                self.conns.remove(k);
            }
        }
        let code = self
            .procs
            .iter()
            .find(|p| p.name == "Code.exe")
            .map(|p| p.pid);
        let node = self
            .procs
            .iter()
            .find(|p| p.name == "node.exe")
            .map(|p| p.pid);
        if let (Some(a), Some(b)) = (code, node)
            && !self.conns.iter().any(|c| c.remote_ip.is_loopback())
        {
            let lo = IpAddr::V4(Ipv4Addr::LOCALHOST);
            self.conns.push(ConnRaw {
                pid: a,
                local_ip: lo,
                local_port: 51234,
                remote_ip: lo,
                remote_port: 9229,
            });
            self.conns.push(ConnRaw {
                pid: b,
                local_ip: lo,
                local_port: 9229,
                remote_ip: lo,
                remote_port: 51234,
            });
        }
    }
}

impl TelemetryProvider for MockProvider {
    fn caps(&self) -> Caps {
        Caps {
            provider: "mock",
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
        let heat: f64 = self.procs.iter().map(|p| p.heat).sum::<f64>() / NCPU as f64;
        for i in 0..NCPU {
            let r = self.rand();
            let load = (heat * (0.5 + r) + if i == 3 { 0.3 } else { 0.0 }).clamp(0.02, 1.0);
            self.cores[i].busy += (load * 2_500_000.0) as u64;
            self.cores[i].total += 2_500_000;
        }
        self.rx += (self.rand() * 2e6) as u64;
        self.tx += (self.rand() * 3e5) as u64;
        let used: u64 = self.procs.iter().map(|p| p.ws).sum::<u64>() + (2u64 << 30);
        FastRaw {
            cores: self.cores.clone(),
            mem_total: 16 << 30,
            mem_used: used,
            commit_total: used + (3 << 30),
            commit_limit: 24 << 30,
            net_rx: Some(self.rx),
            net_tx: Some(self.tx),
        }
    }

    fn procs(&mut self) -> Vec<ProcRaw> {
        self.step();
        self.procs
            .iter()
            .map(|p| ProcRaw {
                pid: p.pid,
                ppid: p.ppid,
                create_time: p.create,
                name: p.name.clone(),
                working_set: p.ws,
                private_bytes: if p.leak > 0 { p.ws } else { p.ws * 3 / 4 },
                cpu_time: p.cpu_time,
                threads: p.threads,
                running_threads: Some((p.heat * 3.0) as u32),
                context_switches: Some(p.cs),
                page_faults: p.pf,
                hard_faults: Some(p.hf),
                io_read_bytes: p.ior,
                io_write_bytes: p.iow,
            })
            .collect()
    }

    fn conns(&mut self) -> Vec<ConnRaw> {
        self.conns.clone()
    }

    fn dns(&mut self) -> Vec<(IpAddr, String)> {
        let host = |ip: &IpAddr| match ip {
            IpAddr::V4(v) => match v.octets()[..2] {
                [140, 82] => Some("api.github.com"),
                [142, 250] => Some("www.google.com"),
                [151, 101] => Some("www.reddit.com"),
                [104, 16] => Some("discord.com"),
                [13, 107] => Some("teams.microsoft.com"),
                [35, 186] => Some("spclient.wg.spotify.com"),
                _ => None,
            },
            _ => None,
        };
        self.conns
            .iter()
            .filter_map(|c| host(&c.remote_ip).map(|h| (c.remote_ip, h.to_string())))
            .collect()
    }
}
