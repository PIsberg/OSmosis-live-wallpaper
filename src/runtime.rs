//! The sampler thread: owns the provider and the engine, and publishes to the hub.
//!
//! Guardrails: zero connected clients means zero sampling; no visible client or an occluded
//! desktop drops to one sample every 5 s. The cost of each provider call is measured and sent
//! to the frontend as `self_ms`, so the daemon's own overhead is always on screen.
//!
//! Every sampling round is also recorded in the hub's history (10 minutes), which the page's
//! rewind timeline replays. Its resolution follows the sampling rate: 1 s while someone is
//! watching, 5 s while the desktop is covered, nothing while no page is connected.

use crate::diagnose::Doctor;
use crate::engine::Engine;
use crate::model::*;
use crate::server::{Frame, Hub, Slot};
use crate::telemetry::TelemetryProvider;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FAST: Duration = Duration::from_millis(250);
const SLOW: Duration = Duration::from_secs(1);
const THROTTLED: Duration = Duration::from_secs(5);
/// DNS cache reads (hostnames for spores); names are sticky in the engine.
const DNS: Duration = Duration::from_secs(10);

pub fn spawn_sampler(mut provider: Box<dyn TelemetryProvider>, hub: Arc<Hub>) {
    std::thread::Builder::new()
        .name("osmosis-sampler".into())
        .spawn(move || {
            let caps = provider.caps();
            let first = provider.fast();
            let ncpu = first.cores.len().max(1);
            let mut engine = Engine::new(ncpu);
            let mut doctor = Doctor::new(ncpu);
            let hello = Msg::Hello(HelloBody {
                v: SCHEMA_VERSION,
                os: std::env::consts::OS,
                hostname: sysinfo::System::host_name().unwrap_or_default(),
                cores: ncpu,
                mem_total: first.mem_total,
                self_pid: std::process::id(),
                caps,
            });
            hub.publish(Slot::Hello, serde_json::to_string(&hello).unwrap());

            let start = Instant::now();
            engine.fast(0.0, first);
            let (mut next_fast, mut next_slow) = (Instant::now(), Instant::now());
            let (mut cost, mut window) = (Duration::ZERO, Instant::now());
            let mut self_ms = 0f32;
            let mut next_dns = Instant::now();
            let mut last_tick = (String::from("null"), 0f32, 0f32); // json, cpu, memory fraction
            loop {
                if hub.clients() == 0 {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                let live = hub.wants_live();
                let now = Instant::now();
                if live {
                    // leaving a throttled period: do not wait out the 5 s schedule
                    next_slow = next_slow.min(now + SLOW);
                    next_fast = next_fast.min(now + FAST);
                }
                let t = (now - start).as_secs_f64();
                if now >= next_slow {
                    let c0 = Instant::now();
                    let raws = provider.procs();
                    let conns = provider.conns();
                    if now >= next_dns {
                        engine.learn_names(provider.dns());
                        next_dns = now + DNS;
                    }
                    cost += c0.elapsed();
                    let (rows, mut ev) = engine.procs(t, &raws);
                    let (crows, cev) = engine.conns(&conns);
                    ev.extend(cev);
                    let (dx, dev) = doctor.observe(t, &rows, &ev);
                    let marks: Vec<(DxKind, String)> = dev
                        .iter()
                        .filter_map(|e| match e {
                            Event::Diag { kind, name, .. } => Some((*kind, name.clone())),
                            _ => None,
                        })
                        .collect();
                    ev.extend(dev);
                    let t_ms = t * 1000.0;
                    let seq = engine.next_seq();
                    let procs_json = serde_json::to_string(&Msg::Procs { seq, t: t_ms, rows, dx }).unwrap();
                    hub.publish(Slot::Procs, procs_json.clone());
                    let seq = engine.next_seq();
                    let conns_json = serde_json::to_string(&Msg::Conns { seq, t: t_ms, rows: crows }).unwrap();
                    hub.publish(Slot::Conns, conns_json.clone());
                    let mut ev_json = String::from("null");
                    if !ev.is_empty() {
                        let seq = engine.next_seq();
                        ev_json = serde_json::to_string(&Msg::Ev { seq, t: t_ms, ev }).unwrap();
                        hub.publish(Slot::Transient, ev_json.clone());
                    }
                    if last_tick.0 != "null" {
                    hub.record(Frame {
                        t: t_ms,
                        cpu: last_tick.1,
                        mem: last_tick.2,
                        marks,
                        json: format!(r#"{{"t":{t_ms},"tick":{},"procs":{procs_json},"conns":{conns_json},"ev":{ev_json}}}"#, last_tick.0),
                    });
                    }
                    next_slow = now + if live { SLOW } else { THROTTLED };
                }
                if now >= next_fast {
                    let c0 = Instant::now();
                    let f = provider.fast();
                    cost += c0.elapsed();
                    let mut tick = engine.fast(t, f);
                    tick.seq = engine.next_seq();
                    tick.self_ms = self_ms;
                    let (cpu, mem) = (tick.cpu, tick.mem_used as f32 / tick.mem_total.max(1) as f32);
                    let tick_json = serde_json::to_string(&Msg::Tick(tick)).unwrap();
                    hub.publish(Slot::Tick, tick_json.clone());
                    last_tick = (tick_json, cpu, mem);
                    next_fast = now + if live { FAST } else { THROTTLED };
                }
                let w = window.elapsed();
                if w >= Duration::from_secs(2) {
                    self_ms = (cost.as_secs_f64() * 1000.0 / w.as_secs_f64()) as f32;
                    cost = Duration::ZERO;
                    window = Instant::now();
                }
                let wake = next_fast.min(next_slow);
                // Cap the sleep so a client becoming visible is picked up within 250 ms.
                std::thread::sleep(wake.saturating_duration_since(Instant::now()).min(Duration::from_millis(250)));
            }
        })
        .expect("sampler thread");
}
