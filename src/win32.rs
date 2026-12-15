//! Hand-declared Win32 / NT FFI. Kept in one place, declared by hand rather than through a
//! bindings crate so the exact ABI is visible and the struct layouts are pinned by tests.
#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    dead_code
)]

use std::ffi::c_void;

pub type HWND = *mut c_void;
pub type BOOL = i32;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type LRESULT = isize;

#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Default)]
pub struct PERFORMANCE_INFORMATION {
    pub cb: u32,
    pub CommitTotal: usize,
    pub CommitLimit: usize,
    pub CommitPeak: usize,
    pub PhysicalTotal: usize,
    pub PhysicalAvailable: usize,
    pub SystemCache: usize,
    pub KernelTotal: usize,
    pub KernelPaged: usize,
    pub KernelNonpaged: usize,
    pub PageSize: usize,
    pub HandleCount: u32,
    pub ProcessCount: u32,
    pub ThreadCount: u32,
}

pub const GWL_STYLE: i32 = -16;
pub const GWL_EXSTYLE: i32 = -20;
pub const WS_CHILD: isize = 0x4000_0000;
pub const WS_POPUP: isize = 0x8000_0000u32 as i32 as isize;
pub const WS_CAPTION: isize = 0x00C0_0000;
pub const WS_THICKFRAME: isize = 0x0004_0000;
pub const WS_SYSMENU: isize = 0x0008_0000;
pub const WS_MINIMIZEBOX: isize = 0x0002_0000;
pub const WS_MAXIMIZEBOX: isize = 0x0001_0000;
pub const WS_VISIBLE: isize = 0x1000_0000;
pub const WS_EX_LAYERED: isize = 0x0008_0000;
pub const WS_EX_TRANSPARENT: isize = 0x0000_0020;
pub const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
pub const WS_EX_NOACTIVATE: isize = 0x0800_0000;
pub const WS_EX_APPWINDOW: isize = 0x0004_0000;
pub const WS_EX_NOREDIRECTIONBITMAP: isize = 0x0020_0000;
pub const LWA_ALPHA: u32 = 0x2;
pub const SWP_NOSIZE: u32 = 0x0001;
pub const SWP_NOMOVE: u32 = 0x0002;
pub const SWP_NOACTIVATE: u32 = 0x0010;
pub const SWP_FRAMECHANGED: u32 = 0x0020;
pub const SWP_SHOWWINDOW: u32 = 0x0040;
pub const SMTO_NORMAL: u32 = 0x0;
pub const GA_ROOT: u32 = 2;
pub const SW_SHOWNA: i32 = 8;
pub const VK_LBUTTON: i32 = 0x01;
pub const DWMWA_CLOAKED: u32 = 14;
pub const SPI_GETDESKWALLPAPER: u32 = 0x0073;
pub const SPI_SETDESKWALLPAPER: u32 = 0x0014;
pub const SM_XVIRTUALSCREEN: i32 = 76;
pub const SM_YVIRTUALSCREEN: i32 = 77;
pub const SM_CXSCREEN: i32 = 0;
pub const SM_CYSCREEN: i32 = 1;

#[link(name = "user32")]
unsafe extern "system" {
    pub fn FindWindowW(class: *const u16, title: *const u16) -> HWND;
    pub fn FindWindowExW(parent: HWND, after: HWND, class: *const u16, title: *const u16) -> HWND;
    pub fn SendMessageTimeoutW(
        hwnd: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> LRESULT;
    pub fn GetWindowLongPtrW(hwnd: HWND, idx: i32) -> isize;
    pub fn SetWindowLongPtrW(hwnd: HWND, idx: i32, v: isize) -> isize;
    pub fn SetParent(child: HWND, parent: HWND) -> HWND;
    pub fn GetParent(hwnd: HWND) -> HWND;
    pub fn SetWindowPos(
        hwnd: HWND,
        after: HWND,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> BOOL;
    pub fn SetLayeredWindowAttributes(hwnd: HWND, key: u32, alpha: u8, flags: u32) -> BOOL;
    pub fn GetClientRect(hwnd: HWND, rc: *mut RECT) -> BOOL;
    pub fn GetWindowRect(hwnd: HWND, rc: *mut RECT) -> BOOL;
    pub fn EnumWindows(cb: unsafe extern "system" fn(HWND, LPARAM) -> BOOL, l: LPARAM) -> BOOL;
    pub fn IsWindowVisible(hwnd: HWND) -> BOOL;
    pub fn IsIconic(hwnd: HWND) -> BOOL;
    pub fn GetClassNameW(hwnd: HWND, buf: *mut u16, max: i32) -> i32;
    pub fn GetWindowThreadProcessId(hwnd: HWND, pid: *mut u32) -> u32;
    pub fn GetCursorPos(p: *mut POINT) -> BOOL;
    pub fn GetAsyncKeyState(vk: i32) -> i16;
    pub fn WindowFromPoint(p: POINT) -> HWND;
    pub fn ScreenToClient(hwnd: HWND, p: *mut POINT) -> BOOL;
    pub fn GetAncestor(hwnd: HWND, flags: u32) -> HWND;
    pub fn GetSystemMetrics(i: i32) -> i32;
    pub fn ShowWindow(hwnd: HWND, cmd: i32) -> BOOL;
    pub fn OpenInputDesktop(flags: u32, inherit: BOOL, access: u32) -> *mut c_void;
    pub fn CloseDesktop(h: *mut c_void) -> BOOL;
    pub fn SystemParametersInfoW(action: u32, uparam: u32, pv: *mut c_void, winini: u32) -> BOOL;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    pub fn DwmGetWindowAttribute(hwnd: HWND, attr: u32, pv: *mut c_void, cb: u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn K32GetPerformanceInfo(p: *mut PERFORMANCE_INFORMATION, cb: u32) -> BOOL;
    pub fn SetConsoleCtrlHandler(
        h: Option<unsafe extern "system" fn(u32) -> BOOL>,
        add: BOOL,
    ) -> BOOL;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    pub fn NtQuerySystemInformation(class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

#[link(name = "iphlpapi")]
unsafe extern "system" {
    pub fn GetExtendedTcpTable(
        table: *mut c_void,
        size: *mut u32,
        order: BOOL,
        af: u32,
        class: u32,
        reserved: u32,
    ) -> u32;
}

/// NUL-terminated UTF-16 for Win32 string parameters.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

// ---- process image, version info, icons (procinfo.rs)

pub type HANDLE = *mut c_void;
pub type HICON = *mut c_void;
pub type HBITMAP = *mut c_void;
pub type HDC = *mut c_void;
pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
pub const DIB_RGB_COLORS: u32 = 0;

#[repr(C)]
pub struct ICONINFO {
    pub fIcon: BOOL,
    pub xHotspot: u32,
    pub yHotspot: u32,
    pub hbmMask: HBITMAP,
    pub hbmColor: HBITMAP,
}

#[repr(C)]
#[derive(Default)]
pub struct BITMAP {
    pub bmType: i32,
    pub bmWidth: i32,
    pub bmHeight: i32,
    pub bmWidthBytes: i32,
    pub bmPlanes: u16,
    pub bmBitsPixel: u16,
    pub bmBits: usize,
}

#[repr(C)]
#[derive(Default)]
pub struct BITMAPINFOHEADER {
    pub biSize: u32,
    pub biWidth: i32,
    pub biHeight: i32,
    pub biPlanes: u16,
    pub biBitCount: u16,
    pub biCompression: u32,
    pub biSizeImage: u32,
    pub biXPelsPerMeter: i32,
    pub biYPelsPerMeter: i32,
    pub biClrUsed: u32,
    pub biClrImportant: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn OpenProcess(access: u32, inherit: BOOL, pid: u32) -> HANDLE;
    pub fn CloseHandle(h: HANDLE) -> BOOL;
    pub fn QueryFullProcessImageNameW(h: HANDLE, flags: u32, buf: *mut u16, size: *mut u32)
    -> BOOL;
}

#[link(name = "shell32")]
unsafe extern "system" {
    pub fn ExtractIconExW(
        file: *const u16,
        index: i32,
        large: *mut HICON,
        small: *mut HICON,
        n: u32,
    ) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    pub fn DestroyIcon(h: HICON) -> BOOL;
    pub fn GetIconInfo(h: HICON, info: *mut ICONINFO) -> BOOL;
    pub fn GetDC(hwnd: HWND) -> HDC;
    pub fn ReleaseDC(hwnd: HWND, dc: HDC) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    pub fn GetObjectW(h: *mut c_void, n: i32, out: *mut c_void) -> i32;
    pub fn GetDIBits(
        dc: HDC,
        bm: HBITMAP,
        start: u32,
        lines: u32,
        bits: *mut c_void,
        info: *mut BITMAPINFOHEADER,
        usage: u32,
    ) -> i32;
    pub fn DeleteObject(h: *mut c_void) -> BOOL;
}

#[link(name = "version")]
unsafe extern "system" {
    pub fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
    pub fn GetFileVersionInfoW(file: *const u16, handle: u32, len: u32, data: *mut c_void) -> BOOL;
    pub fn VerQueryValueW(
        block: *const c_void,
        sub: *const u16,
        buf: *mut *mut c_void,
        len: *mut u32,
    ) -> BOOL;
}

// ---- DNS resolver cache (telemetry/windows/dns.rs)

/// Undocumented but stable since Windows 2000; what `ipconfig /displaydns` walks.
#[repr(C)]
pub struct DNS_CACHE_ENTRY {
    pub pNext: *mut DNS_CACHE_ENTRY,
    pub pszName: *const u16,
    pub wType: u16,
    pub wDataLength: u16,
    pub dwFlags: u32,
}

/// The fixed head of DNS_RECORDW; the data union starts at offset 32 on 64-bit.
#[repr(C)]
pub struct DNS_RECORD_HEAD {
    pub pNext: *mut DNS_RECORD_HEAD,
    pub pName: *const u16,
    pub wType: u16,
    pub wDataLength: u16,
    pub Flags: u32,
    pub dwTtl: u32,
    pub dwReserved: u32,
    pub Data: [u8; 16],
}

pub const DNS_TYPE_A: u16 = 1;
pub const DNS_TYPE_AAAA: u16 = 28;
/// Answer from the local cache only, never send a query.
pub const DNS_QUERY_NO_WIRE_QUERY: u32 = 0x10;
pub const DNS_FREE_FLAT: u32 = 0;
pub const DNS_FREE_RECORD_LIST: u32 = 1;

#[link(name = "dnsapi")]
unsafe extern "system" {
    pub fn DnsGetCacheDataTable(table: *mut *mut DNS_CACHE_ENTRY) -> BOOL;
    pub fn DnsQuery_W(
        name: *const u16,
        wtype: u16,
        options: u32,
        extra: *mut c_void,
        results: *mut *mut DNS_RECORD_HEAD,
        reserved: *mut c_void,
    ) -> i32;
    pub fn DnsFree(data: *mut c_void, kind: u32);
}

/// Reads a NUL-terminated UTF-16 string.
///
/// # Safety
/// `p` must be null or point to a NUL-terminated UTF-16 string.
pub unsafe fn from_wide_ptr(p: *const u16) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 && n < 4096 {
        n += 1;
    }
    Some(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(p, n)
    }))
}
