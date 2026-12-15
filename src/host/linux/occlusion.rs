//! "Is anyone looking at the desktop?" on X11, from the window manager's
//! `_NET_CLIENT_LIST_STACKING`: every managed window that is mapped, not minimized
//! (`_NET_WM_STATE_HIDDEN`), not ours and not itself a desktop window counts, docks and panels
//! included (a maximized window leaves exactly the panel's strip uncovered, as on Windows).
//! Covering more than 95% of the screen counts as occluded. Wayland has no window list a client
//! may read, so there the host always reports visible.

use crate::host::{OcclusionDetector, coverage};
use crate::server::Visibility;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, MapState, Window};
use x11rb::rust_connection::RustConnection;

/// Whether one managed window hides the desktop behind it.
pub fn hides_desktop(types: &[&str], states: &[&str], viewable: bool, own: bool) -> bool {
    viewable
        && !own
        && !types.contains(&"_NET_WM_WINDOW_TYPE_DESKTOP")
        && !states.contains(&"_NET_WM_STATE_HIDDEN")
}

pub struct X11Coverage {
    conn: RustConnection,
    root: Window,
    own_pid: u32,
    atoms: Atoms,
}

struct Atoms {
    stacking: Atom,
    wm_type: Atom,
    wm_state: Atom,
    wm_pid: Atom,
}

impl X11Coverage {
    /// `None` when there is no X server to ask (a Wayland session).
    pub fn connect() -> Option<Self> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let atom = |name: &str| -> Option<Atom> {
            Some(
                conn.intern_atom(false, name.as_bytes())
                    .ok()?
                    .reply()
                    .ok()?
                    .atom,
            )
        };
        let atoms = Atoms {
            stacking: atom("_NET_CLIENT_LIST_STACKING")?,
            wm_type: atom("_NET_WM_WINDOW_TYPE")?,
            wm_state: atom("_NET_WM_STATE")?,
            wm_pid: atom("_NET_WM_PID")?,
        };
        Some(X11Coverage {
            conn,
            root,
            own_pid: std::process::id(),
            atoms,
        })
    }

    fn atoms_of(&self, w: Window, prop: Atom) -> Vec<String> {
        let Some(r) = self
            .conn
            .get_property(false, w, prop, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return Vec::new();
        };
        r.value32()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let n = self.conn.get_atom_name(a).ok()?.reply().ok()?;
                String::from_utf8(n.name).ok()
            })
            .collect()
    }

    fn rect(&self, w: Window) -> Option<(i32, i32, i32, i32)> {
        let g = self.conn.get_geometry(w).ok()?.reply().ok()?;
        let t = self
            .conn
            .translate_coordinates(w, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let (x, y) = (t.dst_x as i32, t.dst_y as i32);
        Some((x, y, x + g.width as i32, y + g.height as i32))
    }
}

impl OcclusionDetector for X11Coverage {
    fn visibility(&mut self) -> Visibility {
        let Some(list) = self
            .conn
            .get_property(
                false,
                self.root,
                self.atoms.stacking,
                AtomEnum::WINDOW,
                0,
                4096,
            )
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return Visibility::Visible;
        };
        let mut rects = Vec::new();
        for w in list.value32().into_iter().flatten() {
            let viewable = self
                .conn
                .get_window_attributes(w)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some_and(|a| a.map_state == MapState::VIEWABLE);
            let own = self
                .conn
                .get_property(false, w, self.atoms.wm_pid, AtomEnum::CARDINAL, 0, 1)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|r| r.value32().and_then(|mut v| v.next()))
                == Some(self.own_pid);
            let types = self.atoms_of(w, self.atoms.wm_type);
            let states = self.atoms_of(w, self.atoms.wm_state);
            let types: Vec<&str> = types.iter().map(String::as_str).collect();
            let states: Vec<&str> = states.iter().map(String::as_str).collect();
            if hides_desktop(&types, &states, viewable, own)
                && let Some(r) = self.rect(w)
            {
                rects.push(r);
            }
        }
        let Some(screen) = self.rect(self.root) else {
            return Visibility::Visible;
        };
        if coverage(&rects, screen) > 0.95 {
            Visibility::Occluded
        } else {
            Visibility::Visible
        }
    }
}

#[cfg(test)]
mod tests {
    use super::hides_desktop;

    const NORMAL: &[&str] = &["_NET_WM_WINDOW_TYPE_NORMAL"];

    #[test]
    fn ordinary_windows_and_panels_hide_the_desktop() {
        assert!(hides_desktop(NORMAL, &[], true, false));
        assert!(hides_desktop(
            &[],
            &["_NET_WM_STATE_MAXIMIZED_VERT"],
            true,
            false
        ));
        assert!(hides_desktop(
            &["_NET_WM_WINDOW_TYPE_DOCK"],
            &[],
            true,
            false
        ));
    }

    #[test]
    fn minimized_unmapped_own_and_desktop_windows_do_not() {
        assert!(!hides_desktop(
            NORMAL,
            &["_NET_WM_STATE_HIDDEN"],
            true,
            false
        ));
        assert!(!hides_desktop(NORMAL, &[], false, false));
        assert!(!hides_desktop(NORMAL, &[], true, true));
        assert!(!hides_desktop(
            &["_NET_WM_WINDOW_TYPE_DESKTOP"],
            &[],
            true,
            false
        ));
    }
}
