//! Desktop hosting: getting the renderer behind the desktop icons, knowing when it is hidden,
//! and forwarding the pointer (the icon layer sits above us and takes the mouse).
//!
//! Each concern is a small trait so a port is three implementations:
//!
//! | OS            | DesktopPinner                                   | OcclusionDetector              | PointerSource            |
//! |---------------|-------------------------------------------------|--------------------------------|--------------------------|
//! | Windows       | WorkerW / Progman reparenting (done)            | top-level window coverage (done)| GetCursorPos polling (done) |
//! | Linux Wayland | wlr-layer-shell surface on the background layer (done) | none: always visible | the surface gets input directly (done) |
//! | Linux X11     | _NET_WM_WINDOW_TYPE_DESKTOP window (done)       | _NET_CLIENT_LIST_STACKING coverage (done) | the window gets input directly (done) |
//! | macOS         | window at kCGDesktopWindowLevel                 | CGWindowListCopyWindowInfo     | NSEvent.mouseLocation    |

// The pin and pointer seams are Windows-shaped (a native handle, forwarded input); the Linux host
// needs neither, and other OSes compile them unused.
#![cfg_attr(not(all(windows, feature = "desktop")), allow(dead_code))]

use crate::server::{Hub, Visibility};
use std::sync::Arc;
use std::time::Duration;

#[cfg(all(target_os = "linux", feature = "desktop"))]
mod linux;
#[cfg(all(windows, feature = "desktop"))]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerSample {
    /// Client-area physical pixels; (-1, -1) means the pointer left the desktop.
    pub x: i32,
    pub y: i32,
    pub down: bool,
}

pub trait DesktopPinner {
    /// Re-parents the native window `native` behind the desktop icons. Returns a description of
    /// the layout it found, for the log.
    fn pin(&mut self, native: isize) -> Result<String, String>;
    /// Called on shutdown, after the window is hidden and before it is destroyed.
    fn unpin(&mut self, native: isize);
}

pub trait OcclusionDetector {
    fn visibility(&mut self) -> Visibility;
}

pub trait PointerSource {
    /// A new sample when the pointer moved or the button changed while over the desktop.
    fn poll(&mut self) -> Option<PointerSample>;
}

/// Fraction (0..1) of the screen rectangle covered by any of `rects`, sampled on a grid.
/// Pure, shared by every OcclusionDetector that works from window rectangles.
pub fn coverage(rects: &[(i32, i32, i32, i32)], screen: (i32, i32, i32, i32)) -> f32 {
    const GX: i32 = 32;
    const GY: i32 = 18;
    let (sl, st, sr, sb) = screen;
    let (w, h) = ((sr - sl).max(1), (sb - st).max(1));
    let mut covered = 0;
    for gy in 0..GY {
        for gx in 0..GX {
            let x = sl + (2 * gx + 1) * w / (2 * GX);
            let y = st + (2 * gy + 1) * h / (2 * GY);
            if rects
                .iter()
                .any(|&(l, t, r, b)| x >= l && x < r && y >= t && y < b)
            {
                covered += 1;
            }
        }
    }
    covered as f32 / (GX * GY) as f32
}

#[cfg(all(windows, feature = "desktop"))]
pub fn run(
    mode: crate::Mode,
    url: &str,
    hub: Arc<Hub>,
    duration: Option<Duration>,
    no_pause: bool,
) -> Result<(), String> {
    windows::run(mode, url, hub, duration, no_pause)
}

#[cfg(all(target_os = "linux", feature = "desktop"))]
pub fn run(
    mode: crate::Mode,
    url: &str,
    hub: Arc<Hub>,
    duration: Option<Duration>,
    no_pause: bool,
) -> Result<(), String> {
    linux::run(mode, url, hub, duration, no_pause)
}

#[cfg(not(all(any(windows, target_os = "linux"), feature = "desktop")))]
pub fn run(
    _mode: crate::Mode,
    _url: &str,
    _hub: Arc<Hub>,
    _duration: Option<Duration>,
    _no_pause: bool,
) -> Result<(), String> {
    Err(if cfg!(any(windows, target_os = "linux")) {
        "this build has no desktop host (built without the `desktop` feature). Run `osmosis serve` \
         and load the printed URL in a browser or wallpaper engine."
    } else {
        "no native desktop host on this OS yet. Run `osmosis serve` and load the printed URL in a \
         wallpaper host (macOS: Plash)."
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::coverage;

    #[test]
    fn coverage_of_nothing_all_and_half() {
        let s = (0, 0, 1920, 1080);
        assert_eq!(coverage(&[], s), 0.0);
        assert_eq!(coverage(&[(-8, -8, 1928, 1088)], s), 1.0); // a maximized window overhangs
        assert!((coverage(&[(0, 0, 960, 1080)], s) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn overlapping_windows_are_not_double_counted() {
        let s = (0, 0, 1000, 1000);
        let c = coverage(&[(0, 0, 600, 1000), (400, 0, 1000, 1000)], s);
        assert_eq!(c, 1.0);
    }
}
