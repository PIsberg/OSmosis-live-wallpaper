//! Linux process details: the image path from `/proc/<pid>/exe`, plus the name and icon of the
//! application's `.desktop` entry (freedesktop Desktop Entry spec), found by matching the
//! executable's file name against the entry's `Exec`, `TryExec` and `StartupWMClass`.
//!
//! Icons come from the `hicolor` theme or `/usr/share/pixmaps` as PNG. SVG-only icons give none:
//! a rasterizer is a large dependency for a 48-pixel badge.

use super::{Icon, Info};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    pub icon: String,
    /// Lower-case executable names and window classes this entry answers to.
    pub keys: Vec<String>,
}

/// The `[Desktop Entry]` group of a .desktop file, or `None` for hidden and non-application
/// entries. Localized keys (`Name[de]`) and other groups (`[Desktop Action ...]`) are ignored.
pub fn parse_desktop(text: &str) -> Option<Entry> {
    let mut main = false;
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        if main
            && !line.starts_with('#')
            && let Some((k, v)) = line.split_once('=')
        {
            kv.entry(k.trim()).or_insert(v.trim());
        }
    }
    if kv.get("Type") != Some(&"Application") || kv.get("Hidden") == Some(&"true") {
        return None;
    }
    let mut keys = Vec::new();
    keys.extend(kv.get("Exec").and_then(|e| program(e)));
    keys.extend(kv.get("TryExec").map(|t| file_name(Path::new(t))));
    keys.extend(kv.get("StartupWMClass").map(|c| c.to_lowercase()));
    keys.retain(|k| !k.is_empty());
    keys.dedup();
    Some(Entry {
        name: kv.get("Name")?.to_string(),
        icon: kv.get("Icon").unwrap_or(&"").to_string(),
        keys,
    })
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// The program an `Exec` line starts: the first argument after an optional `env VAR=value ...`,
/// honouring the spec's double quotes and backslash escapes.
fn program(exec: &str) -> Option<String> {
    let mut args = Vec::new();
    let (mut cur, mut quoted, mut escaped, mut any) = (String::new(), false, false, false);
    for ch in exec.chars() {
        match ch {
            _ if escaped => {
                cur.push(ch);
                escaped = false;
            }
            '\\' if quoted => escaped = true,
            '"' => {
                quoted = !quoted;
                any = true;
            }
            ' ' | '\t' if !quoted => {
                if any || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            _ => cur.push(ch),
        }
    }
    if any || !cur.is_empty() {
        args.push(cur);
    }
    let mut it = args.into_iter();
    let mut first = it.next()?;
    if file_name(Path::new(&first)) == "env" {
        first = it.find(|a| !a.contains('=') && !a.starts_with('-'))?;
    }
    Some(file_name(Path::new(&first)))
}

fn desktop_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.extension().is_some_and(|x| x == "desktop") {
            out.push(p);
        } else if depth > 0 && p.is_dir() {
            desktop_files(&p, depth - 1, out);
        }
    }
}

/// Every application entry under `dirs` (each an `applications` directory), keyed by executable
/// name. Earlier directories win, as the spec orders user entries before system ones.
pub struct Apps {
    by_key: HashMap<String, Entry>,
}

impl Apps {
    pub fn index(dirs: &[PathBuf]) -> Apps {
        let mut by_key = HashMap::new();
        for d in dirs {
            let mut files = Vec::new();
            desktop_files(d, 2, &mut files);
            for f in files {
                let Some(e) = std::fs::read_to_string(&f)
                    .ok()
                    .and_then(|t| parse_desktop(&t))
                else {
                    continue;
                };
                for k in &e.keys {
                    by_key.entry(k.clone()).or_insert_with(|| e.clone());
                }
            }
        }
        Apps { by_key }
    }

    /// The entry for an executable path as `/proc/<pid>/exe` gives it. A binary replaced by an
    /// upgrade reads as "path (deleted)".
    pub fn lookup(&self, exe: &Path) -> Option<&Entry> {
        let s = exe.to_string_lossy();
        let s = s.strip_suffix(" (deleted)").unwrap_or(&s);
        self.by_key.get(&file_name(Path::new(s)))
    }
}

/// Loads `name` from the icon theme under `bases` (each an `icons` directory) or a pixmaps
/// directory, as square RGBA.
pub fn load_icon(name: &str, bases: &[PathBuf]) -> Option<Icon> {
    if name.is_empty() {
        return None;
    }
    if Path::new(name).is_absolute() {
        return decode(Path::new(name));
    }
    const SIZES: [&str; 7] = [
        "48x48", "64x64", "32x32", "96x96", "128x128", "256x256", "24x24",
    ];
    let file = format!("{name}.png");
    for b in bases {
        for s in SIZES {
            if let Some(i) = decode(&b.join("hicolor").join(s).join("apps").join(&file)) {
                return Some(i);
            }
        }
        if let Some(i) = decode(&b.join(&file)) {
            return Some(i);
        }
    }
    None
}

/// A square PNG of at most 256 pixels as straight RGBA.
fn decode(path: &Path) -> Option<Icon> {
    let f = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(f));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0u8; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let side = info.width;
    if side != info.height || side == 0 || side > 256 {
        return None;
    }
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    (rgba.len() == (side * side * 4) as usize).then_some(Icon { side, rgba })
}

fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let sys = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.into_iter()
        .chain(sys.split(':').map(PathBuf::from))
        .chain([
            PathBuf::from("/var/lib/flatpak/exports/share"),
            PathBuf::from("/var/lib/snapd/desktop"),
        ])
        .collect()
}

/// The application index, rebuilt at most every five minutes so new installs show up.
fn apps() -> Arc<Apps> {
    static CACHE: Mutex<Option<(Instant, Arc<Apps>)>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap();
    if let Some((at, a)) = c.as_ref()
        && at.elapsed() < Duration::from_secs(300)
    {
        return a.clone();
    }
    let dirs: Vec<PathBuf> = data_dirs().iter().map(|d| d.join("applications")).collect();
    let a = Arc::new(Apps::index(&dirs));
    *c = Some((Instant::now(), a.clone()));
    a
}

fn icon_bases() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = data_dirs().iter().map(|d| d.join("icons")).collect();
    v.push(PathBuf::from("/usr/share/pixmaps"));
    v
}

pub fn info(pid: u32) -> Option<Info> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let desc = apps()
        .lookup(&path)
        .map(|e| e.name.clone())
        .unwrap_or_default();
    Some(Info {
        path: path.to_string_lossy().into_owned(),
        desc,
    })
}

pub fn icon(path: &str) -> Option<Icon> {
    let name = apps().lookup(Path::new(path))?.icon.clone();
    load_icon(&name, &icon_bases())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system temp dir, removed on drop.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("osmosis-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn put(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            p
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const FIREFOX: &str = "[Desktop Entry]\nVersion=1.0\nName=Firefox Web Browser\nName[de]=Firefox-Webbrowser\n\
        Comment=Browse the World Wide Web\nExec=env MOZ_ENABLE_WAYLAND=1 firefox %u\nIcon=firefox\n\
        Terminal=false\nType=Application\nStartupWMClass=firefox\n\n\
        [Desktop Action new-window]\nName=Open a New Window\nExec=firefox -new-window\n";

    #[test]
    fn desktop_entries_take_the_main_group_and_the_real_program() {
        let e = parse_desktop(FIREFOX).unwrap();
        assert_eq!(e.name, "Firefox Web Browser");
        assert_eq!(e.icon, "firefox");
        assert!(e.keys.contains(&"firefox".to_string()), "{:?}", e.keys);
        assert!(!e.keys.contains(&"env".to_string()), "{:?}", e.keys);

        let quoted = parse_desktop(
            "[Desktop Entry]\nType=Application\nName=Code\nIcon=/opt/code/code.png\n\
             Exec=\"/opt/My Apps/code\" --unity-launch %F\nTryExec=/opt/My Apps/code-bin\n",
        )
        .unwrap();
        assert!(
            quoted.keys.contains(&"code".to_string()),
            "{:?}",
            quoted.keys
        );
        assert!(
            quoted.keys.contains(&"code-bin".to_string()),
            "{:?}",
            quoted.keys
        );

        assert!(
            parse_desktop("[Desktop Entry]\nType=Application\nName=X\nExec=x\nHidden=true\n")
                .is_none()
        );
        assert!(
            parse_desktop("[Desktop Entry]\nType=Link\nName=X\nURL=https://example.com\n")
                .is_none()
        );
    }

    #[test]
    fn user_entries_win_and_window_classes_match_too() {
        let t = Tmp::new("apps");
        t.put(
            "user/applications/firefox.desktop",
            b"[Desktop Entry]\nType=Application\nName=My Firefox\nExec=firefox\nIcon=ff\n",
        );
        t.put("sys/applications/firefox.desktop", FIREFOX.as_bytes());
        t.put(
            "sys/applications/vendor/chrome.desktop",
            b"[Desktop Entry]\nType=Application\nName=Google Chrome\nExec=/usr/bin/google-chrome-stable %U\nStartupWMClass=chrome\nIcon=google-chrome\n",
        );
        let apps = Apps::index(&[t.0.join("user/applications"), t.0.join("sys/applications")]);
        assert_eq!(
            apps.lookup(Path::new("/usr/lib/firefox/firefox"))
                .unwrap()
                .name,
            "My Firefox"
        );
        assert_eq!(
            apps.lookup(Path::new("/opt/google/chrome/chrome"))
                .unwrap()
                .name,
            "Google Chrome"
        );
        assert!(apps.lookup(Path::new("/usr/bin/bash")).is_none());
    }

    fn png(w: u32, h: u32, color: png::ColorType, px: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(px).unwrap();
        out
    }

    #[test]
    fn theme_icons_load_as_square_rgba() {
        let t = Tmp::new("icons");
        let red: Vec<u8> = [255u8, 0, 0, 200].repeat(48 * 48);
        t.put(
            "icons/hicolor/48x48/apps/osm-red.png",
            &png(48, 48, png::ColorType::Rgba, &red),
        );
        let blue: Vec<u8> = [0u8, 0, 255].repeat(32 * 32);
        t.put(
            "pixmaps/osm-blue.png",
            &png(32, 32, png::ColorType::Rgb, &blue),
        );
        t.put(
            "pixmaps/osm-wide.png",
            &png(4, 2, png::ColorType::Rgb, &[0u8; 24]),
        );
        let bases = [t.0.join("icons"), t.0.join("pixmaps")];

        let r = load_icon("osm-red", &bases).unwrap();
        assert_eq!(r.side, 48);
        assert_eq!(&r.rgba[..4], &[255, 0, 0, 200]);
        let b = load_icon("osm-blue", &bases).unwrap();
        assert_eq!((b.side, b.rgba.len()), (32, 32 * 32 * 4));
        assert_eq!(&b.rgba[..4], &[0, 0, 255, 255], "RGB becomes opaque RGBA");
        let abs = t.0.join("icons/hicolor/48x48/apps/osm-red.png");
        assert_eq!(load_icon(abs.to_str().unwrap(), &[]).unwrap().side, 48);
        assert!(load_icon("osm-wide", &bases).is_none(), "not square");
        assert!(load_icon("osm-missing", &bases).is_none());
    }

    #[test]
    fn own_image_path_is_this_test_binary() {
        let i = info(std::process::id()).unwrap();
        assert_eq!(Path::new(&i.path), std::env::current_exe().unwrap());
    }
}
