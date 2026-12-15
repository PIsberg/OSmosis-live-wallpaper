//! Pinning a window behind the desktop icons.
//!
//! Two Explorer layouts exist:
//!
//! - **Raised desktop** (Windows 11 24H2 and later; measured on build 26300): `Progman` has
//!   `WS_EX_NOREDIRECTIONBITMAP` and directly contains `SHELLDLL_DefView` (the icons) and a
//!   `WorkerW` (the wallpaper). We become a layered child of Progman, z-ordered just below
//!   DefView and above that WorkerW.
//! - **Classic**: after message 0x052C, Explorer splits the desktop into a top-level window that
//!   holds DefView and a sibling `WorkerW` behind it. We become a child of that WorkerW.

use crate::host::DesktopPinner;
use crate::win32::*;
use std::ptr::null_mut;

#[derive(Clone, Copy, Debug)]
enum Layout {
    Raised {
        progman: HWND,
        defview: HWND,
        workerw: HWND,
    },
    Classic {
        workerw: HWND,
    },
}

#[derive(Default)]
pub struct WorkerWPinner {
    layout: Option<Layout>,
}

fn find_child(parent: HWND, class: &str) -> HWND {
    let c = wide(class);
    unsafe { FindWindowExW(parent, null_mut(), c.as_ptr(), std::ptr::null()) }
}

unsafe extern "system" fn find_defview_host(hwnd: HWND, out: LPARAM) -> BOOL {
    if !find_child(hwnd, "SHELLDLL_DefView").is_null() {
        unsafe { *(out as *mut HWND) = hwnd };
        return 0;
    }
    1
}

fn detect() -> Result<Layout, String> {
    let progman = unsafe { FindWindowW(wide("Progman").as_ptr(), std::ptr::null()) };
    if progman.is_null() {
        return Err("Progman not found: is Explorer running?".into());
    }
    let mut r = 0usize;
    unsafe {
        // Undocumented: asks Explorer to create the WorkerW that sits behind the icons.
        SendMessageTimeoutW(progman, 0x052C, 0xD, 0x1, SMTO_NORMAL, 1000, &mut r);
        SendMessageTimeoutW(progman, 0x052C, 0, 0, SMTO_NORMAL, 1000, &mut r);
    }
    let ex = unsafe { GetWindowLongPtrW(progman, GWL_EXSTYLE) };
    let defview = find_child(progman, "SHELLDLL_DefView");
    if ex & WS_EX_NOREDIRECTIONBITMAP != 0 && !defview.is_null() {
        return Ok(Layout::Raised {
            progman,
            defview,
            workerw: find_child(progman, "WorkerW"),
        });
    }
    let mut host: HWND = null_mut();
    unsafe { EnumWindows(find_defview_host, &mut host as *mut HWND as LPARAM) };
    if host.is_null() {
        return Err("no window hosts SHELLDLL_DefView".into());
    }
    let workerw =
        unsafe { FindWindowExW(null_mut(), host, wide("WorkerW").as_ptr(), std::ptr::null()) };
    if workerw.is_null() {
        return Err("Explorer did not create a WorkerW behind the icons".into());
    }
    Ok(Layout::Classic { workerw })
}

impl DesktopPinner for WorkerWPinner {
    fn pin(&mut self, native: isize) -> Result<String, String> {
        let hwnd = native as HWND;
        let layout = detect()?;
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let style = (style
                & !(WS_POPUP
                    | WS_CAPTION
                    | WS_THICKFRAME
                    | WS_SYSMENU
                    | WS_MINIMIZEBOX
                    | WS_MAXIMIZEBOX))
                | WS_CHILD;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED;
            let mut rc = RECT::default();
            match layout {
                Layout::Raised {
                    progman,
                    defview,
                    workerw,
                } => {
                    // Children of a NOREDIRECTIONBITMAP parent are composited by DWM only if layered.
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) | WS_EX_LAYERED;
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
                    SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                    if SetParent(hwnd, progman).is_null() {
                        return Err("SetParent(Progman) failed".into());
                    }
                    GetClientRect(progman, &mut rc);
                    SetWindowPos(
                        hwnd,
                        defview,
                        0,
                        0,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        flags,
                    );
                    if !workerw.is_null() {
                        SetWindowPos(
                            workerw,
                            hwnd,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
                Layout::Classic { workerw } => {
                    if SetParent(hwnd, workerw).is_null() {
                        return Err("SetParent(WorkerW) failed".into());
                    }
                    GetClientRect(workerw, &mut rc);
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        0,
                        0,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        flags,
                    );
                }
            }
            self.layout = Some(layout);
            let kind = match layout {
                Layout::Raised { .. } => {
                    "raised desktop (child of Progman, below SHELLDLL_DefView)"
                }
                Layout::Classic { .. } => "classic (child of WorkerW)",
            };
            Ok(format!(
                "{kind}, {}x{}",
                rc.right - rc.left,
                rc.bottom - rc.top
            ))
        }
    }

    fn unpin(&mut self, _native: isize) {
        // Raised desktop: the wallpaper WorkerW is still there underneath, nothing to restore.
        // Classic: the WorkerW keeps our last frame until the wallpaper is re-applied (session
        // only, fWinIni = 0, so nothing is written to the registry).
        if let Some(Layout::Classic { .. }) = self.layout {
            let mut buf = [0u16; 520];
            unsafe {
                if SystemParametersInfoW(
                    SPI_GETDESKWALLPAPER,
                    buf.len() as u32,
                    buf.as_mut_ptr().cast(),
                    0,
                ) != 0
                    && buf[0] != 0
                {
                    SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, buf.as_mut_ptr().cast(), 0);
                }
            }
        }
    }
}
