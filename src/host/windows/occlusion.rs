//! "Is anyone looking at the desktop?" from the top-level window list: visible, not minimized,
//! not cloaked (other virtual desktops, suspended UWP), not a transparent overlay. Covering more
//! than 95% of the primary monitor counts as occluded. A locked session counts as locked.

use crate::host::{OcclusionDetector, coverage};
use crate::server::Visibility;
use crate::win32::*;

const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
/// The desktop itself. The taskbar (Shell_TrayWnd) is deliberately not here: it hides the desktop
/// like any window, and a maximized window leaves exactly the taskbar's strip uncovered.
const DESKTOP_CLASSES: [&str; 2] = ["Progman", "WorkerW"];

/// Taskbars are topmost tool windows (ex-style 0x88), so the overlay filter below would drop them.
const TASKBAR_CLASSES: [&str; 2] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

/// Whether a visible, non-minimized, non-cloaked top-level window hides the desktop behind it.
pub fn hides_desktop(class: &str, ex_style: isize, own_window: bool) -> bool {
    if own_window || DESKTOP_CLASSES.contains(&class) {
        return false;
    }
    TASKBAR_CLASSES.contains(&class)
        || ex_style & (WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0
}

pub struct WindowCoverage {
    own_pid: u32,
}

impl WindowCoverage {
    pub fn new() -> Self {
        WindowCoverage {
            own_pid: std::process::id(),
        }
    }
}

struct Collect {
    own_pid: u32,
    rects: Vec<(i32, i32, i32, i32)>,
}

unsafe extern "system" fn collect(hwnd: HWND, l: LPARAM) -> BOOL {
    let c = unsafe { &mut *(l as *mut Collect) };
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return 1;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4) == 0
            && cloaked != 0
        {
            return 1;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !hides_desktop(
            &class_name(hwnd),
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE),
            pid == c.own_pid,
        ) {
            return 1;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc) != 0 && rc.right > rc.left && rc.bottom > rc.top {
            c.rects.push((rc.left, rc.top, rc.right, rc.bottom));
        }
    }
    1
}

fn locked() -> bool {
    let h = unsafe { OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP) };
    if h.is_null() {
        return true;
    }
    unsafe { CloseDesktop(h) };
    false
}

impl OcclusionDetector for WindowCoverage {
    fn visibility(&mut self) -> Visibility {
        if locked() {
            return Visibility::Locked;
        }
        let mut c = Collect {
            own_pid: self.own_pid,
            rects: Vec::new(),
        };
        unsafe { EnumWindows(collect, &mut c as *mut Collect as LPARAM) };
        let screen = unsafe {
            (
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
            )
        };
        if coverage(&c.rects, screen) > 0.95 {
            Visibility::Occluded
        } else {
            Visibility::Visible
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::coverage;

    #[test]
    fn a_maximized_window_plus_the_taskbar_occludes_the_desktop() {
        // 1920x1080 screen, 48 px taskbar, a maximized window over the work area.
        let screen = (0, 0, 1920, 1080);
        // Extended styles as measured on Windows 11 build 26300: the taskbar is a topmost tool window (0x88).
        let windows = [
            (
                "CASCADIA_HOSTING_WINDOW_CLASS",
                0x0020_0100,
                (-8, -8, 1928, 1040),
            ),
            ("Shell_TrayWnd", 0x88, (0, 1032, 1920, 1080)),
        ];
        let rects: Vec<_> = windows
            .iter()
            .filter(|(class, ex, _)| hides_desktop(class, *ex, false))
            .map(|(_, _, r)| *r)
            .collect();
        assert!(
            coverage(&rects, screen) > 0.95,
            "covered {}",
            coverage(&rects, screen)
        );
    }

    #[test]
    fn the_desktop_our_own_window_and_overlays_do_not_hide_it() {
        assert!(!hides_desktop("Progman", 0, false));
        assert!(!hides_desktop("WorkerW", 0, false));
        assert!(!hides_desktop("Chrome_WidgetWin_1", 0, true));
        assert!(!hides_desktop("OverlayWindow", WS_EX_TRANSPARENT, false));
        assert!(hides_desktop("Notepad", 0, false));
    }
}
