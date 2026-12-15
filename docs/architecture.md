# OSmosis internals

How OSmosis is built and what was measured. For building and running it, see the
[README](../README.md).

## Layers

```
 telemetry (src/telemetry)        engine (src/engine.rs)          server (src/server.rs)           page (web/)
 +---------------------+  raw     +----------------------+  JSON  +---------------------+   WS   +------------------+
 | TelemetryProvider   |--------->| identities, rates,   |------->| loopback HTTP + WS, |------->| world model,     |
 |  nt (Windows)       | counters | spawn/exit/open/close|  msgs  | token + Origin check|        | physics,         |
 |  portable (sysinfo) |          | events (pure, tested)|        | embedded assets     |        | WebGL2 renderer  |
 |  mock               |          +----------------------+        +---------------------+        +------------------+
 +---------------------+                ^  sampler thread (src/runtime.rs)                              ^
                                                                                                         |
 desktop host (src/host): DesktopPinner + OcclusionDetector + PointerSource ----------------- WebView2 (wry/tao)
```

- **Providers** return raw cumulative counters only. The engine owns every diff, so PID reuse,
  counter resets and providers that cache values between ticks are handled once, in tested code.
- **Identity** is (pid, start time), because Windows reuses PIDs. A parent is only accepted if it
  started before the child, for the same reason.
- **Wire protocol** (`src/model.rs`): `hello` on connect (host, capabilities, schema version),
  `tick` at 4 Hz (per-core load, memory, system rates, NIC rates, sampler cost), `procs` (with the
  doctor's active findings) and `conns` (with hostnames) at 1 Hz as compact arrays, `ev` with
  spawn/exit/open/close/diag/heal events. A new client gets the latest of each immediately.
- **HTTP endpoints**, all requiring the token as `?t=`: `/history` (the timeline: time, CPU,
  memory and diagnosis marks per round), `/history/frames?from=&to=` (full recorded rounds, in
  ms since the daemon started), `/info/{pid}` (image path and description) and `/icon/{pid}`
  (raw RGBA, side in the `x-icon-side` header). The last two answer 204 when there is nothing to
  give (protected process, no icon). Details are fetched on demand: icons for visible cells, info on
  hover, so the 1 Hz stream stays small.
- **Renderer** (`web/gl.js`, no libraries): SDF cells as one instanced draw, Bezier ribbons for
  tethers and filaments evaluated in the vertex shader, a per-core heart shader, point sprites for
  particles, and a half-resolution ping-pong buffer that gives glow and motion trails. Physics and
  particles run on the CPU in `web/main.js`.

## Windows telemetry, without admin

| Signal | Source | Cost (measured, `osmosis bench`) |
|---|---|---|
| processes, threads, thread states, context switches, page and hard faults, IO bytes | one `NtQuerySystemInformation(SystemProcessInformation)` per second; no `OpenProcess`, so protected and elevated processes are included | 3.1 ms |
| per-core load | `NtQuerySystemInformation(SystemProcessorPerformanceInformation)` | included in fast |
| memory and commit | `GetPerformanceInfo` | included in fast |
| NIC throughput | sysinfo network counters, refreshed at 1 Hz | about 7 ms per refresh |
| TCP connections with owning PID | `GetExtendedTcpTable`, IPv4 and IPv6 | 0.2 ms |
| hostnames | the DNS client cache (`DnsGetCacheDataTable`, then `DnsQuery_W` with `DNS_QUERY_NO_WIRE_QUERY`) every 10 s; reverse DNS on a background thread, once per public address | 0 ms on the sampler |
| image path, description, icon | `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW`, the version resource, `ExtractIconExW`; on demand, off the sampler thread | not on the sampler |

Total sampler cost at full rate: **12.6 ms per second** (1.3% of one core) for 338 processes and 45
connections on a 16-core Windows 11 machine (build 26300), measured with nothing else running. With
a second OSmosis instance running on the same machine it measured 17.4 and 17.6 ms/s (fast 3.2 to
3.6 ms). `fast()` and `procs()` did not change between those runs; the difference was not
investigated further, so the clean 12.6 ms/s figure is the one to trust until it is re-measured on
an idle machine. The portable provider costs 19.0 ms/s
on the same machine. The struct layouts are not in the public SDK; they follow phnt and are pinned
by offset tests plus a live test that reads this process's own row.

## Linux telemetry, without root

The `procfs` provider (`src/telemetry/linux/`), the default on Linux:

| Signal | Source |
|---|---|
| processes, page and hard faults, CPU time, resident set | `/proc/<pid>/stat` (minflt + majflt, majflt, utime + stime, rss) |
| threads, running threads, context switches | every thread's `/proc/<pid>/task/<tid>/status` (`State`, voluntary + nonvoluntary switches); the leader's `RssAnon` + `VmSwap` stand in for private bytes |
| IO bytes | `/proc/<pid>/io` `read_bytes` / `write_bytes` (storage only; `rchar` would count pipes and sockets) |
| kernel threads | folded into one "kernel" process at pid 2 (`PF_KTHREAD` in the stat flags), as Windows has one System process |
| per-core load, memory, commit | `/proc/stat` `cpuN` lines (iowait counts as idle), `/proc/meminfo` (`MemAvailable`, `Committed_AS`, `CommitLimit`) |
| NIC throughput | `/proc/net/dev`, loopback excluded |
| TCP connections with owning PID | ESTABLISHED rows of `/proc/net/tcp` and `tcp6`, owners from the `socket:[inode]` links in `/proc/<pid>/fd`; the fd walk runs only for inodes not seen before and stops when all are found |
| hostnames | reverse DNS with `getnameinfo` on the shared background thread (`resolve.rs`); Linux has no DNS cache readable without a query |

Measured in WSL2 Ubuntu 22.04 (16 cores) under synthetic load, 310 processes, 1313 threads and 200
loopback connection pairs: **17.8 ms/s** (procs 15.5 ms, conns 1.7 ms, fast 0.14 ms), all 400
connection ends attributed. `portable` cost 19.6 ms/s on the same load. The per-thread status reads
dominate; they are what gives running threads and context switches. Without root, other users'
`io` and `fd` entries are unreadable, so those processes show no disk rate and no connections.

## Desktop host (Windows)

- **Raised desktop** (Windows 11 24H2 and later, verified on build 26300): `Progman` carries
  `WS_EX_NOREDIRECTIONBITMAP` and directly contains `SHELLDLL_DefView` (icons) and a `WorkerW`
  (wallpaper). OSmosis becomes a layered child of Progman, z-ordered between the two. Verified by
  enumerating Progman's children while running: DefView, then OSmosis, then WorkerW; after exit the
  tree is back to DefView and WorkerW.
- **Classic layout** (older builds): message `0x052C` makes Explorer create a `WorkerW` behind the
  icons, and OSmosis becomes its child. Implemented, not verified (no older build was available).
- **Occlusion**: every 500 ms, top-level windows that are visible, not minimized, not cloaked and
  not transparent overlays are sampled on a 32 x 18 grid of the primary monitor. Over 95% covered,
  or a locked session, pauses rendering and drops sampling to one round every 5 s. Measured: with
  a maximized window, OSmosis and its WebView2 processes use 2.4% of one core instead of 25.3%.
- **Pointer**: `GetCursorPos` and `GetAsyncKeyState` polled at 30 Hz, forwarded only while the
  pointer is over the desktop. Not a low-level mouse hook: Windows silently removes slow hooks,
  they add input lag, and antivirus treats them as keylogger behaviour.
- **WebView2 data** lives in `%TEMP%\osmosis-webview2\<pid>`, one folder per launch, so a WebView2
  process left over from a killed instance cannot block the next launch. Stale folders are swept at
  startup.

## Desktop host (Linux)

`src/host/linux/`, behind the default `desktop` feature. GTK and wry are driven directly (no tao):
a `gtk::Window` holds a `gtk::Box` that wry's `build_gtk` fills with a WebKitGTK webview, and a
33 ms GLib timer does what the Windows event loop does (`--duration`, Ctrl+C and SIGTERM, the
`ready` handshake, occlusion).

- **Wayland**: the window becomes a wlr-layer-shell surface on the background layer, anchored to
  all edges, exclusive zone -1, no keyboard focus. libgtk-layer-shell is opened with `dlopen`
  (`layer.rs`), because the `gtk-layer-shell` crate is built on gtk 0.18 and wry 0.58 on gtk 0.19.
- **X11**: a borderless `_NET_WM_WINDOW_TYPE_DESKTOP` window over the union of the monitors, kept
  below, sticky, off the taskbar and pager.
- **GNOME on Wayland**, or any Wayland session without the library: GDK is limited to its X11
  backend before `gtk::init`, so the X11 path runs through XWayland. Not verified on GNOME.
- **Occlusion (X11)**: every 500 ms, the windows in `_NET_CLIENT_LIST_STACKING` that are viewable,
  not `_NET_WM_STATE_HIDDEN`, not of desktop type and not ours (`_NET_WM_PID`) go through the
  same 32 x 18 coverage grid as on Windows; over 95% is occluded. Docks count, as the taskbar does
  on Windows. Wayland gives clients no window list, so there it always reports visible.
- **Pointer**: these surfaces receive input themselves, so the page's own mouse events work and
  no PointerSource is needed.
- **Webview profile**: `$XDG_RUNTIME_DIR/osmosis-webkit/<pid>` (else `$XDG_CACHE_HOME`, else
  `~/.cache`), created 0700 and removed on exit. Never the shared `/tmp`: a predictable path there
  can be pre-created or symlinked by another local user, and the cache holds this machine's data.

Verified with `scripts/linux-desktop-smoke.sh` in Docker (Debian trixie, WebKitGTK 4.1) and in CI:
on Xvfb with openbox, preview opens and exits on `--duration`; the wallpaper window is
`_NET_WM_WINDOW_TYPE_DESKTOP` at 1600 x 900; a maximized xterm makes it report `occluded` and closing
it `visible`; on a headless sway the wallpaper takes the layer-shell path. Screenshots of all three
show the full WebGL scene (software rendering).

## Guardrails

- 30 fps cap, 15 fps when the machine is calm, zero frames when hidden or occluded.
- Canvas backing store capped at device pixel ratio 1 (`?dpr=2` in the URL raises it).
- No connected client means no sampling at all; no visible client means one round every 5 s.
- The sampler's own cost is measured continuously and shown in the HUD.
- Measured while rendering at 30 fps on a 3840 x 2400 display: osmosis plus its WebView2 processes
  use about 28% of one core, 1.7% of the 16-core machine. GPU load has not been measured.

## Hostnames

The DNS client cache holds the names applications actually looked up (`api.github.com`) and costs
no network traffic to read. On this machine (build 26300) it stays empty: Windows' own
`Get-DnsClientCache` returns nothing right after a successful lookup, so that path is
implemented but not verified here. The fallback is what TCPView does: one reverse-DNS (PTR) query
per public remote address, on a background thread, never repeated. PTR names are infrastructure
names (`sea30s10-in-f14.1e100.net`), so only the organisation's domain is kept (`1e100.net`).
Measured here: 13 of 28 remote addresses got a name. Those queries go to your configured DNS
server, which already saw the forward lookups; `--no-resolve` turns them off. Private, loopback,
link-local and CGNAT addresses are never looked up. A new connection's first ticker line shows the
address; the name follows within about 10 s.

## Security

The WebSocket carries the process list and the connection table, and any web page can try to open
`ws://127.0.0.1:<port>`. So the server binds to loopback only, each launch generates a random
128-bit token that the WebSocket URL must carry, and upgrades from any other Origin are refused.
Verified with curl: correct token 101, wrong token 403, foreign Origin 403. The HTTP endpoints
check the same token (a wrong token on `/history` returns 403, checked from the page).

## Porting to another OS

| Layer | Windows (done) | Linux | macOS |
|---|---|---|---|
| `TelemetryProvider` | `nt` | `procfs` (done); eBPF (aya) would add scheduler and fault events | `portable` today; native: libproc, `proc_pidinfo` |
| `DesktopPinner` | Progman / WorkerW reparenting | done, as a GTK window: wlr-layer-shell background layer on Wayland, `_NET_WM_WINDOW_TYPE_DESKTOP` on X11 and XWayland | window at `kCGDesktopWindowLevel` |
| `OcclusionDetector` | window coverage grid | `_NET_CLIENT_LIST_STACKING` coverage on X11 (done); none on Wayland | `CGWindowListCopyWindowInfo` |
| `PointerSource` | cursor polling | not needed: the surface receives input directly | `NSEvent.mouseLocation` |
| `procinfo` (path, icon) | image path, version info, icon | image path from `/proc/<pid>/exe`; name and PNG icon of the `.desktop` entry whose `Exec`, `TryExec` or `StartupWMClass` matches the executable (done; SVG-only icons give none) | not done |
| `TelemetryProvider::dns` | DNS cache + reverse DNS | reverse DNS through `getnameinfo` (done) | not done |

wry also supports macOS (WKWebView). Until a macOS host exists, `osmosis serve` there works with
any wallpaper engine that can show a URL. The ordered plan for Linux, and what was verified there so far, is in
[linux-plan.md](linux-plan.md).

## Testing

```
cargo test                                    # 47 on Windows, 57 on Linux
cargo clippy --all-targets                    # 0 warnings
cargo fmt --check
cargo check --target x86_64-unknown-linux-gnu # the cross-OS seams compile
cargo check --target aarch64-apple-darwin
```

The tests cover the engine rules (first snapshot is silent, spawn carries its parent, exit carries
its name, PID reuse, a younger "parent" is rejected, CPU as a share of the machine, counters going
backwards, loopback pairs collapsing, connection open and close, per-core load, NIC rates across
cached counters, 300 ticks of the mock world staying consistent), the NT struct layouts plus a live
read of the process table, cores and memory, the TCP parser against a hand-built row and a live
loopback connection, the occlusion maths and window classification (including the taskbar's
real extended style), the Origin check, the token and the sampling throttle. The doctor has a test
per rule, each checking both when it fires and that its look-alike does not (a sawtooth heap, a
25 s CPU burst). Hostname tests cover the engine keeping names after the DNS cache forgets them,
the organisation-domain rule, that private addresses are never looked up, and a live PTR lookup of
8.8.8.8. Live tests read this test binary's own image path and Notepad's description and icon.
The history ring is tested for its 10-minute window, its byte cap and its range queries.
`tests/serve.rs` runs the real binary in `serve` mode with the OS's default provider: the page and
assets answer, a wrong token and a foreign Origin get 403, and the WebSocket sends a hello, ticks
and a process table that lists the server's own pid.

The Linux parsers (`src/telemetry/linux/parse.rs`) are tested on captured file text: a command name
with spaces and parentheses, kernel-thread flags, both context-switch kinds, storage IO versus
`rchar`, iowait as idle, loopback excluded from NIC totals, ESTABLISHED-only TCP rows with IPv4
mapped in IPv6. Live Linux tests check the provider against its own process (threads, running
state, CPU time, parent), page faults from touching 64 MiB, a loopback connection owned on both
ends, the cores, and the kernel-thread fold; `portable` is checked not to list threads as
processes, which sysinfo does on Linux. `procinfo/linux.rs` is tested on temporary directories:
`.desktop` parsing (main group only, `env` and quoted `Exec`, hidden and non-application entries),
user entries over system ones, window-class matching, and PNG icons in RGBA, RGB and non-square form.

Some tests need the machine they run on: the live NT, TCP, DNS and icon tests need Windows, the
live procfs tests need Linux, and the reverse-DNS tests need a network. The DNS-cache test compares the cache walk with Windows' own
cache-only query; when the cache is empty (as here) that comparison is vacuous and the test prints
`NOT EXERCISED` on stderr.

The X11 occlusion rule (`hides_desktop`) has unit tests: ordinary windows, maximized windows and
docks count; minimized, unmapped, own and desktop-type windows do not. The Linux host end to end is
`scripts/linux-desktop-smoke.sh` (CI job `linux-desktop`), with 14 checks over X11 and Wayland.

Not covered by automated tests: the WebGL frontend's look (checked by headless Edge screenshots,
by capturing the pinned wallpaper window with `PrintWindow` during development, and on Linux by
the smoke test's screenshots, which are checked only for not being a flat fill), and the Ctrl+C path
in wallpaper mode (it shares the shutdown code with `--duration`, which was exercised).

## The doctor in detail

`src/diagnose.rs`, fed with every process table. Each rule must hold for a while before it fires
and be clearly over for a while before it heals, so cells do not flicker between states.

| Condition | Fires when | Heals when |
|---|---|---|
| leak | private bytes rise at least 48 MiB over at least 120 s of a 180 s window, on a steady line (least-squares R^2 >= 0.9) | growth under 12 MiB or R^2 under 0.5 |
| CPU hog | at least 0.9 of a core for 30 s | under 0.5 of a core for 10 s |
| thrashing | at least 100 hard page faults/s for 10 s | under 20/s for 10 s |
| spawn storm | at least 20 children spawned within 30 s | under 5 in 30 s |
| connection burst | at least 25 new TCP connections within 30 s | under 5 in 30 s |

The R^2 condition is what tells a leak from a garbage-collected heap: a sawtooth that grows by 120
MiB and collects every 30 s is not diagnosed (pinned by a test). The thresholds are first guesses;
they are tuned only against the mock world and a few minutes on one machine.

`--provider mock` contains one case of each of the first three kinds visible within two minutes: a
leaking `Electron.exe` (diagnosed at 120 s), a CPU-bound `ffmpeg.exe` (at 30 s), and an
`msbuild.exe` that spawns a storm of `cl.exe` every 90 s.

## Rewind recording

The daemon records every sampling round (tick, process table, connections, events) for 10
minutes, capped at 32 MiB. Measured on this machine: 27.7 KB per round with 340 processes, so 10
minutes at 1 s resolution is about 17 MB. The recording follows the sampling rate: 1 s while the
page is visible, 5 s while the desktop is covered (so "what happened while I was in that maximized
window" is answered at 5 s resolution), and nothing while no page is connected.
