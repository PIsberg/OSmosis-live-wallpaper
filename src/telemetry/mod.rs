//! Telemetry providers: one per OS, plus a portable fallback and a deterministic mock.
//!
//! A provider only reads raw cumulative counters. Turning them into rates and events is the
//! engine's job, so porting to a new OS means implementing this trait and nothing else.

use crate::model::{Caps, ConnRaw, FastRaw, ProcRaw};
use std::net::IpAddr;

#[cfg(target_os = "linux")]
pub mod linux;
pub mod mock;
pub mod portable;
#[cfg(any(windows, target_os = "linux"))]
pub mod resolve;
#[cfg(windows)]
pub mod windows;

pub trait TelemetryProvider: Send {
    fn caps(&self) -> Caps;
    /// Per-core time, memory, NIC counters. Called at 4 Hz, must be cheap.
    fn fast(&mut self) -> FastRaw;
    /// Full process table. Called at 1 Hz.
    fn procs(&mut self) -> Vec<ProcRaw>;
    /// Established TCP connections. Called at 1 Hz.
    fn conns(&mut self) -> Vec<ConnRaw>;
    /// (remote ip, hostname) pairs the OS already knows, without sending any query. Called
    /// every 10 s; the engine keeps what it learns. Default: no names.
    fn dns(&mut self) -> Vec<(IpAddr, String)> {
        Vec::new()
    }
}

/// The best provider for this OS: `nt` on Windows, `procfs` on Linux, `portable` elsewhere.
pub fn default_name() -> &'static str {
    if cfg!(windows) {
        "nt"
    } else if cfg!(target_os = "linux") {
        "procfs"
    } else {
        "portable"
    }
}

/// `resolve`: allow reverse-DNS queries for remote addresses (providers that support it).
pub fn create(name: &str, resolve: bool) -> Result<Box<dyn TelemetryProvider>, String> {
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = resolve;
    match name {
        "mock" => Ok(Box::new(mock::MockProvider::new(0x05_05_05))),
        "portable" | "sysinfo" => Ok(Box::new(portable::PortableProvider::new())),
        #[cfg(windows)]
        "nt" => Ok(Box::new(windows::NtProvider::new(resolve))),
        #[cfg(target_os = "linux")]
        "procfs" => Ok(Box::new(linux::ProcfsProvider::new(resolve))),
        other => Err(format!(
            "unknown or unsupported provider '{other}' on this OS (try: {}, portable, mock)",
            default_name()
        )),
    }
}
