# OSmosis

Rust 2024 crate, one binary. Telemetry daemon + loopback WebSocket server + WebGL2 page + Windows
desktop host. User-facing docs: README.md (build, run, controls). Internals, measurements, test
coverage and porting notes: docs/architecture.md.

## Commands

- Build: `cargo build --release` (the release exe is locked while any osmosis instance runs).
- Gates: `cargo test` (47 on Windows, 57 on Linux), `cargo clippy --all-targets` (0 warnings), `cargo fmt --check`, and
  `cargo check --target x86_64-unknown-linux-gnu` / `--target aarch64-apple-darwin` for the seams.
- While an osmosis instance runs, build elsewhere: `cargo build --release --target-dir target/next`.
- Frontend syntax: `node --check web/main.js` and `node --check web/gl.js`, one file per call
  (with two files it checks only the first). CI: `.github/workflows/ci.yml`. Doctor demo: `--provider mock`
  (hog at 30 s, spawn storm at 6 s and every 90 s, leak at 120 s).
- Sampler cost: `target/release/osmosis bench [--provider portable]` (default provider: `nt` on
  Windows, `procfs` on Linux).
- Linux desktop host: needs `libwebkit2gtk-4.1-dev libgtk-3-dev`. WSL here has neither and no sudo,
  so build and test it in Docker (Debian trixie + those packages + xvfb openbox x11-apps xdotool wmctrl
  imagemagick sway grim libgtk-layer-shell0), running
  `dbus-run-session -- bash scripts/linux-desktop-smoke.sh target/release/osmosis <out>`.
- Frontend without rebuilds: `OSMOSIS_WEB_DIR=web target/release/osmosis serve --provider mock --token <16+ chars>`,
  then open the printed URL. Release builds embed `web/` via `include_str!`, so rebuild before
  testing preview or wallpaper mode.

## Layout

- `src/telemetry/`: `TelemetryProvider` trait; `windows/` (NT + TCP), `linux/` (procfs; `parse.rs` is
  pure and fixture-tested), `portable.rs` (sysinfo), `mock.rs`, `resolve.rs` (reverse DNS, shared).
  Providers return cumulative counters only; all diffing lives in `src/engine.rs` and is unit-tested.
- `src/host/`: `DesktopPinner`, `OcclusionDetector`, `PointerSource` traits; `windows/` implements them.
  `linux/`: GTK window + wry `build_gtk`, layer-shell via dlopen (`layer.rs`), X11 occlusion (`occlusion.rs`).
  The host is behind the default `desktop` feature; `--no-default-features` is serve-only.
- `src/server.rs`: hub, token and Origin check, embedded assets, 10-minute history ring, the
  `/history`, `/info/{pid}`, `/icon/{pid}` endpoints. `src/runtime.rs`: the sampler thread.
- `src/diagnose.rs`: the doctor (leak, hog, thrash, spawner, chatty), pure and unit-tested.
- `src/procinfo.rs`: image path, description, icon, fetched on demand (not on the sampler).
  Linux (`procinfo/linux.rs`): `.desktop` entry name and hicolor/pixmaps PNG icon.
- `web/main.js`: world model, physics, particles, UI. `web/gl.js`: renderer.

## Traps already hit (do not rediscover)

- Windows 11 24H2+ is the "raised desktop": DefView and WorkerW are children of Progman. The
  classic sibling-WorkerW recipe finds nothing there.
- Calling `webview.set_bounds` from the tao `Resized` handler blocks the event loop in preview
  mode. wry already sizes a non-child webview; only fit once after pinning.
- Script the host's JS only after the page posts `ready` over wry IPC; earlier
  `evaluate_script` calls are silently lost.
- The taskbar (`Shell_TrayWnd`) has ex-style 0x88 (tool window, topmost). The occlusion filter
  drops tool windows, so taskbar classes are exempt; otherwise a maximized window never counts as occluding.
- A killed osmosis leaves WebView2 processes alive for up to a minute; with a shared user-data
  folder the next launch fails with 0x800700AA. Hence one folder per launch under %TEMP%.
- Probing windows from PowerShell: `$null` passed to a `string` P/Invoke parameter becomes "",
  so `FindWindow("Progman", $null)` finds nothing. Use `[NullString]::Value`.
- Do not use `timeout` to stop preview or wallpaper runs; use `--duration` so cleanup runs.
- The DNS client cache is empty on this machine (build 26300): `Get-DnsClientCache` returns 0
  right after a lookup. Hostnames here come from the reverse-DNS fallback; the cache test prints
  `NOT EXERCISED`.
- The mock's pids are fake: icon and info requests are skipped for `provider == mock`, or they
  would resolve unrelated real processes.
- The auto-mode checker refuses scripts containing `\uXXXX` escapes; write the literal character
  (see `SYM` in main.js) or `chr()` in Python.
- `gtk-layer-shell` (crate) needs gtk 0.18; wry 0.58 uses gtk 0.19. Hence the dlopen in
  `host/linux/layer.rs`. glib 0.22 has no `unix_signal_add_local`; the Linux host uses a libc
  handler that sets an atomic, like the Windows one.
- GTK creates a hidden 10x10 client-leader window with the same title; `xdotool search` needs
  `--onlyvisible` to find the real one.
- In a script that starts Xvfb or sway in the background, `wait` only on the osmosis pid: a bare
  `wait` waits for the display server forever.
- Reverse DNS of 8.8.8.8 fails inside Docker (its embedded resolver); it passes in WSL and CI.
