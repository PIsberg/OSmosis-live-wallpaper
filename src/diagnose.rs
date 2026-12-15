//! The doctor: sustained per-process conditions worth a human's attention.
//!
//! Every rule needs a condition to hold for a while before it fires and to be clearly over for a
//! while before it heals, so a cell does not flicker between healthy and infected. Pure and
//! deterministic like the engine: time is passed in and every rule is unit-tested.
//!
//! | kind    | fires when                                                        | heals when                         |
//! |---------|-------------------------------------------------------------------|------------------------------------|
//! | leak    | private bytes rise >= 48 MiB over >= 120 s of a 180 s window, R^2 >= 0.9 | growth < 12 MiB or R^2 < 0.5 |
//! | hog     | >= 0.9 cores for 30 s                                             | < 0.5 cores for 10 s               |
//! | thrash  | >= 100 hard faults/s for 10 s                                     | < 20/s for 10 s                    |
//! | spawner | >= 20 children spawned in 30 s                                    | < 5 in 30 s                        |
//! | chatty  | >= 25 new TCP connections in 30 s                                 | < 5 in 30 s                        |

use crate::model::{DxKind, Event, Finding, ProcRow};
use std::collections::{HashMap, HashSet, VecDeque};

const MIB: f64 = 1024.0 * 1024.0;
const LEAK_WINDOW: f64 = 180.0;
const LEAK_MIN_SPAN: f64 = 120.0;
const LEAK_MIN_GROWTH: f64 = 48.0 * MIB;
const LEAK_MIN_R2: f64 = 0.9;
const HOG_CORES: f32 = 0.9;
const HOG_HEAL_CORES: f32 = 0.5;
const HOG_AFTER: f64 = 30.0;
const THRASH_HF: f32 = 100.0;
const THRASH_HEAL_HF: f32 = 20.0;
const THRASH_AFTER: f64 = 10.0;
const HEAL_AFTER: f64 = 10.0;
const BURST_WINDOW: f64 = 30.0;
const SPAWNER_N: usize = 20;
const CHATTY_N: usize = 25;
const BURST_HEAL_N: usize = 5;

#[derive(Default)]
struct Hist {
    private: VecDeque<(f64, f64)>,
    hot_since: Option<f64>,
    cool_since: Option<f64>,
    fault_since: Option<f64>,
    calm_since: Option<f64>,
    spawns: VecDeque<f64>,
    opens: VecDeque<f64>,
}

/// Tracks a "sustained above / sustained below" pair of timers for one signal.
fn sustain(value: f32, hi: f32, lo: f32, t: f64, above: &mut Option<f64>, below: &mut Option<f64>) {
    if value >= hi {
        above.get_or_insert(t);
        *below = None;
    } else if value < lo {
        below.get_or_insert(t);
        *above = None;
    } else {
        *above = None;
        *below = None;
    }
}

fn held(since: Option<f64>, t: f64, for_secs: f64) -> bool {
    since.is_some_and(|s| t - s >= for_secs)
}

/// Least-squares fit of y over t: (growth over the span, span, r^2).
fn trend(points: &VecDeque<(f64, f64)>) -> Option<(f64, f64, f64)> {
    if points.len() < 3 {
        return None;
    }
    let n = points.len() as f64;
    let (mt, my) = points
        .iter()
        .fold((0.0, 0.0), |(a, b), (t, y)| (a + t / n, b + y / n));
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for (t, y) in points {
        sxx += (t - mt) * (t - mt);
        sxy += (t - mt) * (y - my);
        syy += (y - my) * (y - my);
    }
    if sxx <= 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    let r2 = if syy > 0.0 {
        sxy * sxy / (sxx * syy)
    } else {
        0.0
    };
    let span = points.back()?.0 - points.front()?.0;
    Some((slope * span, span, r2))
}

fn mb(bytes: f64) -> String {
    format!("{:.0} MB", bytes / MIB)
}

fn duration(secs: f64) -> String {
    if secs < 90.0 {
        format!("{secs:.0} s")
    } else {
        format!("{:.0} min", secs / 60.0)
    }
}

pub struct Doctor {
    ncpu: f32,
    hist: HashMap<u64, Hist>,
    active: HashMap<(u64, DxKind), Finding>,
}

struct Verdict {
    kind: DxKind,
    onset: bool,
    heal: bool,
    detail: String,
    severity: f32,
}

impl Doctor {
    pub fn new(ncpu: usize) -> Self {
        Doctor {
            ncpu: ncpu.max(1) as f32,
            hist: HashMap::new(),
            active: HashMap::new(),
        }
    }

    /// Feed one process table (taken at `t` seconds) and the events found with it. Returns every
    /// active finding, and Diag / Heal events for the ones that started or ended now.
    pub fn observe(
        &mut self,
        t: f64,
        rows: &[ProcRow],
        events: &[Event],
    ) -> (Vec<Finding>, Vec<Event>) {
        let alive: HashSet<u64> = rows.iter().map(|r| r.0).collect();
        // An exited process takes its diagnoses with it; its cell is rupturing anyway.
        self.hist.retain(|id, _| alive.contains(id));
        self.active.retain(|(id, _), _| alive.contains(id));
        for e in events {
            match e {
                Event::Spawn { parent, .. } if *parent != 0 => {
                    self.hist.entry(*parent).or_default().spawns.push_back(t)
                }
                Event::Open { id, .. } if *id != 0 => {
                    self.hist.entry(*id).or_default().opens.push_back(t)
                }
                _ => {}
            }
        }

        let mut out = Vec::new();
        for r in rows {
            let (id, name) = (r.0, &r.3);
            let h = self.hist.entry(id).or_default();
            let mut verdicts = Vec::with_capacity(5);

            // leak: steady growth of private bytes
            h.private.push_back((t, r.12 as f64));
            while h
                .private
                .front()
                .is_some_and(|(pt, _)| *pt < t - LEAK_WINDOW)
            {
                h.private.pop_front();
            }
            let fit = trend(&h.private);
            let (growth, span, r2) = fit.unwrap_or((0.0, 0.0, 0.0));
            verdicts.push(Verdict {
                kind: DxKind::Leak,
                onset: span >= LEAK_MIN_SPAN && growth >= LEAK_MIN_GROWTH && r2 >= LEAK_MIN_R2,
                heal: growth < LEAK_MIN_GROWTH * 0.25 || r2 < 0.5,
                detail: format!(
                    "possible leak: private memory +{} in {}",
                    mb(growth.max(0.0)),
                    duration(span)
                ),
                severity: (growth / (512.0 * MIB)).clamp(0.3, 1.0) as f32,
            });

            // hog: sustained CPU
            let cores = r.5 * self.ncpu;
            sustain(
                cores,
                HOG_CORES,
                HOG_HEAL_CORES,
                t,
                &mut h.hot_since,
                &mut h.cool_since,
            );
            let hot_for = h.hot_since.map(|s| t - s).unwrap_or(0.0);
            verdicts.push(Verdict {
                kind: DxKind::Hog,
                onset: held(h.hot_since, t, HOG_AFTER),
                heal: held(h.cool_since, t, HEAL_AFTER),
                detail: if cores < 1.5 {
                    format!(
                        "CPU hog: {:.0}% of a core for {}",
                        cores * 100.0,
                        duration(hot_for)
                    )
                } else {
                    format!("CPU hog: {cores:.1} cores for {}", duration(hot_for))
                },
                severity: (cores / 2.0).clamp(0.4, 1.0),
            });

            // thrash: sustained hard faults
            sustain(
                r.11,
                THRASH_HF,
                THRASH_HEAL_HF,
                t,
                &mut h.fault_since,
                &mut h.calm_since,
            );
            verdicts.push(Verdict {
                kind: DxKind::Thrash,
                onset: held(h.fault_since, t, THRASH_AFTER),
                heal: held(h.calm_since, t, HEAL_AFTER),
                detail: format!("thrashing: {:.0} hard page faults/s", r.11),
                severity: (r.11 / 1000.0).clamp(0.4, 1.0),
            });

            // bursts: children and connections in the last 30 s
            for (kind, q, n_fire, what) in [
                (DxKind::Spawner, &mut h.spawns, SPAWNER_N, "spawned"),
                (DxKind::Chatty, &mut h.opens, CHATTY_N, "opened"),
            ] {
                while q.front().is_some_and(|qt| *qt < t - BURST_WINDOW) {
                    q.pop_front();
                }
                let n = q.len();
                let noun = if kind == DxKind::Spawner {
                    "processes"
                } else {
                    "connections"
                };
                verdicts.push(Verdict {
                    kind,
                    onset: n >= n_fire,
                    heal: n < BURST_HEAL_N,
                    detail: format!("{what} {n} {noun} in 30 s"),
                    severity: (n as f32 / (3 * n_fire) as f32).clamp(0.4, 1.0),
                });
            }

            for v in verdicts {
                let key = (id, v.kind);
                if let Some(f) = self.active.get_mut(&key) {
                    if v.heal {
                        self.active.remove(&key);
                        out.push(Event::Heal {
                            id,
                            name: name.clone(),
                            kind: v.kind,
                        });
                    } else if v.onset {
                        // still firing: keep the numbers current; in between, keep the last detail
                        f.detail = v.detail;
                        f.severity = v.severity;
                    }
                } else if v.onset {
                    self.active.insert(
                        key,
                        Finding {
                            id,
                            kind: v.kind,
                            detail: v.detail.clone(),
                            severity: v.severity,
                        },
                    );
                    out.push(Event::Diag {
                        id,
                        name: name.clone(),
                        kind: v.kind,
                        detail: v.detail,
                    });
                }
            }
        }
        let mut findings: Vec<Finding> = self.active.values().cloned().collect();
        findings.sort_by(|a, b| b.severity.total_cmp(&a.severity).then(a.id.cmp(&b.id)));
        (findings, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row with the fields the doctor reads: id, name, cpu share, hard faults/s, private bytes.
    fn row(id: u64, cpu: f32, hf: f32, private: u64) -> ProcRow {
        ProcRow(
            id,
            0,
            id as u32,
            format!("p{id}"),
            private,
            cpu,
            1,
            0,
            0.0,
            0.0,
            0.0,
            hf,
            private,
        )
    }

    fn kinds(ev: &[Event]) -> Vec<(&'static str, DxKind)> {
        ev.iter()
            .filter_map(|e| match e {
                Event::Diag { kind, .. } => Some(("diag", *kind)),
                Event::Heal { kind, .. } => Some(("heal", *kind)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn steady_growth_is_a_leak_but_only_after_two_minutes() {
        let mut d = Doctor::new(4);
        let base = 200 * MIB as u64;
        let mut fired_at = None;
        for s in 0..=200u64 {
            let (_, ev) = d.observe(s as f64, &[row(1, 0.0, 0.0, base + s * MIB as u64)], &[]);
            if kinds(&ev).contains(&("diag", DxKind::Leak)) {
                fired_at = Some(s);
            }
        }
        assert_eq!(
            fired_at,
            Some(120),
            "1 MiB/s should fire exactly when the window reaches 120 s"
        );
    }

    #[test]
    fn a_garbage_collected_sawtooth_is_not_a_leak() {
        let mut d = Doctor::new(4);
        for s in 0..400u64 {
            let private = 300 * MIB as u64 + (s % 30) * 4 * MIB as u64; // grows 120 MiB, collects, repeats
            let (dx, _) = d.observe(s as f64, &[row(1, 0.0, 0.0, private)], &[]);
            assert!(dx.is_empty(), "sawtooth diagnosed at {s}s: {dx:?}");
        }
    }

    #[test]
    fn a_large_flat_process_is_healthy() {
        let mut d = Doctor::new(4);
        for s in 0..300 {
            let (dx, _) = d.observe(s as f64, &[row(1, 0.01, 0.0, 4 << 30)], &[]);
            assert!(dx.is_empty());
        }
    }

    #[test]
    fn hog_needs_thirty_sustained_seconds_and_heals_after_ten_cool_ones() {
        let mut d = Doctor::new(4);
        let one_core = 0.25; // fraction of a 4-core machine
        let mut log = Vec::new();
        for s in 0..=60 {
            let cpu = if s < 45 { one_core } else { 0.0 };
            let (_, ev) = d.observe(s as f64, &[row(1, cpu, 0.0, 1 << 20)], &[]);
            for k in kinds(&ev) {
                log.push((s, k));
            }
        }
        assert_eq!(
            log,
            vec![(30, ("diag", DxKind::Hog)), (55, ("heal", DxKind::Hog))]
        );
    }

    #[test]
    fn a_short_burst_is_not_a_hog() {
        let mut d = Doctor::new(4);
        for s in 0..120 {
            let cpu = if s % 40 < 25 { 0.25 } else { 0.0 }; // 25 s on, 15 s off
            let (dx, _) = d.observe(s as f64, &[row(1, cpu, 0.0, 1 << 20)], &[]);
            assert!(dx.is_empty(), "burst diagnosed at {s}s");
        }
    }

    #[test]
    fn thrashing_fires_after_ten_seconds_of_hard_faults() {
        let mut d = Doctor::new(4);
        let mut first = None;
        for s in 0..20 {
            let (_, ev) = d.observe(s as f64, &[row(1, 0.0, 250.0, 1 << 20)], &[]);
            if first.is_none() && !ev.is_empty() {
                first = Some((s, kinds(&ev)));
            }
        }
        assert_eq!(first, Some((10, vec![("diag", DxKind::Thrash)])));
    }

    #[test]
    fn spawn_storm_fires_on_the_parent_and_heals_when_it_stops() {
        let mut d = Doctor::new(4);
        let spawn = |n| Event::Spawn {
            id: 100 + n,
            pid: 0,
            parent: 1,
            name: "child".into(),
        };
        let mut log = Vec::new();
        for s in 0..80u64 {
            let evs: Vec<Event> = if s < 10 {
                (0..3).map(|i| spawn(s * 3 + i)).collect()
            } else {
                vec![]
            };
            let (_, ev) = d.observe(s as f64, &[row(1, 0.0, 0.0, 1 << 20)], &evs);
            for k in kinds(&ev) {
                log.push((s, k));
            }
        }
        // 21 spawns by t=6; the last three (t=9) leave the 30 s window after t=39
        assert_eq!(
            log,
            vec![
                (6, ("diag", DxKind::Spawner)),
                (39, ("heal", DxKind::Spawner))
            ]
        );
    }

    #[test]
    fn connection_burst_is_chatty() {
        let mut d = Doctor::new(4);
        let open = |i: u16| Event::Open {
            id: 1,
            ip: "1.2.3.4".into(),
            port: 443,
            lport: 50000 + i,
            host: String::new(),
        };
        let evs: Vec<Event> = (0..30).map(open).collect();
        let (dx, ev) = d.observe(0.0, &[row(1, 0.0, 0.0, 1 << 20)], &evs);
        assert_eq!(kinds(&ev), vec![("diag", DxKind::Chatty)]);
        assert_eq!(dx[0].detail, "opened 30 connections in 30 s");
    }

    #[test]
    fn exit_clears_findings_silently() {
        let mut d = Doctor::new(4);
        let evs: Vec<Event> = (0..30)
            .map(|i| Event::Open {
                id: 1,
                ip: "1.2.3.4".into(),
                port: 443,
                lport: i,
                host: String::new(),
            })
            .collect();
        d.observe(0.0, &[row(1, 0.0, 0.0, 1 << 20)], &evs);
        let (dx, ev) = d.observe(1.0, &[], &[]);
        assert!(dx.is_empty() && ev.is_empty());
    }
}
