# Linux plan

Status as of 2026-12-15 and the steps to make Linux a first-class platform. The porting table in
[architecture.md](architecture.md#porting-to-another-os) lists the per-layer options; this file
orders them and says how each step is verified.

## Where Linux stands today

Verified on 2026-12-15 in WSL2 Ubuntu 22.04 (16 cores, Rust nightly 1.99), with the release
binary built natively there:

| Check | Result |
|---|---|
| `cargo test` | 51 unit + 2 end-to-end, all pass (the Windows-only tests are not compiled) |
| `osmosis serve` | page, `main.js`, `/history` answer 200; wrong token 403; cross-origin WebSocket 403 (`tests/serve.rs`, also in CI) |
| WebSocket | 101 upgrade; hello, per-core CPU and memory frames, process rows that include the server itself |
| `/info/<pid>` | correct path from `/proc/<pid>/exe` |
| `/info/<pid>`, `/icon/<pid>` for htop | `{"path":"/usr/bin/htop","desc":"Htop"}`, a 128 px icon from `/usr/share/pixmaps/htop.png` |
| `osmosis bench` | `procfs` 17.8 ms/s with 310 processes, 1313 threads and 400 connection ends, all attributed; `portable` 19.6 ms/s on the same load |
| Page | rendered by headless Edge on Windows against the WSL server |
| `preview`, `wallpaper` | exit 1, "no native desktop host on this OS yet" (by design) |

Remaining gaps:

- no native window: `preview` and `wallpaper` (steps 4 and 5);
- without root, other users' processes show no disk rate and no connections.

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

### 2. Native `procfs` provider (done)

`src/telemetry/linux/`, the default on Linux; `portable` stays as a fallback. Sources and the
measured cost are in [architecture.md](architecture.md#linux-telemetry-without-root). The parsers are
pure functions tested on captured file text; live tests check the provider against its own
process, its own page faults and a loopback connection it owns on both ends. The caps now report
threads, thread states, context switches, hard faults and TCP, so the doctor's thrash and chatty
rules get real input on Linux. Their firing is covered by the OS-neutral doctor tests; a live
thrash on Linux (which needs real memory pressure) was not provoked.

Found on the way: sysinfo lists every Linux thread as a process, so `portable` showed 1310
"processes" for 310 real ones. Fixed, with a test.

### 3. Reverse DNS (done)

`getnameinfo` (`src/telemetry/linux/dns.rs`) behind the background resolver now shared with
Windows (`src/telemetry/resolve.rs`): public addresses only, each asked once, organisation domain
kept, off with `--no-resolve`. Tested live against 8.8.8.8 and a TEST-NET address with no name.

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

### 6. Process icons and descriptions (done)

`src/procinfo/linux.rs`: the name of the `.desktop` entry whose `Exec` program, `TryExec` or
`StartupWMClass` matches the executable's file name, searched in `XDG_DATA_HOME`, `XDG_DATA_DIRS`,
flatpak and snap export directories (user entries first), and its icon as PNG from the `hicolor`
theme or `/usr/share/pixmaps`. SVG-only icons give none; a rasterizer is a large dependency for
a 48-pixel badge. Verified live in WSL with htop: name "Htop", 128 px icon.

### 7. Real-desktop verification

Run the full checklist above on Ubuntu 24.04 GNOME (Wayland), KDE Plasma (Wayland) and one X11
session, including `serve` inside Hidamari, then move Linux from "known limits" to "supported" in
the README.
