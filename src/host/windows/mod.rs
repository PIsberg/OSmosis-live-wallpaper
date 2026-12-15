//! Windows desktop host: a borderless WebView2 (via tao + wry) pinned behind the icons, or a
//! normal window in preview mode.

mod occlusion;
mod pin;
mod pointer;

use super::{DesktopPinner, OcclusionDetector, PointerSource};
use crate::Mode;
use crate::server::{Hub, Visibility};
use crate::win32::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::windows::WindowBuilderExtWindows;
use tao::rwh_06::{HasWindowHandle, RawWindowHandle};
use tao::window::WindowBuilder;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

static QUIT: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_console_ctrl(_kind: u32) -> BOOL {
    QUIT.store(true, Ordering::SeqCst);
    1
}

/// Sizes the webview to the window once after pinning. Not called on every Resized event: wry
/// already tracks the window size for a non-child webview, and calling set_bounds from the
/// Resized handler blocked the event loop in preview mode (measured: no event after the second
/// Resized, so --duration and Ctrl+C never fired).
fn fit(webview: &WebView, w: u32, h: u32) {
    let _ = webview.set_bounds(Rect {
        position: PhysicalPosition::new(0, 0).into(),
        size: PhysicalSize::new(w, h).into(),
    });
}

pub fn run(
    mode: Mode,
    url: &str,
    hub: Arc<Hub>,
    duration: Option<Duration>,
    no_pause: bool,
) -> Result<(), String> {
    // Ctrl+C must reach our cleanup: an orphaned child of Progman would linger until Explorer restarts.
    unsafe { SetConsoleCtrlHandler(Some(on_console_ctrl), 1) };
    let wallpaper = mode == Mode::Wallpaper;
    let mut event_loop = EventLoop::new();
    let builder = WindowBuilder::new().with_title("OSmosis");
    let builder = if wallpaper {
        builder
            .with_decorations(false)
            .with_visible(false)
            .with_skip_taskbar(true)
    } else {
        builder.with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0))
    };
    let window = builder
        .build(&event_loop)
        .map_err(|e| format!("window: {e}"))?;
    let hwnd = match window.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get(),
        _ => return Err("not a Win32 window".into()),
    };
    // The page says "ready" once its hooks exist; anything evaluated before that is lost, so the
    // host re-sends its state on every ready (first load, reloads, WebView2 renderer restarts).
    let page_ready = Arc::new(AtomicBool::new(false));
    let ready_flag = page_ready.clone();
    // One WebView2 user-data folder per launch. A shared folder is locked by any WebView2 browser
    // process still alive from an earlier instance (they outlive a killed host by up to a minute),
    // and creation then fails with 0x800700AA "resource in use". Stale folders are swept here; a
    // folder still locked by a live process simply fails to delete and is retried next launch.
    let data_root = std::env::temp_dir().join("osmosis-webview2");
    if let Ok(entries) = std::fs::read_dir(&data_root) {
        for e in entries.flatten() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let data_dir = data_root.join(std::process::id().to_string());
    let mut web_context = WebContext::new(Some(data_dir.clone()));
    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(url)
        .with_ipc_handler(move |req| {
            if req.body() == "ready" {
                ready_flag.store(true, Ordering::SeqCst);
            }
        })
        .with_background_color((3, 6, 10, 255))
        .build(&window)
        .map_err(|e| format!("webview: {e}"))?;

    let mut pinner = pin::WorkerWPinner::default();
    if wallpaper {
        let report = pinner.pin(hwnd)?;
        println!("pinned behind the desktop icons: {report}");
        let mut rc = RECT::default();
        unsafe { GetClientRect(hwnd as HWND, &mut rc) };
        fit(
            &webview,
            (rc.right - rc.left) as u32,
            (rc.bottom - rc.top) as u32,
        );
    }

    let mut occlusion = occlusion::WindowCoverage::new();
    let mut pointer = pointer::DesktopPointer::new(hwnd as HWND);
    let deadline = duration.map(|d| Instant::now() + d);
    let mut next_poll = Instant::now();
    let mut next_occlusion = Instant::now();
    let mut vis = Visibility::Visible;

    event_loop.run_return(|event, _, control_flow| {
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
                return;
            }
            Event::MainEventsCleared => {
                let now = Instant::now();
                if now >= next_poll {
                    next_poll = now + Duration::from_millis(33);
                    if QUIT.load(Ordering::SeqCst) || deadline.is_some_and(|d| now >= d) {
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                    if page_ready.swap(false, Ordering::SeqCst) {
                        let _ = webview.evaluate_script(&format!(
                            "window.__osmosisHost&&window.__osmosisHost({{vis:'{}',wallpaper:{}}})",
                            vis.as_str(),
                            wallpaper
                        ));
                    }
                    if wallpaper {
                        if let Some(s) = pointer.poll() {
                            let _ = webview.evaluate_script(&format!(
                                "window.__osmosisPointer&&window.__osmosisPointer({},{},{})",
                                s.x, s.y, s.down
                            ));
                        }
                        if now >= next_occlusion {
                            next_occlusion = now + Duration::from_millis(500);
                            let v = if no_pause {
                                Visibility::Visible
                            } else {
                                occlusion.visibility()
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
                    }
                }
            }
            _ => {}
        }
        *control_flow = ControlFlow::WaitUntil(next_poll);
    });

    if wallpaper {
        unsafe { ShowWindow(hwnd as HWND, 0) };
        pinner.unpin(hwnd);
    }
    drop(webview);
    drop(window);
    drop(web_context);
    // Best effort: the WebView2 processes may still hold files for a moment; the next launch sweeps.
    let _ = std::fs::remove_dir_all(&data_dir);
    Ok(())
}
