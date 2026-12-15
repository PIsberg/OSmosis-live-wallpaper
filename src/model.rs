//! OS-neutral data model.
//!
//! Providers fill the `*Raw` types with *cumulative* counters exactly as the OS reports them.
//! The engine owns all diffing, so a new OS is only a new provider. The wire types at the bottom
//! are what the frontend receives over the WebSocket.

use serde::Serialize;
use std::net::IpAddr;

/// One process, as a provider sees it at one instant. Counters are cumulative.
#[derive(Clone, Debug, Default)]
pub struct ProcRaw {
    pub pid: u32,
    pub ppid: u32,
    /// Process start stamp in provider units. (pid, create_time) is the identity, because PIDs are reused.
    pub create_time: u64,
    pub name: String,
    /// Bytes.
    pub working_set: u64,
    /// Bytes.
    pub private_bytes: u64,
    /// User + kernel time, 100 ns units.
    pub cpu_time: u64,
    pub threads: u32,
    /// Threads in the Running state at the sampling instant, when the provider can see thread states.
    pub running_threads: Option<u32>,
    /// Sum of context switches over all threads, when available.
    pub context_switches: Option<u64>,
    pub page_faults: u64,
    pub hard_faults: Option<u64>,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
}

/// Cumulative busy and total time for one logical core, 100 ns units.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CoreRaw {
    pub busy: u64,
    pub total: u64,
}

/// The cheap, high-frequency sample (4 Hz).
#[derive(Clone, Debug, Default)]
pub struct FastRaw {
    pub cores: Vec<CoreRaw>,
    pub mem_total: u64,
    pub mem_used: u64,
    pub commit_total: u64,
    pub commit_limit: u64,
    /// Cumulative NIC bytes, when available.
    pub net_rx: Option<u64>,
    pub net_tx: Option<u64>,
}

/// One established TCP connection.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnRaw {
    pub pid: u32,
    pub local_ip: IpAddr,
    pub local_port: u16,
    pub remote_ip: IpAddr,
    pub remote_port: u16,
}

/// What a provider can see. Sent to the frontend so it can say which visuals are real.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Caps {
    pub provider: &'static str,
    pub threads: bool,
    pub thread_states: bool,
    pub context_switches: bool,
    pub hard_faults: bool,
    pub tcp: bool,
    pub net_throughput: bool,
    pub per_core: bool,
    /// Kernel event stream (ETW / eBPF). Not implemented in the POC.
    pub kernel_events: bool,
}

// ---------------------------------------------------------------- wire types

/// A process row on the wire, as a compact JSON array:
/// [id, parent_id, pid, name, working_set, cpu, threads, running, cs_per_s, io_r_per_s, io_w_per_s, hard_faults_per_s, private_bytes]
/// `cpu` is a fraction of the whole machine (0..1). `parent_id` is 0 when unknown.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ProcRow(
    pub u64,
    pub u64,
    pub u32,
    pub String,
    pub u64,
    pub f32,
    pub u32,
    pub u32,
    pub f32,
    pub f32,
    pub f32,
    pub f32,
    pub u64,
);

/// A connection row: [proc_id, remote_ip, remote_port, local_port, loopback_peer_proc_id (0 = none),
/// hostname ("" = unknown)].
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ConnRow(pub u64, pub String, pub u16, pub u16, pub u64, pub String);

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Event {
    Spawn {
        id: u64,
        pid: u32,
        parent: u64,
        name: String,
    },
    Exit {
        id: u64,
        pid: u32,
        name: String,
    },
    Open {
        id: u64,
        ip: String,
        port: u16,
        lport: u16,
        host: String,
    },
    Close {
        id: u64,
        ip: String,
        port: u16,
        lport: u16,
    },
    /// The doctor found a sustained condition (see `diagnose.rs`).
    Diag {
        id: u64,
        name: String,
        kind: DxKind,
        detail: String,
    },
    /// A condition the doctor reported is over.
    Heal {
        id: u64,
        name: String,
        kind: DxKind,
    },
}

/// Conditions the doctor diagnoses. The frontend gives each its own infection colour.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum DxKind {
    /// Private memory growing steadily for minutes.
    Leak,
    /// Sustained CPU use of most of a core or more.
    Hog,
    /// Sustained hard page faults.
    Thrash,
    /// Many child processes in a short window.
    Spawner,
    /// Many new TCP connections in a short window.
    Chatty,
}

/// An active diagnosis, sent with every process table.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Finding {
    pub id: u64,
    pub kind: DxKind,
    pub detail: String,
    /// 0..1, drives how strongly the cell looks infected.
    pub severity: f32,
}

#[derive(Clone, Debug, Serialize, Default, PartialEq)]
pub struct TickBody {
    pub seq: u64,
    /// Milliseconds since the daemon started.
    pub t: f64,
    pub cores: Vec<f32>,
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub cs: f32,
    pub pf: f32,
    pub hf: f32,
    pub io_r: f32,
    pub io_w: f32,
    pub rx: f32,
    pub tx: f32,
    /// Milliseconds per second the sampler spent inside the provider: the daemon's own cost.
    pub self_ms: f32,
    pub procs: usize,
    pub conns: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct HelloBody {
    pub v: u32,
    pub os: &'static str,
    pub hostname: String,
    pub cores: usize,
    pub mem_total: u64,
    pub self_pid: u32,
    pub caps: Caps,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Msg {
    Hello(HelloBody),
    Tick(TickBody),
    Procs {
        seq: u64,
        t: f64,
        rows: Vec<ProcRow>,
        dx: Vec<Finding>,
    },
    Conns {
        seq: u64,
        t: f64,
        rows: Vec<ConnRow>,
    },
    Ev {
        seq: u64,
        t: f64,
        ev: Vec<Event>,
    },
}

pub const SCHEMA_VERSION: u32 = 1;
