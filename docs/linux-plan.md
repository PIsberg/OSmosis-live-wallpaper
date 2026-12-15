# Linux plan

Status as of 2026-12-15 and the steps to make Linux a first-class platform. The porting table in
[architecture.md](architecture.md#porting-to-another-os) lists the per-layer options; this file
orders them and says how each step is verified.

## Where Linux stands today

Verified on 2026-12-15 in WSL2 Ubuntu 22.04 (16 cores, Rust nightly 1.99), with the release
binary built natively there:

| Check | Result |
|---|---|
| `cargo test` | 53 unit + 2 end-to-end with the desktop host, 51 + 2 serve-only (the Windows-only tests are not compiled) |
| `osmosis serve` | page, `main.js`, `/history` answer 200; wrong token 403; cross-origin WebSocket 403 (`tests/serve.rs`, also in CI) |
| WebSocket | 101 upgrade; hello, per-core CPU and memory frames, process rows that include the server itself |
| `/info/<pid>` | correct path from `/proc/<pid>/exe` |
| `/info/<pid>`, `/icon/<pid>` for htop | `{"path":"/usr/bin/htop","desc":"Htop"}`, a 128 px icon from `/usr/share/pixmaps/htop.png` |
| `osmosis bench` | `procfs` 17.8 ms/s with 310 processes, 1313 threads and 400 connection ends, all attributed; `portable` 19.6 ms/s on the same load |
| Page | rendered by headless Edge on Windows against the WSL server |
| `preview`, `wallpaper` | in Docker (Debian trixie, WebKitGTK 4.1): preview and X11 wallpaper on Xvfb + openbox, Wayland wallpaper on headless sway, 13 of 13 smoke checks, WebGL scene in every screenshot |

Remaining gaps:

- without root, other users' processes show no disk rate and no connections.

Not tested yet: a real Linux desktop with a GPU (all of the above ran on virtual displays with
software rendering), GNOME on Wayland through XWayland, KDE Plasma, Hidamari, aarch64, and anything
on macOS.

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

### 4. `preview` mode through WebKitGTK (done)

GTK and wry are driven directly on Linux (`src/host/linux/`), behind the default `desktop`
feature; `--no-default-features` builds a serve-only binary without the GTK and WebKit packages.
Verified on Xvfb with openbox: the window opens, the page renders, `--duration` exits with 0.

### 5. Wallpaper host (done, verified on virtual sessions)

- Wayland: wlr-layer-shell background surface through libgtk-layer-shell, opened at run time.
  Verified on a headless sway.
- X11: `_NET_WM_WINDOW_TYPE_DESKTOP` window over all monitors; occlusion from
  `_NET_CLIENT_LIST_STACKING` with the shared coverage grid. Verified on Xvfb with openbox: the
  window type and size, `occluded` under a maximized xterm, `visible` after it closes.
- GNOME on Wayland: Mutter has no layer-shell, so GDK is limited to X11 and the X11 path runs
  through XWayland. Not verified on GNOME.
- No PointerSource: the surfaces receive input themselves.

`scripts/linux-desktop-smoke.sh` runs all of this in CI (job `linux-desktop`) and keeps screenshots.

### 6. Process icons and descriptions (done)

`src/procinfo/linux.rs`: the name of the `.desktop` entry whose `Exec` program, `TryExec` or
`StartupWMClass` matches the executable's file name, searched in `XDG_DATA_HOME`, `XDG_DATA_DIRS`,
flatpak and snap export directories (user entries first), and its icon as PNG from the `hicolor`
theme or `/usr/share/pixmaps`. SVG-only icons give none; a rasterizer is a large dependency for
a 48-pixel badge. Verified live in WSL with htop: name "Htop", 128 px icon.

### 7. Real-desktop verification (open)

Run the full checklist above on Ubuntu 24.04 GNOME (Wayland), KDE Plasma (Wayland) and one X11
session, including `serve` inside Hidamari, then move Linux from "known limits" to "supported" in
the README.
