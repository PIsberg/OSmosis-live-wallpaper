//! Per-process details fetched on demand by the page: image path, description, icon.
//!
//! Served over HTTP (`/info/{pid}`, `/icon/{pid}`) rather than on the 1 Hz stream, because the
//! page only needs them for cells it shows and processes it hovers. Windows: full image path,
//! the file's version-info description, and its icon. Linux: the image path from `/proc`, and the
//! name and icon of the matching `.desktop` entry (`procinfo/linux.rs`). Elsewhere: nothing yet.

#[derive(Clone, Debug, serde::Serialize)]
pub struct Info {
    pub path: String,
    pub desc: String,
}

/// An icon as straight RGBA, `side` x `side` pixels, top row first.
pub struct Icon {
    pub side: u32,
    pub rgba: Vec<u8>,
}

#[cfg(windows)]
pub use win::{icon, info};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{icon, info};

#[cfg(not(any(windows, target_os = "linux")))]
pub fn info(_pid: u32) -> Option<Info> {
    None
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn icon(_path: &str) -> Option<Icon> {
    None
}

#[cfg(windows)]
mod win {
    use super::{Icon, Info};
    use crate::win32::*;

    pub fn image_path(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
            CloseHandle(h);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
        }
    }

    pub fn description(path: &str) -> Option<String> {
        let w = wide(path);
        unsafe {
            let mut handle = 0;
            let size = GetFileVersionInfoSizeW(w.as_ptr(), &mut handle);
            if size == 0 {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            if GetFileVersionInfoW(w.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
                return None;
            }
            let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut len = 0u32;
            // the first translation, then US English / Unicode as a fallback
            let mut langs = Vec::new();
            if VerQueryValueW(
                data.as_ptr().cast(),
                wide("\\VarFileInfo\\Translation").as_ptr(),
                &mut p,
                &mut len,
            ) != 0
                && len >= 4
            {
                let t = p as *const u16;
                langs.push(format!("{:04x}{:04x}", *t, *t.add(1)));
            }
            langs.push("040904b0".into());
            for lang in langs {
                let key = wide(&format!("\\StringFileInfo\\{lang}\\FileDescription"));
                if VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut p, &mut len) != 0
                    && len > 1
                {
                    let s = from_wide_ptr(p as *const u16)?.trim().to_string();
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
            None
        }
    }

    pub fn info(pid: u32) -> Option<Info> {
        let path = image_path(pid)?;
        let desc = description(&path).unwrap_or_default();
        Some(Info { path, desc })
    }

    /// The file's first large icon, read straight from its colour and mask bitmaps.
    pub fn icon(path: &str) -> Option<Icon> {
        let w = wide(path);
        unsafe {
            let mut hicon: HICON = std::ptr::null_mut();
            if ExtractIconExW(w.as_ptr(), 0, &mut hicon, std::ptr::null_mut(), 1) == 0
                || hicon.is_null()
            {
                return None;
            }
            let mut ii: ICONINFO = std::mem::zeroed();
            let got = GetIconInfo(hicon, &mut ii) != 0;
            DestroyIcon(hicon);
            if !got {
                return None;
            }
            let out = (|| {
                if ii.hbmColor.is_null() {
                    return None; // monochrome icon; rare for executables
                }
                let mut bm = BITMAP::default();
                GetObjectW(
                    ii.hbmColor,
                    std::mem::size_of::<BITMAP>() as i32,
                    (&mut bm as *mut BITMAP).cast(),
                );
                let side = bm.bmWidth;
                if side <= 0 || side > 256 || bm.bmHeight != side {
                    return None;
                }
                let read = |hbm: HBITMAP| -> Option<Vec<u8>> {
                    let mut bi = BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: side,
                        biHeight: -side, // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    };
                    let mut px = vec![0u8; (side * side * 4) as usize];
                    let dc = GetDC(std::ptr::null_mut());
                    let lines = GetDIBits(
                        dc,
                        hbm,
                        0,
                        side as u32,
                        px.as_mut_ptr().cast(),
                        &mut bi,
                        DIB_RGB_COLORS,
                    );
                    ReleaseDC(std::ptr::null_mut(), dc);
                    (lines == side).then_some(px)
                };
                let mut px = read(ii.hbmColor)?;
                if px.as_chunks::<4>().0.iter().all(|c| c[3] == 0) {
                    // no alpha channel: transparency comes from the AND mask (white = transparent)
                    let mask = read(ii.hbmMask)?;
                    for (c, m) in px
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(mask.as_chunks::<4>().0)
                    {
                        c[3] = if m[0] == 0 { 255 } else { 0 };
                    }
                }
                for c in px.as_chunks_mut::<4>().0 {
                    c.swap(0, 2); // BGRA -> RGBA
                }
                Some(Icon {
                    side: side as u32,
                    rgba: px,
                })
            })();
            DeleteObject(ii.hbmColor);
            DeleteObject(ii.hbmMask);
            out
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const NOTEPAD: &str = "C:\\Windows\\System32\\notepad.exe";

        #[test]
        fn own_image_path_is_this_test_binary() {
            let p = image_path(std::process::id()).expect("own image path");
            let exe = std::env::current_exe().unwrap();
            assert!(
                p.eq_ignore_ascii_case(&exe.to_string_lossy()),
                "{p} vs {}",
                exe.display()
            );
        }

        #[test]
        fn system_binaries_have_a_description_and_an_opaque_icon() {
            assert!(!description(NOTEPAD).unwrap_or_default().is_empty());
            let ic = icon(NOTEPAD).expect("notepad icon");
            assert_eq!(ic.rgba.len(), (ic.side * ic.side * 4) as usize);
            let opaque = ic
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|c| c[3] > 128)
                .count();
            let total = (ic.side * ic.side) as usize;
            assert!(
                opaque > total / 8 && opaque < total,
                "{opaque} of {total} pixels opaque"
            );
        }

        #[test]
        fn a_file_without_icons_gives_none() {
            assert!(icon(&std::env::current_exe().unwrap().to_string_lossy()).is_none());
        }
    }
}
