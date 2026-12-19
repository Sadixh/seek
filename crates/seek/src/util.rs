//! Small Win32 helpers: wide strings, paths, logging, timing.

use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, SHGetKnownFolderPath};

/// NUL-terminated UTF-16 copy of `s`.
pub fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Reads a NUL-terminated UTF-16 string.
///
/// # Safety
/// `p` must be null or point to a NUL-terminated UTF-16 string.
pub unsafe fn from_wide_ptr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    // SAFETY: the caller guarantees NUL termination.
    while unsafe { *p.add(n) } != 0 && n < 1 << 20 {
        n += 1;
    }
    // SAFETY: `n` elements were just read.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

/// UTF-16 buffer (possibly NUL-terminated) to String.
pub fn from_wide(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

/// Known folder path, e.g. `FOLDERID_LocalAppData`.
pub fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: valid GUID pointer and out pointer; the returned buffer is
    // freed with CoTaskMemFree.
    unsafe {
        let hr = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p);
        let s = if hr >= 0 { Some(PathBuf::from(from_wide_ptr(p))) } else { None };
        windows_sys::Win32::System::Com::CoTaskMemFree(p as *const c_void);
        s.filter(|p| !p.as_os_str().is_empty())
    }
}

/// The user's profile folder.
pub fn profile_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_Profile)
}

/// Directory of the running executable.
pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

/// True when a `seek.portable` marker sits next to the executable.
pub fn is_portable() -> bool {
    exe_dir().join("seek.portable").exists()
}

/// Per-user data directory: `%LOCALAPPDATA%\Seek`, or `.\data` next to the
/// executable in portable mode.
pub fn data_dir() -> PathBuf {
    if is_portable() {
        return exe_dir().join("data");
    }
    known_folder(&FOLDERID_LocalAppData).map(|p| p.join("Seek")).unwrap_or_else(|| exe_dir().join("data"))
}

static LOG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static TRACE: AtomicBool = AtomicBool::new(false);

/// Sets up the log file (rotated at 1 MiB). The log holds lifecycle events
/// and errors only: never queries, results or file names.
pub fn init_log(dir: &Path) {
    let p = dir.join("seek.log");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(&p, dir.join("seek.old.log"));
    }
    if let Ok(mut g) = LOG_PATH.lock() {
        *g = Some(p);
    }
    TRACE.store(std::env::var_os("SEEK_TRACE").is_some_and(|v| v == "1"), Ordering::Relaxed);
}

/// Appends a line to the log.
pub fn log(msg: &str) {
    let Ok(g) = LOG_PATH.lock() else { return };
    let Some(p) = g.as_ref() else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} UTC {msg}", seek_core::time::format_local(seek_core::time::now_unix(), 0));
    }
}

/// True when timing traces are enabled (`SEEK_TRACE=1`).
pub fn tracing() -> bool {
    TRACE.load(Ordering::Relaxed)
}

/// High-resolution timestamp in microseconds.
pub fn now_us() -> u64 {
    let (mut c, mut f) = (0i64, 0i64);
    // SAFETY: valid out pointers.
    unsafe {
        QueryPerformanceCounter(&mut c);
        QueryPerformanceFrequency(&mut f);
    }
    if f <= 0 {
        return 0;
    }
    ((c as i128 * 1_000_000) / f as i128) as u64
}

#[inline]
pub fn loword(v: usize) -> u16 {
    (v & 0xFFFF) as u16
}

/// MAKEINTRESOURCE: a resource id passed where a name pointer is expected.
#[inline]
pub fn res_id(id: u16) -> *const u16 {
    id as usize as *const u16
}

#[inline]
pub fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

/// Signed x/y from an LPARAM (GET_X_LPARAM / GET_Y_LPARAM).
#[inline]
pub fn lparam_xy(l: LPARAM) -> (i32, i32) {
    ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32)
}

/// An HWND that can cross threads (posting messages is thread-safe).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendHwnd(pub isize);

impl SendHwnd {
    pub fn new(h: HWND) -> Self {
        SendHwnd(h as isize)
    }
    pub fn get(self) -> HWND {
        self.0 as HWND
    }
    pub fn post(self, msg: u32, wp: WPARAM, lp: LPARAM) {
        // SAFETY: PostMessageW is thread-safe; a stale handle only fails.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(self.get(), msg, wp, lp);
        }
    }
}

/// Scales a value in device-independent pixels to physical pixels.
#[inline]
pub fn px(dip: f32, dpi: u32) -> i32 {
    (dip * dpi as f32 / 96.0).round() as i32
}

/// Formats an integer with thousands separators.
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            o.push(',');
        }
        o.push(c);
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_round_trip() {
        let v = w("Şəkil 📷");
        assert_eq!(*v.last().unwrap(), 0);
        assert_eq!(from_wide(&v), "Şəkil 📷");
        assert_eq!(group(1234567), "1,234,567");
        assert_eq!(group(12), "12");
        assert_eq!(lparam_xy(((-5i32 as u16 as isize) << 16) | 7), (7, -5));
    }
}
