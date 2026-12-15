//! Pointer forwarding for wallpaper mode by polling, not a low-level mouse hook: a slow
//! WH_MOUSE_LL hook is silently removed by Windows, adds input lag, and looks like a keylogger to
//! antivirus. Only reports while the pointer is over the desktop (Progman / WorkerW tree).

use crate::host::{PointerSample, PointerSource};
use crate::win32::*;

pub struct DesktopPointer {
    target: HWND,
    last: Option<PointerSample>,
}

impl DesktopPointer {
    pub fn new(target: HWND) -> Self {
        DesktopPointer { target, last: None }
    }
}

impl PointerSource for DesktopPointer {
    fn poll(&mut self) -> Option<PointerSample> {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt) == 0 {
                return None;
            }
            let down = (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0;
            let root = GetAncestor(WindowFromPoint(pt), GA_ROOT);
            let class = class_name(root);
            let sample = if class == "Progman" || class == "WorkerW" {
                ScreenToClient(self.target, &mut pt);
                PointerSample {
                    x: pt.x,
                    y: pt.y,
                    down,
                }
            } else {
                PointerSample {
                    x: -1,
                    y: -1,
                    down: false,
                }
            };
            if self.last == Some(sample) {
                return None;
            }
            self.last = Some(sample);
            Some(sample)
        }
    }
}
