# Linux plan

Status as of 2026-12-15 and the steps to make Linux a first-class platform. The porting table in
[architecture.md](architecture.md#porting-to-another-os) lists the per-layer options; this file
orders them and says how each step is verified.

## Where Linux stands today

Verified on 2026-12-15 in WSL2 Ubuntu 22.04 (16 cores, Rust nightly 1.99), with the release
binary built natively there:

| Check | Result |
|---|---|
| `cargo test` | 28 of 28 pass (the other 16 of the 44 are Windows-only and not compiled) |
| `cargo build --release` | builds, 30 s |
| `osmosis serve` | page, `main.js`, `/history` answer 200; wrong token 403; cross-origin WebSocket 403 |
| WebSocket | 101 upgrade; hello, per-core CPU and memory frames, process rows |
| `/info/<pid>` | correct path from `/proc/<pid>/exe` |
| `/icon/<pid>` | 204 (not implemented) |
| `osmosis bench` | `portable` costs 0.8 ms/s |
| Page | rendered by headless Edge on Windows against the WSL server: hostname, `portable`, 16 cores, 11 processes |
| `preview`, `wallpaper` | exit 1, "no native desktop host on this OS yet" (by design) |

Gaps, all from the `portable` provider (`src/telemetry/portable.rs`) being the only one on Linux:

- no TCP table, so the connection ring is always empty and the doctor's chatty check cannot fire;
- page faults and hard faults are always 0, so the thrash check cannot fire;
- no per-process threads or context switches;
- no hostnames (no DNS cache, no reverse DNS);
- no process icons or descriptions.

Not tested yet: a real Linux desktop (WSL has about 11 processes and no desktop session), a Linux
browser or WebKitGTK, Hidamari, aarch64, and anything on macOS.

## Steps, in order

Each step lands on its own with tests, so Linux never regresses while the next one is built.

### 1. Linux in CI (done)

`.github/workflows/ci.yml` runs fmt, clippy with `-D warnings` and `cargo test` on
`windows-latest` and `ubuntu-latest`, the macOS cross-check and `node --check` per frontend file.
The smoke test is `tests/serve.rs`, part of `cargo test` on both OSes: it starts the real binary
with the default provider and checks the endpoints, the 403s and the WebSocket stream. Breaking the
Origin check turns it red (checked once by hand). Making the jobs required checks is a repository
setting.

### 2. Native `procfs` provider

`src/telemetry/linux/`, selected by default on Linux (`default_name()`), `portable` kept as a
fallback. Sources, per proc(5) (read, not yet verified on this code):

- system: `/proc/stat` (per-CPU times, `ctxt`), `/proc/meminfo` (`Committed_AS`,
  `CommitLimit`), `/proc/vmstat` (`pgfault`, `pgmajfault`), `/proc/diskstats`, `/proc/net/dev`;
- per process: `/proc/<pid>/stat` (ppid, utime, stime, minflt, majflt, num_threads, starttime),
  `/proc/<pid>/status` (voluntary and involuntary context switches), `/proc/<pid>/io`
  (read and write bytes), `statm` (RSS);
- connections: `/proc/net/tcp` and `/proc/net/tcp6`, joined to pids through
  `/proc/<pid>/fd` links of the form `socket:[inode]`.

Without root, `/proc/<pid>/io` and `/proc/<pid>/fd` of other users' processes are not readable,
so their disk and connection data is missing. That matches the no-admin stance on Windows; say it
in the README rather than ask for root.

Providers return cumulative counters only and all diffing stays in `src/engine.rs`, as on
Windows. Parsers are pure functions over the file text and unit-tested with captured fixtures.
Done when the caps report hard faults and connections, the doctor's thrash and chatty checks fire
on Linux in a test, and `bench` shows the cost next to `portable`'s 0.8 ms/s.

### 3. Reverse DNS

`TelemetryProvider::dns` through `getnameinfo` on a background thread, rate-limited like the
Windows fallback, and off with `--no-resolve`.

### 4. `preview` mode through WebKitGTK

Enable `wry` and `tao` for Linux (today they are Windows-only in `Cargo.toml`) so `preview` opens
a normal window. Needs `libwebkit2gtk-4.1-dev` at build time; list it in the README. Done when
`osmosis preview --duration 10` runs and exits cleanly on a real desktop.

### 5. Wallpaper host

Behind the existing `DesktopPinner`, `OcclusionDetector` and `PointerSource` traits:

- X11: a window of type `_NET_WM_WINDOW_TYPE_DESKTOP`; occlusion from `_NET_CLIENT_LIST`
  geometry, reusing the coverage grid in `src/host/mod.rs`; pointer from `XQueryPointer`.
- Wayland on wlroots compositors and KDE Plasma: the wlr-layer-shell background layer, which
  receives input directly.
- GNOME on Wayland: to check whether Mutter offers any background-layer protocol. If not, GNOME
  stays on `serve` plus Hidamari, and the README says so.

Done when wallpaper mode is verified on at least one X11 session and one Wayland compositor, with
the same `--duration` cleanup guarantees as on Windows.

### 6. Process icons and descriptions

Description from the matching `.desktop` file (`Name`, `Comment`); icon from the icon theme
(`hicolor` PNGs first; SVG icons need a rasterizer, so decide whether they are worth a
dependency).

### 7. Real-desktop verification

Run the full checklist above on Ubuntu 24.04 GNOME (Wayland), KDE Plasma (Wayland) and one X11
session, including `serve` inside Hidamari, then move Linux from "known limits" to "supported" in
the README.
