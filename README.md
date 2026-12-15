# OSmosis

Your operating system as a living cell culture under a dark-field microscope, running as an
interactive desktop wallpaper.

Every process is a cell: its size is its memory, its colour its app family, its nucleus glows with
CPU use and its membrane trembles with context switches. New processes bud off their parents and
exiting ones rupture. The CPU cores form a beating heart in the middle, and network connections grow
filaments to spores on the screen edge, labelled with the remote organisation.

It is also a tool:

- **Doctor.** Flags sustained trouble (memory leak, CPU hog, page-fault thrashing, spawn storm,
  connection burst). The affected cell grows pulsing spikes, and the finding is listed in plain
  words.
- **Rewind.** A timeline of the last 10 minutes. Click it to replay what happened, at 4x speed.
- **Details on hover.** App icons, executable path and description, CPU, memory, threads, disk,
  page faults and connections for any process.
- **Search.** Find processes by name, path or description.

It needs no admin rights and sends nothing anywhere, except reverse-DNS lookups for hostnames
(`--no-resolve` turns those off). It runs on Windows and Linux (X11 and Wayland); on macOS only
`serve` works, inside a wallpaper engine.

## Requirements

- Windows 11 (developed and tested on build 26300); Windows 10 should work but is untested
- [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/),
  preinstalled on Windows 11
- [Rust](https://rustup.rs/) with edition 2024 support; built and tested with Rust 1.100
- A GPU and driver with WebGL2 support

On Linux instead of WebView2:

- WebKitGTK 4.1 and GTK 3. To build: `libwebkit2gtk-4.1-dev` and `libgtk-3-dev` (Debian and
  Ubuntu names). `cargo build --release --no-default-features` builds a serve-only binary that
  needs neither.
- For wallpaper mode on Wayland: `libgtk-layer-shell0` (loaded at run time) and a compositor with
  wlr-layer-shell (sway, Hyprland, KDE Plasma). GNOME on Wayland has none, so there OSmosis uses
  XWayland.

## Build

From the repository root:

```
cargo build --release
```

The binary is `target\release\osmosis.exe` (about 2.8 MB, self-contained: the web page is
embedded). A clean release build took 1 min 32 s on a 16-core machine.

Windows locks the exe while OSmosis runs, so stop it before rebuilding, or build somewhere else:

```
cargo build --release --target-dir target/next
```

## Run

```
.\target\release\osmosis.exe                 # preview in a normal window
.\target\release\osmosis.exe wallpaper       # live wallpaper behind your desktop icons
.\target\release\osmosis.exe --provider mock # a busy synthetic machine, for a demo
```

On Linux the binary is `target/release/osmosis` and the modes are the same. Wallpaper mode is a
background-layer surface on Wayland and a desktop-type window on X11; Ctrl+C or `--duration`
ends it.

Stop it with **Ctrl+C** in the terminal it was started from; the wallpaper goes away and your
normal background returns. Run wallpaper mode from its own terminal window, so Ctrl+C reaches it.

In wallpaper mode OSmosis only renders while the desktop is visible. Press **Win+D** to see it. When
windows cover the desktop it pauses by itself and uses almost no CPU.

### Modes

| Mode | What it does |
|---|---|
| `preview` (default) | opens a normal 1280 x 800 window |
| `wallpaper` | pins the view behind the desktop icons |
| `serve` | runs only the server and prints a URL to open in a browser or another wallpaper engine |
| `bench` | measures what one round of sampling costs on this machine, then exits |

### Options

| Option | Meaning |
|---|---|
| `--provider nt\|procfs\|portable\|mock` | where the data comes from: `nt` (Windows native, default there), `procfs` (Linux native, default there), `portable` (cross-platform, fewer details), `mock` (synthetic) |
| `--fps <n>` | frame-rate cap (default 30; drops to 15 while the machine is calm) |
| `--duration <s>` | exit after this many seconds |
| `--no-pause` | wallpaper: keep rendering while windows cover the desktop (for screen capture) |
| `--no-resolve` | no reverse-DNS lookups; spores then show IP addresses |
| `--port <n>` | port on 127.0.0.1 (default: any free port; `serve`: 8765) |
| `--token <hex>` | fixed access token (at least 16 characters) instead of a random one, for a stable URL |
| `--open` | `serve`: also open the URL in the default browser |

`osmosis --help` prints the same list.

### Other wallpaper engines

To run OSmosis inside Lively Wallpaper (Windows), Hidamari (Linux) or Plash (macOS), start the
server with a fixed token and point the engine at the printed URL:

```
osmosis serve --token 0123456789abcdef0123
```

## Controls

| Action | Effect |
|---|---|
| hover a cell | details, and its family lights up |
| click a cell | pin its family; Esc clears |
| click a doctor entry (top left) | find and pin that process |
| click the timeline (bottom left) | rewind to that moment and replay at 4x; LIVE or Esc returns |
| click the heart, or `?` | legend |
| `h` | hide or show the HUD |
| `/` | search by name, path or description; Enter keeps the filter, Esc clears it |
| drag a cell | throw it (preview window only) |
| click empty space | a ripple |

On the wallpaper, the desktop icons sit on top and take the mouse, so OSmosis follows the pointer
itself: hovering and clicking work, but dragging and keyboard shortcuts do not.

## What you are looking at

| Visual | OS signal |
|---|---|
| cell area | working set; all cells together cover 40% of the screen at 100% RAM use |
| cell colour | app lineage: the highest ancestor below the shell (explorer, services, svchost) |
| nucleus glow | CPU share of the whole machine |
| membrane wobble | context switches per second (sum over the process's threads) |
| granules | thread count; lit granules are threads in the Running state at the sample |
| plankton | processes too small to be a cell, orbiting their nearest cell ancestor |
| tethers | parent to child |
| budding, shock ring, "+ name" | a process was spawned |
| rupture into debris that drifts back to the parent | a process exited |
| heart petals | load per logical core; the beat rate follows context switches per second |
| gold particles (ATP) | CPU time flowing from the heart to a process |
| blue bubbles rising / amber particles sinking | disk reads / writes per process, from the sediment bed |
| red vesicles | hard page faults, hauled up from the backing store |
| app icon in the nucleus | the executable's icon (Windows; cells with a radius of 16 px or more) |
| filament to a spore on the rim | an established TCP connection, labelled with the remote hostname when known; the spore's position is fixed by the remote's organisation (`github.com`), or by its /16 (IPv6 /32) without a name, so one organisation clusters in one place; green 443, yellow 80, violet other |
| spiky membrane, pulsing halo | a diagnosis from the doctor: violet leak, orange CPU hog, red thrashing, lime spawn storm, blue connection burst; a small process gets a pulsing ring instead |
| timeline, bottom left | system CPU (area) and memory (line) for the last 10 minutes, with a coloured tick where a diagnosis started |
| cyan synapse between two cells | a loopback TCP connection between two local processes |
| amber glow at the screen edge | commit charge above 75% of the commit limit |
| warm medium | CPU fever, total load above 80% |
| dashed ring | OSmosis itself, so its own footprint is visible |

The HUD (top left) shows the numbers, including what OSmosis itself costs in milliseconds of
sampling per second. The ticker (bottom right) lists spawns, exits, new connections, diagnoses and
recoveries as they happen.

## The doctor

| Condition | Flagged when |
|---|---|
| leak | private memory grows steadily by 48 MiB or more over at least 2 minutes |
| CPU hog | 0.9 of a core or more for 30 s |
| thrashing | 100 hard page faults per second or more for 10 s |
| spawn storm | 20 or more child processes within 30 s |
| connection burst | 25 or more new connections within 30 s |

A finding clears once the condition has clearly stopped. The thresholds are first guesses, and the
exact rules are in [docs/architecture.md](docs/architecture.md). `--provider mock` shows a hog
after 30 s, a spawn storm within seconds, and a leak after 2 minutes.

## Privacy and resource use

- The page is served on `127.0.0.1` only. Every launch generates a random access token, and
  requests without it, or from another website, are refused.
- Hostnames come from reverse-DNS (PTR) lookups, one per public remote address, sent to your
  normal DNS server. `--no-resolve` turns them off. Private and local addresses are never looked
  up.
- The last 10 minutes are kept in memory for rewind (about 17 MB with 340 processes) and never
  written to disk.
- Measured on a 16-core machine: sampling costs 12.6 ms per second. Rendering at 30 fps costs
  about 28% of one core (1.7% of the machine), and about 2.4% of one core while the desktop is
  covered. GPU load has not been measured.

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| The wallpaper does not show | It renders only while the desktop is visible: press Win+D. The terminal prints `desktop visibility: occluded` while paused. |
| `cargo build` fails with "Access is denied" | OSmosis is still running and Windows locks the exe. Stop it with Ctrl+C, or build with `--target-dir target/next`. |
| The window is blank or shows "WebView2" errors | Install or repair the WebView2 Runtime (link above). |
| Spores show IP addresses, not names | The address has no reverse-DNS name, or `--no-resolve` is on. A new connection shows its name within about 10 s. |
| No icon in a cell | Windows: the process is protected (System, some services), or its executable has no icon (svchost). Linux: no `.desktop` entry names its executable, or the entry's icon exists only as SVG. |

## Development

```
cargo test                     # 47 on Windows, 55 on Linux; some read live data, two need a network
cargo clippy --all-targets     # expected: 0 warnings
cargo fmt --check
cargo check --target x86_64-unknown-linux-gnu   # the Linux and macOS seams still compile
cargo check --target aarch64-apple-darwin
```

The cross-target checks need `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin`.
CI (`.github/workflows/ci.yml`) runs fmt, clippy and the tests on Windows and Linux, the macOS
cross-check, a serve-only Linux build without GTK, `node --check` on each frontend file, and
`scripts/linux-desktop-smoke.sh`: preview and wallpaper on Xvfb with openbox and on a headless sway,
with screenshots kept as a build artifact.

To work on the frontend without rebuilding, serve `web/` from disk and reload the browser
(PowerShell):

```
$env:OSMOSIS_WEB_DIR = "web"
.\target\release\osmosis.exe serve --provider mock --token 0123456789abcdef0123 --open
```

A release build embeds `web/`, so rebuild before testing preview or wallpaper mode.

| Path | What it holds |
|---|---|
| `src/telemetry/` | data sources: `windows/` and `linux/` (native), `portable.rs`, `mock.rs`, `resolve.rs` (reverse DNS) |
| `src/engine.rs` | turns raw counters into rates, identities and events |
| `src/diagnose.rs` | the doctor |
| `src/server.rs`, `src/runtime.rs` | loopback server, history, and the sampling thread |
| `src/host/` | the desktop host: `windows/` (pinning, occlusion, pointer), `linux/` (GTK window, layer-shell, X11 occlusion) |
| `web/` | the page: `main.js` (world, physics, UI) and `gl.js` (WebGL2 renderer) |

Internals, measurements, test coverage and notes on porting to Linux and macOS are in
[docs/architecture.md](docs/architecture.md).

## Known limits

- Processes and connections that live for less than a second are usually missed.
- With several monitors, one canvas spans all of them.
- Only the first 64 CPU cores are shown.
- macOS runs only through `serve` with a third-party wallpaper engine; there is no native desktop
  host for it yet.
- Linux wallpaper mode is verified on a virtual X server (Xvfb with openbox) and a headless sway,
  not yet on a real desktop. GNOME on Wayland (through XWayland) and KDE Plasma are untested. On
  Wayland OSmosis cannot see other windows, so it never pauses for occlusion. Where a file manager
  draws the desktop icons (Nautilus, Nemo, Caja, xfdesktop), those icons are a desktop window of
  their own, and OSmosis may cover them. See [docs/linux-plan.md](docs/linux-plan.md).
- On Linux, without root, other users' processes (root daemons included) show no disk rates and
  no connections: their `/proc/<pid>/io` and `/proc/<pid>/fd` are not readable.
- Wallpaper mode is verified on Windows 11's current desktop layout. The code path for older
  Windows builds is untested.
