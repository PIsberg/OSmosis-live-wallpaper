//! Linux desktop host: a WebKitGTK webview (through wry) in a GTK window.
//!
//! - Preview: a normal window.
//! - Wallpaper on Wayland: a wlr-layer-shell surface on the background layer (wlroots compositors
//!   such as sway, KDE Plasma), through libgtk-layer-shell (`layer.rs`).
//! - Wallpaper on X11: a borderless window of type `_NET_WM_WINDOW_TYPE_DESKTOP` over the whole
//!   screen, kept below and on every workspace. GNOME on Wayland has no layer-shell, so there
//!   (and wherever the layer-shell library is missing) wallpaper mode asks GDK for its X11
//!   backend and runs through XWayland.
//!
//! Unlike the Windows icon layer, nothing sits above these surfaces taking the mouse, so the page
//! gets pointer events itself and no PointerSource is needed. Occlusion is read from the window
//! manager on X11 (`occlusion.rs`); a Wayland client cannot see other windows, so there it always
//! reports visible.

mod layer;
mod occlusion;

use super::OcclusionDetector;
use crate::Mode;
use crate::server::{Hub, Visibility};
use gtk::glib::{self, ControlFlow};
use gtk::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wry::{WebContext, WebViewBuilder, WebViewBuilderExtUnix};

/// Where WebKit keeps this launch's profile (cache, local storage). Never the shared /tmp: a
/// predictable path there can be created first, or symlinked, by another local user, and the cache
/// holds this machine's process and connection data. `$XDG_RUNTIME_DIR` is per-user and 0700; the
/// fallbacks are inside the user's home.
fn webkit_data_dir(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
    pid: u32,
) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    // the XDG spec: relative or empty values are to be ignored
    let abs = |k: &str| env(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = abs("XDG_RUNTIME_DIR")
        .or_else(|| abs("XDG_CACHE_HOME"))
        .or_else(|| abs("HOME").map(|h| h.join(".cache")))?;
    Some(base.join("osmosis-webkit").join(pid.to_string()))
}

/// Creates `dir` and its missing parents as 0700. A leftover from an earlier launch with the same
/// pid is ours (the base is private), so it is cleared first.
fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::remove_dir_all(dir);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

static QUIT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    QUIT.store(true, Ordering::SeqCst);
}

/// Whether this is a Wayland session where a background surface needs XWayland: GNOME (Mutter has
/// no wlr-layer-shell) or any compositor when the layer-shell library is not installed.
fn wallpaper_needs_xwayland(layer_available: bool) -> bool {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x = std::env::var_os("DISPLAY").is_some();
    let gnome = std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("gnome")));
    wayland && x && (gnome || !layer_available)
}

pub fn run(
    mode: Mode,
    url: &str,
    hub: Arc<Hub>,
    duration: Option<Duration>,
    no_pause: bool,
) -> Result<(), String> {
    let wallpaper = mode == Mode::Wallpaper;
    let layer = layer::LayerShell::load();
    if wallpaper && wallpaper_needs_xwayland(layer.is_some()) {
        println!(
            "Wayland session without a usable wlr-layer-shell: using XWayland for the wallpaper"
        );
        gtk::gdk::set_allowed_backends("x11");
    }
    gtk::init().map_err(|e| format!("GTK: {e} (is DISPLAY or WAYLAND_DISPLAY set?)"))?;
    let display = gtk::gdk::Display::default().ok_or("GTK: no display")?;
    let wayland = display.type_().name().contains("Wayland");

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("OSmosis");
    let mut occlusion: Option<occlusion::X11Coverage> = None;
    if wallpaper {
        if wayland {
            let l = layer.as_ref().ok_or_else(|| {
                format!(
                    "wallpaper mode on Wayland needs {} (package gtk-layer-shell or \
                     libgtk-layer-shell0). Or run `osmosis serve` in a wallpaper engine.",
                    layer::LIBRARY
                )
            })?;
            if !l.supported() {
                return Err("this Wayland compositor has no wlr-layer-shell. Run with \
                     GDK_BACKEND=x11 to use XWayland, or `osmosis serve` in a wallpaper engine."
                    .into());
            }
            l.make_background(&window);
            println!(
                "wallpaper: wlr-layer-shell background layer (occlusion is not visible to Wayland clients)"
            );
        } else {
            let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for i in 0..display.n_monitors() {
                if let Some(g) = display.monitor(i).map(|m| m.geometry()) {
                    x0 = x0.min(g.x());
                    y0 = y0.min(g.y());
                    x1 = x1.max(g.x() + g.width());
                    y1 = y1.max(g.y() + g.height());
                }
            }
            if x0 > x1 {
                return Err("GTK: no monitors".into());
            }
            window.set_type_hint(gtk::gdk::WindowTypeHint::Desktop);
            window.set_decorated(false);
            window.set_skip_taskbar_hint(true);
            window.set_skip_pager_hint(true);
            window.set_keep_below(true);
            window.stick();
            window.move_(x0, y0);
            window.set_default_size(x1 - x0, y1 - y0);
            occlusion = occlusion::X11Coverage::connect();
            println!(
                "wallpaper: X11 desktop window {}x{} at {x0},{y0}",
                x1 - x0,
                y1 - y0
            );
        }
    } else {
        window.set_default_size(1280, 800);
    }

    // The page says "ready" once its hooks exist; anything evaluated earlier is lost, so the host
    // re-sends its state on every ready (first load and reloads).
    let page_ready = Arc::new(AtomicBool::new(false));
    let ready_flag = page_ready.clone();
    let data_dir = webkit_data_dir(|k| std::env::var_os(k), std::process::id())
        .ok_or("no private directory for the webview profile: set XDG_RUNTIME_DIR or HOME")?;
    create_private_dir(&data_dir)
        .map_err(|e| format!("webview profile {}: {e}", data_dir.display()))?;
    let mut web_context = WebContext::new(Some(data_dir.clone()));
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.add(&vbox);
    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(url)
        .with_ipc_handler(move |req| {
            if req.body() == "ready" {
                ready_flag.store(true, Ordering::SeqCst);
            }
        })
        .with_background_color((3, 6, 10, 255))
        .build_gtk(&vbox)
        .map_err(|e| format!("webview: {e}"))?;
    window.connect_delete_event(|_, _| {
        gtk::main_quit();
        glib::Propagation::Proceed
    });
    window.show_all();

    // Ctrl+C and SIGTERM must reach the cleanup below, as on Windows: the handler only sets a
    // flag (async-signal-safe), the timer acts on it.
    // SAFETY: `on_signal` only stores to an atomic.
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    let deadline = duration.map(|d| Instant::now() + d);
    let mut next_occlusion = Instant::now();
    let mut vis = Visibility::Visible;
    glib::timeout_add_local(Duration::from_millis(33), move || {
        let now = Instant::now();
        if QUIT.load(Ordering::SeqCst) || deadline.is_some_and(|d| now >= d) {
            gtk::main_quit();
            return ControlFlow::Break;
        }
        if page_ready.swap(false, Ordering::SeqCst) {
            let _ = webview.evaluate_script(&format!(
                "window.__osmosisHost&&window.__osmosisHost({{vis:'{}',wallpaper:{}}})",
                vis.as_str(),
                wallpaper
            ));
        }
        if let Some(o) = occlusion.as_mut()
            && now >= next_occlusion
        {
            next_occlusion = now + Duration::from_millis(500);
            let v = if no_pause {
                Visibility::Visible
            } else {
                o.visibility()
            };
            if v != vis {
                vis = v;
                println!("desktop visibility: {}", v.as_str());
                hub.set_host_visibility(v);
                let _ = webview.evaluate_script(&format!(
                    "window.__osmosisHost&&window.__osmosisHost({{vis:'{}'}})",
                    v.as_str()
                ));
            }
        }
        ControlFlow::Continue
    });

    gtk::main();
    window.hide();
    drop(web_context);
    let _ = std::fs::remove_dir_all(&data_dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::webkit_data_dir;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let v: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| v.iter().find(|(n, _)| n == k).map(|(_, x)| x.into())
    }

    #[test]
    fn the_webview_profile_lives_in_a_private_per_user_directory() {
        let all = env(&[
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("XDG_CACHE_HOME", "/home/u/.cache2"),
            ("HOME", "/home/u"),
        ]);
        assert_eq!(
            webkit_data_dir(all, 42),
            Some(PathBuf::from("/run/user/1000/osmosis-webkit/42"))
        );
        let cache = env(&[("XDG_CACHE_HOME", "/home/u/.cache2"), ("HOME", "/home/u")]);
        assert_eq!(
            webkit_data_dir(cache, 42),
            Some(PathBuf::from("/home/u/.cache2/osmosis-webkit/42"))
        );
        let home = env(&[("HOME", "/home/u"), ("XDG_RUNTIME_DIR", "")]);
        assert_eq!(
            webkit_data_dir(home, 42),
            Some(PathBuf::from("/home/u/.cache/osmosis-webkit/42"))
        );
        // nothing private to use: no profile rather than the shared temp directory
        assert_eq!(webkit_data_dir(env(&[]), 42), None);
        assert_eq!(
            webkit_data_dir(env(&[("XDG_RUNTIME_DIR", "relative")]), 42),
            None
        );
    }

    #[test]
    fn the_profile_directory_is_created_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("osmosis-perm-{}", std::process::id()));
        let dir = base.join("osmosis-webkit").join("7");
        super::create_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(mode, 0o700);
    }
}
