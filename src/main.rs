//! OSmosis: your operating system as a living cell culture under a dark-field microscope.
//!
//! One binary, three layers: a telemetry sampler (`telemetry` + `engine` + `runtime`), a
//! loopback WebSocket server with an embedded WebGL2 frontend (`server`, `web/`), and a
//! desktop host that pins the frontend behind the desktop icons (`host`).

mod diagnose;
mod engine;
mod host;
mod model;
mod procinfo;
mod runtime;
mod server;
mod telemetry;
#[cfg(windows)]
mod win32;

use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A normal window (default).
    Preview,
    /// Behind the desktop icons.
    Wallpaper,
    /// Server only: open the printed URL in a browser or a wallpaper engine (Lively, Hidamari, Plash).
    Serve,
    /// Time each provider call and print the cost.
    Bench,
}

const USAGE: &str = "usage: osmosis [preview|wallpaper|serve] [options]

modes:
  preview     a normal window (default)
  wallpaper   pinned behind the desktop icons; Ctrl+C restores the desktop
  serve       server only; prints a URL for a browser or a wallpaper engine
  bench       time each telemetry call (the sampler's own cost)

options:
  --provider <nt|portable|mock>   telemetry source (default: nt on Windows, portable elsewhere)
  --port <n>                      port on 127.0.0.1 (default: 0 = any free port; serve: 8765)
  --token <hex>                   fixed access token instead of a random one (serve + Lively)
  --fps <n>                       frame-rate cap for the renderer (default 30)
  --duration <seconds>            exit after this long
  --open                          serve: also open the URL in the default browser
  --no-pause                      wallpaper: keep rendering when windows cover the desktop
                                  (screen capture, debugging); costs GPU time while hidden
  --no-resolve                    no reverse-DNS queries for remote addresses (hostnames then
                                  come only from the local DNS cache)";

struct Args {
    mode: Mode,
    provider: String,
    port: Option<u16>,
    token: Option<String>,
    fps: Option<u32>,
    duration: Option<Duration>,
    open: bool,
    no_pause: bool,
    no_resolve: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        mode: Mode::Preview,
        provider: telemetry::default_name().to_string(),
        port: None,
        token: None,
        fps: None,
        duration: None,
        open: false,
        no_pause: false,
        no_resolve: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "preview" => a.mode = Mode::Preview,
            "wallpaper" => a.mode = Mode::Wallpaper,
            "serve" => a.mode = Mode::Serve,
            "bench" => a.mode = Mode::Bench,
            "--provider" => a.provider = val("--provider")?,
            "--mock" => a.provider = "mock".into(),
            "--port" => a.port = Some(val("--port")?.parse().map_err(|_| "bad --port")?),
            "--token" => {
                let t = val("--token")?;
                if t.len() < 16 || !t.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return Err("--token must be at least 16 alphanumeric characters".into());
                }
                a.token = Some(t);
            }
            "--fps" => a.fps = Some(val("--fps")?.parse().map_err(|_| "bad --fps")?),
            "--duration" => {
                a.duration = Some(Duration::from_secs_f64(
                    val("--duration")?.parse().map_err(|_| "bad --duration")?,
                ))
            }
            "--open" => a.open = true,
            "--no-pause" => a.no_pause = true,
            "--no-resolve" => a.no_resolve = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument '{other}'")),
        }
    }
    Ok(a)
}

fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(e) = r {
        eprintln!("could not open a browser: {e}");
    }
}

fn bench(mut p: Box<dyn telemetry::TelemetryProvider>) {
    use std::time::{Duration, Instant};
    const N: u32 = 20;
    let mean_ms = |f: &mut dyn FnMut(), spacing: Duration| {
        f(); // warm-up
        let mut total = Duration::ZERO;
        for _ in 0..N {
            std::thread::sleep(spacing); // real cadence, so the provider's 1 Hz caches behave as in production
            let t = Instant::now();
            f();
            total += t.elapsed();
        }
        total.as_secs_f64() * 1000.0 / N as f64
    };
    let fast = mean_ms(&mut || drop(p.fast()), Duration::from_millis(250));
    let procs = mean_ms(&mut || drop(p.procs()), Duration::ZERO);
    let conns = mean_ms(&mut || drop(p.conns()), Duration::ZERO);
    let dns = mean_ms(&mut || drop(p.dns()), Duration::ZERO);
    let snapshot = p.procs();
    let hard: u64 = snapshot.iter().filter_map(|x| x.hard_faults).sum();
    let soft: u64 = snapshot.iter().map(|x| x.page_faults).sum();
    println!(
        "provider {}: fast {fast:.3} ms, procs {procs:.3} ms, conns {conns:.3} ms, dns {dns:.3} ms (mean of {N})",
        p.caps().provider
    );
    println!(
        "sampler cost at full rate: {:.1} ms/s (fast x4 + procs + conns per second, dns every 10 s); {} names in the DNS cache",
        fast * 4.0 + procs + conns + dns / 10.0,
        p.dns().len()
    );
    println!(
        "{} processes, {} connections; cumulative page faults {soft}, hard faults {hard}",
        snapshot.len(),
        p.conns().len()
    );
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}\n");
            }
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let provider = telemetry::create(&args.provider, !args.no_resolve).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    if args.mode == Mode::Bench {
        bench(provider);
        return;
    }
    let token = args.token.clone().unwrap_or_else(server::random_token);
    let hub = Arc::new(server::Hub::new(token.clone()));
    runtime::spawn_sampler(provider, hub.clone());
    let port = args
        .port
        .unwrap_or(if args.mode == Mode::Serve { 8765 } else { 0 });
    let port = server::start(hub.clone(), port).unwrap_or_else(|e| {
        eprintln!("cannot listen on 127.0.0.1:{port}: {e}");
        std::process::exit(1);
    });
    let mut url = format!("http://127.0.0.1:{port}/?t={token}");
    if let Some(f) = args.fps {
        url.push_str(&format!("&fps={f}"));
    }
    println!(
        "OSmosis {} | provider {} | {}",
        env!("CARGO_PKG_VERSION"),
        args.provider,
        url
    );

    match args.mode {
        Mode::Serve => {
            if args.open {
                open_in_browser(&url);
            }
            match args.duration {
                Some(d) => std::thread::sleep(d),
                None => loop {
                    std::thread::sleep(Duration::from_secs(3600));
                },
            }
        }
        mode => {
            if let Err(e) = host::run(mode, &url, hub, args.duration, args.no_pause) {
                eprintln!("desktop host failed: {e}");
                std::process::exit(1);
            }
        }
    }
}
