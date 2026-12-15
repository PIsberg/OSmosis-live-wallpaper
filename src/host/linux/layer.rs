//! wlr-layer-shell through libgtk-layer-shell, loaded at run time.
//!
//! The `gtk-layer-shell` crate is built on gtk 0.18 and wry 0.58 on gtk 0.19, and the two cannot
//! share a window. The C library needs six functions, so it is opened with `dlopen` instead:
//! no build dependency, and a missing library is a clear message rather than a failed build.

use gtk::glib::translate::ToGlibPtr;
use std::ffi::{CStr, c_char, c_int, c_void};

type InitFn = unsafe extern "C" fn(*mut c_void);
type SetIntFn = unsafe extern "C" fn(*mut c_void, c_int);
type SetAnchorFn = unsafe extern "C" fn(*mut c_void, c_int, c_int);
type SetNamespaceFn = unsafe extern "C" fn(*mut c_void, *const c_char);
type IsSupportedFn = unsafe extern "C" fn() -> c_int;

// enum values from gtk-layer-shell.h
const LAYER_BACKGROUND: c_int = 0;
const EDGES: [c_int; 4] = [0, 1, 2, 3]; // left, right, top, bottom
const KEYBOARD_NONE: c_int = 0;

pub struct LayerShell {
    init: InitFn,
    set_layer: SetIntFn,
    set_anchor: SetAnchorFn,
    set_exclusive_zone: SetIntFn,
    set_keyboard_mode: Option<SetIntFn>,
    set_namespace: Option<SetNamespaceFn>,
    is_supported: Option<IsSupportedFn>,
}

pub const LIBRARY: &str = "libgtk-layer-shell.so.0";

impl LayerShell {
    /// `None` when the library is not installed.
    pub fn load() -> Option<Self> {
        // SAFETY: dlopen and dlsym with NUL-terminated names; each symbol is cast to the signature
        // gtk-layer-shell.h declares for it. The handle is never closed, so the pointers stay valid.
        unsafe {
            let h = libc::dlopen(
                c"libgtk-layer-shell.so.0".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            if h.is_null() {
                return None;
            }
            let sym = |name: &CStr| {
                let p = libc::dlsym(h, name.as_ptr());
                (!p.is_null()).then_some(p)
            };
            Some(LayerShell {
                init: std::mem::transmute::<*mut c_void, InitFn>(sym(
                    c"gtk_layer_init_for_window",
                )?),
                set_layer: std::mem::transmute::<*mut c_void, SetIntFn>(sym(
                    c"gtk_layer_set_layer",
                )?),
                set_anchor: std::mem::transmute::<*mut c_void, SetAnchorFn>(sym(
                    c"gtk_layer_set_anchor",
                )?),
                set_exclusive_zone: std::mem::transmute::<*mut c_void, SetIntFn>(sym(
                    c"gtk_layer_set_exclusive_zone",
                )?),
                set_keyboard_mode: sym(c"gtk_layer_set_keyboard_mode")
                    .map(|p| std::mem::transmute::<*mut c_void, SetIntFn>(p)),
                set_namespace: sym(c"gtk_layer_set_namespace")
                    .map(|p| std::mem::transmute::<*mut c_void, SetNamespaceFn>(p)),
                is_supported: sym(c"gtk_layer_is_supported")
                    .map(|p| std::mem::transmute::<*mut c_void, IsSupportedFn>(p)),
            })
        }
    }

    /// Whether the running compositor speaks wlr-layer-shell. Libraries older than 0.6 cannot
    /// tell; they are assumed to.
    pub fn supported(&self) -> bool {
        // SAFETY: takes no arguments; valid after gtk::init.
        self.is_supported.is_none_or(|f| unsafe { f() } != 0)
    }

    /// Makes `window` a full-screen surface on the background layer: below every window, no
    /// keyboard focus, not pushing panels aside. Must run before the window is realized.
    pub fn make_background(&self, window: &gtk::Window) {
        let w: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
        let w = w.cast::<c_void>();
        // SAFETY: `w` is a live, unrealized GtkWindow owned by `window`.
        unsafe {
            (self.init)(w);
            (self.set_layer)(w, LAYER_BACKGROUND);
            for e in EDGES {
                (self.set_anchor)(w, e, 1);
            }
            (self.set_exclusive_zone)(w, -1);
            if let Some(f) = self.set_keyboard_mode {
                f(w, KEYBOARD_NONE);
            }
            if let Some(f) = self.set_namespace {
                f(w, c"osmosis".as_ptr());
            }
        }
    }
}
