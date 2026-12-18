//! File-system change notifications (Windows).
//!
//! One thread waits on an I/O completion port for `ReadDirectoryChangesExW`
//! completions on every indexed root (falling back to
//! `ReadDirectoryChangesW` on systems without the extended API). It uses no
//! CPU while nothing changes.

use crate::index::Meta;
use crate::scan::{decode_name, long_wide, meta_from};
use std::ffi::c_void;
use std::io;
use std::sync::Arc;
use std::thread::JoinHandle;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows_sys::Win32::System::IO::{CancelIoEx, CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED, PostQueuedCompletionStatus};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::BOOL;

const STOP_KEY: usize = usize::MAX;
const BUF_BYTES: usize = 64 * 1024;
const FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;

/// Kind of a raw change record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Added,
    Removed,
    Modified,
    RenamedOld,
    RenamedNew,
}

/// One change relative to a root.
#[derive(Clone, Debug)]
pub struct RawChange {
    pub root: usize,
    pub action: Action,
    /// Path relative to the root.
    pub rel: String,
    /// Metadata when the extended API supplied it.
    pub meta: Option<Meta>,
}

/// Messages from the watcher thread.
#[derive(Debug)]
pub enum WatchMsg {
    Changes(Vec<RawChange>),
    /// The kernel buffer overflowed; the root must be rescanned.
    Overflow(usize),
    /// The root could not be watched (deleted, disconnected, …).
    Lost(usize),
}

type RdcwEx = unsafe extern "system" fn(HANDLE, *mut c_void, u32, BOOL, u32, *mut u32, *mut OVERLAPPED, *const c_void, i32) -> BOOL;

fn rdcw_ex() -> Option<RdcwEx> {
    let k = crate::scan::wide("kernel32.dll");
    // SAFETY: kernel32 is always loaded; the name strings are NUL-terminated.
    unsafe {
        let m = GetModuleHandleW(k.as_ptr());
        if m.is_null() {
            return None;
        }
        let p = GetProcAddress(m, c"ReadDirectoryChangesExW".as_ptr() as *const u8)?;
        // SAFETY: the export has exactly this documented signature.
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, RdcwEx>(p))
    }
}

struct Root {
    handle: HANDLE,
    ov: OVERLAPPED,
    buf: Vec<u64>,
    pending: bool,
    alive: bool,
}

struct Port(HANDLE);
// SAFETY: an I/O completion port handle may be used from any thread.
unsafe impl Send for Port {}
// SAFETY: see above.
unsafe impl Sync for Port {}

/// A running watcher.
pub struct Watcher {
    port: Arc<Port>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Watcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Watcher")
    }
}

fn issue(r: &mut Root, ex: Option<RdcwEx>) -> bool {
    r.ov = OVERLAPPED::default();
    // SAFETY: the buffer and OVERLAPPED live in a boxed `Root` that is not
    // moved or freed until the operation completes (see `Drop`/thread exit).
    let ok = unsafe {
        match ex {
            Some(f) => f(
                r.handle,
                r.buf.as_mut_ptr() as *mut c_void,
                BUF_BYTES as u32,
                1,
                FILTER,
                std::ptr::null_mut(),
                &mut r.ov,
                std::ptr::null(),
                2, // ReadDirectoryNotifyExtendedInformation
            ),
            None => ReadDirectoryChangesW(r.handle, r.buf.as_mut_ptr() as *mut c_void, BUF_BYTES as u32, 1, FILTER, std::ptr::null_mut(), &mut r.ov, None),
        }
    };
    r.pending = ok != 0;
    r.pending
}

fn rd32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn rd64(b: &[u8], at: usize) -> i64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    i64::from_le_bytes(a)
}

fn parse(root: usize, b: &[u8], extended: bool, out: &mut Vec<RawChange>) {
    let mut off = 0usize;
    let (name_len_at, name_at) = if extended { (80, 84) } else { (8, 12) };
    loop {
        if off + name_at > b.len() {
            break;
        }
        let next = rd32(b, off) as usize;
        let action = match rd32(b, off + 4) {
            1 => Action::Added,
            2 => Action::Removed,
            3 => Action::Modified,
            4 => Action::RenamedOld,
            5 => Action::RenamedNew,
            _ => {
                if next == 0 {
                    break;
                }
                off += next;
                continue;
            }
        };
        let nl = rd32(b, off + name_len_at) as usize;
        let ns = off + name_at;
        if ns + nl > b.len() {
            break;
        }
        let (rel, _) = decode_name(&b[ns..ns + nl]);
        let meta =
            (extended && action != Action::Removed && action != Action::RenamedOld).then(|| meta_from(rd32(b, off + 56), rd64(b, off + 48), rd64(b, off + 16)));
        out.push(RawChange { root, action, rel, meta });
        if next == 0 {
            break;
        }
        off += next;
    }
}

impl Watcher {
    /// Starts watching `roots`. `sink` receives batches on the watcher thread.
    pub fn start(roots: Vec<String>, mut sink: impl FnMut(WatchMsg) + Send + 'static) -> io::Result<Watcher> {
        // SAFETY: creating a fresh completion port.
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            return Err(io::Error::last_os_error());
        }
        let port = Arc::new(Port(port));
        let p2 = port.clone();
        let thread = std::thread::Builder::new().name("seek-watch".into()).stack_size(256 * 1024).spawn(move || run(p2, roots, &mut sink))?;
        Ok(Watcher { port, thread: Some(thread) })
    }

    /// Stops the watcher and waits for its thread.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(t) = self.thread.take() {
            // SAFETY: posting a completion packet to our own port.
            unsafe { PostQueuedCompletionStatus(self.port.0, 0, STOP_KEY, std::ptr::null()) };
            let _ = t.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shutdown();
        // SAFETY: the thread has exited; nothing else uses the port.
        unsafe { CloseHandle(self.port.0) };
    }
}

fn run(port: Arc<Port>, roots: Vec<String>, sink: &mut dyn FnMut(WatchMsg)) {
    let ex = rdcw_ex();
    let mut rs: Vec<Box<Root>> = Vec::new();
    for (i, path) in roots.iter().enumerate() {
        let w = long_wide(path);
        // SAFETY: NUL-terminated path; overlapped directory handle for RDCW.
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        let mut r = Box::new(Root { handle: h, ov: OVERLAPPED::default(), buf: vec![0u64; BUF_BYTES / 8], pending: false, alive: false });
        if h != INVALID_HANDLE_VALUE {
            // SAFETY: associating our handle with our port; key = root index.
            let ok = unsafe { CreateIoCompletionPort(h, port.0, i, 0) };
            r.alive = !ok.is_null() && issue(&mut r, ex);
        }
        if !r.alive {
            sink(WatchMsg::Lost(i));
        }
        rs.push(r);
    }
    let mut batch = Vec::new();
    loop {
        let mut bytes = 0u32;
        let mut key = 0usize;
        let mut ov: *mut OVERLAPPED = std::ptr::null_mut();
        // SAFETY: valid port and out pointers; waits without a timeout.
        let ok = unsafe { GetQueuedCompletionStatus(port.0, &mut bytes, &mut key, &mut ov, u32::MAX) };
        if key == STOP_KEY {
            break;
        }
        let Some(r) = rs.get_mut(key) else { continue };
        r.pending = false;
        if ok == 0 {
            // The directory went away or the volume was disconnected.
            r.alive = false;
            sink(WatchMsg::Lost(key));
            continue;
        }
        if bytes == 0 {
            sink(WatchMsg::Overflow(key));
        } else {
            // SAFETY: viewing the completed u64 buffer as bytes.
            let b = unsafe { std::slice::from_raw_parts(r.buf.as_ptr() as *const u8, (bytes as usize).min(BUF_BYTES)) };
            batch.clear();
            parse(key, b, ex.is_some(), &mut batch);
            if !batch.is_empty() {
                sink(WatchMsg::Changes(std::mem::take(&mut batch)));
            }
        }
        if !issue(r, ex) {
            r.alive = false;
            sink(WatchMsg::Lost(key));
        }
    }
    // Cancel outstanding reads and wait for their completions before the
    // buffers are freed.
    for r in rs.iter_mut() {
        if r.pending {
            // SAFETY: cancelling I/O on our own handle.
            unsafe { CancelIoEx(r.handle, std::ptr::null()) };
        }
    }
    let mut remaining = rs.iter().filter(|r| r.pending).count();
    while remaining > 0 {
        let mut bytes = 0u32;
        let mut key = 0usize;
        let mut ov: *mut OVERLAPPED = std::ptr::null_mut();
        // SAFETY: as above, with a timeout so shutdown cannot hang.
        let ok = unsafe { GetQueuedCompletionStatus(port.0, &mut bytes, &mut key, &mut ov, 2000) };
        if ok == 0 && ov.is_null() {
            break; // timed out
        }
        if key != STOP_KEY {
            remaining -= 1;
        }
    }
    for r in rs {
        if r.handle != INVALID_HANDLE_VALUE {
            // SAFETY: closing our own handle.
            unsafe { CloseHandle(r.handle) };
        }
        if remaining > 0 {
            // A read did not report cancellation in time: leak its buffer
            // rather than free memory the kernel may still write to.
            std::mem::forget(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn reports_create_rename_delete() {
        let d = std::env::temp_dir().join(format!("seek-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (tx, rx) = mpsc::channel();
        let w = Watcher::start(vec![d.to_string_lossy().to_string()], move |m| {
            let _ = tx.send(m);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(d.join("a.txt"), "hello").unwrap();
        std::fs::rename(d.join("a.txt"), d.join("b.txt")).unwrap();
        std::fs::remove_file(d.join("b.txt")).unwrap();
        let mut seen = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(WatchMsg::Changes(c)) = rx.recv_timeout(Duration::from_millis(200)) {
                seen.extend(c.into_iter().map(|c| (c.action, c.rel)));
            }
            if seen.iter().any(|(a, r)| *a == Action::Removed && r == "b.txt") {
                break;
            }
        }
        w.stop();
        assert!(seen.contains(&(Action::Added, "a.txt".to_string())), "{seen:?}");
        assert!(seen.contains(&(Action::RenamedOld, "a.txt".to_string())), "{seen:?}");
        assert!(seen.contains(&(Action::RenamedNew, "b.txt".to_string())), "{seen:?}");
        assert!(seen.contains(&(Action::Removed, "b.txt".to_string())), "{seen:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
