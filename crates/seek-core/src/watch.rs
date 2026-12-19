//! File-system change notifications (Windows).
//!
//! One thread waits on an I/O completion port for `ReadDirectoryChangesExW`
//! completions on every indexed root. A root falls back to
//! `ReadDirectoryChangesW` when the extended API is missing (older Windows)
//! or refused: Microsoft documents it for NTFS only, so FAT, exFAT and many
//! network shares need the classic call. It uses no CPU while nothing
//! changes.
//!
//! # Safe removal
//!
//! An open handle on a drive's root blocks the Windows eject flow ("This
//! device is currently in use"). Every watched root's handle is therefore
//! registered for device notifications. When Windows asks to remove the
//! device (`QUERYREMOVE`, or `REMOVEPENDING` for a surprise removal) the
//! handle is closed at once, before the notification returns, and the
//! watcher reports [`WatchMsg::Released`]. If the removal is cancelled
//! (`QUERYREMOVEFAILED`), or nothing more is heard within [`RECLAIM_MS`],
//! the root is reopened and reported as [`WatchMsg::Restored`]. When the
//! device is gone the root is reported as [`WatchMsg::Lost`], like any other
//! missing folder, and the existing re-check on arrival brings it back.
//! While a device is being removed its roots are *quarantined* (see
//! [`is_removing`]) so that neither a new watcher nor a scan reopens it.

use crate::index::Meta;
use crate::scan::{decode_name, long_wide, meta_from};
use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED, CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE,
    CM_NOTIFY_ACTION_DEVICEREMOVEPENDING, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0_1, CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
    CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows_sys::Win32::System::IO::{CancelIoEx, CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED, PostQueuedCompletionStatus};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::BOOL;

const STOP_KEY: usize = usize::MAX;
/// Completion key of a device notification posted by [`on_device`].
const DEVICE_KEY: usize = usize::MAX - 1;
/// How long a device notification waits for the watcher thread to close a
/// handle. Windows holds the eject until the notification returns, so this
/// must stay short: a stuck watcher must not stall the safe-eject flow.
const DEVICE_WAIT_MS: u64 = 2000;
/// After releasing a root for a removal that is never confirmed (no
/// `REMOVEPENDING`, no `QUERYREMOVEFAILED`), when to try opening it again.
pub const RECLAIM_MS: u64 = 10_000;
/// How long a quarantine lasts if the removal is never confirmed or failed.
const QUARANTINE_MS: u64 = 3 * RECLAIM_MS;
const BUF_BYTES: usize = 64 * 1024;
/// After a small batch, how long a root waits before its next read, so the
/// changes that follow (a program writing many files) arrive together.
/// Changes in between are kept by the system in the handle's buffer, which
/// has the size of the first read (64 KiB); a full batch, or an overflow,
/// re-arms at once.
const SETTLE_MS: u64 = 25;
/// Longest wait for completions while a timer (settling, reclaiming) runs.
const RECLAIM_POLL_MS: u64 = 250;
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
    /// Windows asked to remove the device holding the root. The watcher has
    /// already closed its handle; the root must not be opened again until
    /// [`WatchMsg::Restored`] or until the device returns.
    Released(usize),
    /// The removal was cancelled and the root is watched again. Changes made
    /// meanwhile were not seen, so the root must be rescanned.
    Restored(usize),
}

/// Device notifications for a root's handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceEvent {
    /// Windows asks whether the device may be removed (safe eject).
    QueryRemove,
    /// Another program vetoed the removal.
    QueryRemoveFailed,
    /// The device is going away now.
    RemovePending,
    /// The device is gone.
    RemoveComplete,
}

/// Roots of devices being removed, with when each was noted.
static REMOVING: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

fn same_root(a: &str, b: &str) -> bool {
    crate::index::segment::names_equal(a.trim_end_matches('\\'), b.trim_end_matches('\\'))
}

fn mark_removing(path: &str) {
    if let Ok(mut g) = REMOVING.lock() {
        g.retain(|(p, _)| !same_root(p, path));
        g.push((path.to_string(), Instant::now()));
    }
}

fn clear_removing(path: &str) {
    if let Ok(mut g) = REMOVING.lock() {
        g.retain(|(p, _)| !same_root(p, path));
    }
}

/// True while Windows is removing the device that holds `path` (an indexed
/// root): nothing may open the folder then, or the eject fails with "device
/// in use". Cleared when the removal fails or completes, or after a while if
/// neither is reported.
pub fn is_removing(path: &str) -> bool {
    let Ok(mut g) = REMOVING.lock() else { return false };
    let ttl = Duration::from_millis(QUARANTINE_MS);
    g.retain(|(_, t)| t.elapsed() < ttl);
    g.iter().any(|(p, _)| same_root(p, path))
}

/// Test hooks for the engine's tests (the watcher's own tests use the
/// private functions).
#[cfg(test)]
pub(crate) fn mark_removing_for_test(path: &str) {
    mark_removing(path);
}

#[cfg(test)]
pub(crate) fn clear_removing_for_test(path: &str) {
    clear_removing(path);
}

/// True if nothing holds the folder open: an exclusive open succeeds, which
/// is also what lets Windows lock and eject a volume.
#[cfg(test)]
pub(crate) fn is_free_for_test(dir: &str) -> bool {
    let w = long_wide(dir);
    // SAFETY: NUL-terminated path; the handle is closed at once.
    unsafe {
        let h = CreateFileW(w.as_ptr(), FILE_LIST_DIRECTORY, 0, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return false;
        }
        CloseHandle(h);
    }
    true
}

/// Completed once the watcher thread has handled a device notification.
#[derive(Default)]
struct Ack {
    done: Mutex<bool>,
    cv: Condvar,
}

impl Ack {
    fn signal(&self) {
        if let Ok(mut d) = self.done.lock() {
            *d = true;
        }
        self.cv.notify_all();
    }
}

/// A device notification travelling through the completion port.
struct DeviceMsg {
    root: usize,
    ev: DeviceEvent,
    ack: Arc<Ack>,
}

/// What a device notification needs to reach the watcher thread. Boxed per
/// root so its address stays valid until the registration is removed.
struct Hook {
    port: HANDLE,
    root: usize,
    path: String,
    /// Set when the watcher is shutting down: waiting callbacks give up.
    closing: Arc<AtomicBool>,
}

/// Posts a device notification to the watcher thread. With `wait`, returns
/// only once the thread has handled it (the handle is closed), the watcher
/// is shutting down, or [`DEVICE_WAIT_MS`] has passed.
fn post_device(port: HANDLE, root: usize, ev: DeviceEvent, closing: &AtomicBool, wait: bool) {
    let ack = Arc::new(Ack::default());
    let msg = Box::into_raw(Box::new(DeviceMsg { root, ev, ack: ack.clone() }));
    // SAFETY: posting to the watcher's port; the packet carries `msg`, which
    // the watcher thread takes back with `Box::from_raw`.
    if unsafe { PostQueuedCompletionStatus(port, 0, DEVICE_KEY, msg as *const OVERLAPPED) } == 0 {
        // SAFETY: the packet was not queued, so `msg` is still ours.
        drop(unsafe { Box::from_raw(msg) });
        return;
    }
    if !wait {
        return;
    }
    let deadline = Instant::now() + Duration::from_millis(DEVICE_WAIT_MS);
    let Ok(mut done) = ack.done.lock() else { return };
    while !*done && !closing.load(Ordering::Acquire) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        done = match ack.cv.wait_timeout(done, left.min(Duration::from_millis(50))) {
            Ok((g, _)) => g,
            Err(_) => return,
        };
    }
}

/// Device notification callback (runs on a system thread). Never vetoes a
/// removal: it closes what Seek holds instead.
unsafe extern "system" fn on_device(_: HCMNOTIFICATION, context: *const c_void, action: CM_NOTIFY_ACTION, _: *const CM_NOTIFY_EVENT_DATA, _: u32) -> u32 {
    // SAFETY: `context` is the `Hook` registered with this notification; it
    // is freed only after the notification is unregistered.
    let hook = unsafe { &*(context as *const Hook) };
    let (ev, wait) = match action {
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE => (DeviceEvent::QueryRemove, true),
        CM_NOTIFY_ACTION_DEVICEREMOVEPENDING => (DeviceEvent::RemovePending, true),
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED => (DeviceEvent::QueryRemoveFailed, false),
        CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE => (DeviceEvent::RemoveComplete, false),
        _ => return 0,
    };
    // Quarantine at once, on this thread: a scan or watcher started
    // elsewhere must not reopen the device while the message travels.
    if matches!(ev, DeviceEvent::QueryRemove | DeviceEvent::RemovePending) {
        mark_removing(&hook.path);
    }
    post_device(hook.port, hook.root, ev, &hook.closing, wait);
    0 // ERROR_SUCCESS: the removal may go ahead
}

/// Registers `handle` for device notifications. Null if refused (network
/// shares, for one); such a root simply has no safe-removal handling.
fn register(handle: HANDLE, hook: &Hook) -> HCMNOTIFICATION {
    // SAFETY: zero-initialised plain data; the fields set below are the ones
    // a handle filter uses.
    let mut f: CM_NOTIFY_FILTER = unsafe { std::mem::zeroed() };
    f.cbSize = std::mem::size_of::<CM_NOTIFY_FILTER>() as u32;
    f.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE;
    f.u.DeviceHandle = CM_NOTIFY_FILTER_0_1 { hTarget: handle };
    let mut n: HCMNOTIFICATION = std::ptr::null_mut();
    // SAFETY: `f` is valid for the call; `hook` outlives the registration.
    let cr = unsafe { CM_Register_Notification(&f, hook as *const Hook as *const c_void, Some(on_device), &mut n) };
    if cr == CR_SUCCESS { n } else { std::ptr::null_mut() }
}

/// Removes a registration. Waits for a callback that is running, so it must
/// not be called while one is waiting for this thread.
fn unregister(n: &mut HCMNOTIFICATION) {
    if !n.is_null() {
        // SAFETY: `n` came from `register` and is unregistered once.
        unsafe { CM_Unregister_Notification(*n) };
        *n = std::ptr::null_mut();
    }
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

/// Where a root stands in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Handle open (or the root never opened).
    Open,
    /// Handle closed for a device removal that may still be cancelled.
    Released,
    /// Device removal in progress or complete: nothing more to do.
    Gone,
}

struct Root {
    path: String,
    handle: HANDLE,
    ov: OVERLAPPED,
    buf: Vec<u64>,
    pending: bool,
    alive: bool,
    /// Reads use the extended API (records carry metadata).
    extended: bool,
    state: State,
    /// Reopen as soon as the cancelled read has been collected from the port.
    want_reopen: bool,
    /// When to reopen a released root if nothing more is heard.
    reclaim: Option<Instant>,
    hook: Box<Hook>,
    notify: HCMNOTIFICATION,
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
    closing: Arc<AtomicBool>,
}

impl std::fmt::Debug for Watcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Watcher")
    }
}

/// Starts the next read on `r`. If the extended call is refused, the root
/// switches to the classic call for good; a root that is really gone fails
/// both.
fn issue(r: &mut Root, ex: Option<RdcwEx>) -> bool {
    if r.extended
        && let Some(f) = ex
        && read(r, Some(f))
    {
        return true;
    }
    r.extended = false;
    read(r, None)
}

fn read(r: &mut Root, ex: Option<RdcwEx>) -> bool {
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
    pub fn start(roots: Vec<String>, sink: impl FnMut(WatchMsg) + Send + 'static) -> io::Result<Watcher> {
        Self::start_with(roots, sink, rdcw_ex(), Duration::from_millis(RECLAIM_MS))
    }

    fn start_with(roots: Vec<String>, mut sink: impl FnMut(WatchMsg) + Send + 'static, ex: Option<RdcwEx>, reclaim: Duration) -> io::Result<Watcher> {
        // SAFETY: creating a fresh completion port.
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            return Err(io::Error::last_os_error());
        }
        let port = Arc::new(Port(port));
        let p2 = port.clone();
        let closing = Arc::new(AtomicBool::new(false));
        let c2 = closing.clone();
        let thread = std::thread::Builder::new().name("seek-watch".into()).stack_size(256 * 1024).spawn(move || run(p2, roots, &mut sink, ex, c2, reclaim))?;
        Ok(Watcher { port, thread: Some(thread), closing })
    }

    /// Delivers a device notification as Windows would, for tests.
    #[cfg(test)]
    fn simulate(&self, root: usize, ev: DeviceEvent) {
        post_device(self.port.0, root, ev, &self.closing, true);
    }

    /// Stops the watcher and waits for its thread.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.closing.store(true, Ordering::Release);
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

/// Opens `path` for change notifications; `INVALID_HANDLE_VALUE` on failure.
fn open_root(path: &str) -> HANDLE {
    let w = long_wide(path);
    // SAFETY: NUL-terminated path; overlapped directory handle for RDCW.
    unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            std::ptr::null_mut(),
        )
    }
}

/// Closes the root's handle. A read still pending on it completes (cancelled)
/// through the port; the buffer stays until then.
fn close_handle(r: &mut Root) {
    if r.handle != INVALID_HANDLE_VALUE {
        // SAFETY: cancelling and closing our own handle.
        unsafe {
            CancelIoEx(r.handle, std::ptr::null());
            CloseHandle(r.handle);
        }
        r.handle = INVALID_HANDLE_VALUE;
    }
}

/// Opens the root, starts reading and registers for device notifications.
/// False if the root is being removed, cannot be opened or watched.
fn start_root(r: &mut Root, i: usize, port: HANDLE, ex: Option<RdcwEx>) -> bool {
    r.alive = false;
    if is_removing(&r.path) {
        return false;
    }
    let h = open_root(&r.path);
    if h == INVALID_HANDLE_VALUE {
        return false;
    }
    r.handle = h;
    // SAFETY: associating our handle with our port; key = root index.
    let ok = unsafe { CreateIoCompletionPort(h, port, i, 0) };
    r.alive = !ok.is_null() && issue(r, ex);
    if r.alive {
        r.state = State::Open;
        if r.notify.is_null() {
            r.notify = register(h, &r.hook);
        }
    } else {
        close_handle(r);
    }
    r.alive
}

/// Opens a released root again (the removal failed, or was never confirmed).
fn reopen(r: &mut Root, i: usize, port: HANDLE, ex: Option<RdcwEx>, sink: &mut dyn FnMut(WatchMsg)) {
    if r.pending {
        // The cancelled read has not been collected yet; its buffer is still
        // the kernel's. The completion handler calls back here.
        r.want_reopen = true;
        return;
    }
    r.want_reopen = false;
    r.reclaim = None;
    // The old registration belonged to the closed handle.
    unregister(&mut r.notify);
    clear_removing(&r.path);
    if start_root(r, i, port, ex) {
        sink(WatchMsg::Restored(i));
    } else {
        r.state = State::Gone;
        sink(WatchMsg::Lost(i));
    }
}

/// Handles a device notification for root `i`.
fn on_device_event(r: &mut Root, i: usize, ev: DeviceEvent, port: HANDLE, ex: Option<RdcwEx>, reclaim: Duration, sink: &mut dyn FnMut(WatchMsg)) {
    match ev {
        DeviceEvent::QueryRemove | DeviceEvent::RemovePending => {
            mark_removing(&r.path);
            if r.state == State::Open {
                close_handle(r);
                r.alive = false;
                r.state = State::Released;
                sink(WatchMsg::Released(i));
            }
            if ev == DeviceEvent::RemovePending {
                r.state = State::Gone; // no way back now
                r.reclaim = None;
            } else if r.state == State::Released {
                r.reclaim = Some(Instant::now() + reclaim);
            }
        }
        DeviceEvent::QueryRemoveFailed => {
            if r.state == State::Released {
                reopen(r, i, port, ex, sink);
            } else {
                clear_removing(&r.path);
            }
        }
        DeviceEvent::RemoveComplete => {
            clear_removing(&r.path);
            close_handle(r);
            r.alive = false;
            r.state = State::Gone;
            r.reclaim = None;
            unregister(&mut r.notify);
            sink(WatchMsg::Lost(i));
        }
    }
}

fn run(port: Arc<Port>, roots: Vec<String>, sink: &mut dyn FnMut(WatchMsg), ex: Option<RdcwEx>, closing: Arc<AtomicBool>, reclaim: Duration) {
    let mut rs: Vec<Box<Root>> = Vec::new();
    for (i, path) in roots.iter().enumerate() {
        let mut r = Box::new(Root {
            path: path.clone(),
            handle: INVALID_HANDLE_VALUE,
            ov: OVERLAPPED::default(),
            buf: vec![0u64; BUF_BYTES / 8],
            pending: false,
            alive: false,
            extended: ex.is_some(),
            state: State::Open,
            want_reopen: false,
            reclaim: None,
            hook: Box::new(Hook { port: port.0, root: i, path: path.clone(), closing: closing.clone() }),
            notify: std::ptr::null_mut(),
        });
        if !start_root(&mut r, i, port.0, ex) {
            sink(WatchMsg::Lost(i));
        }
        rs.push(r);
    }
    let mut batch = Vec::new();
    // Roots whose next read waits for SETTLE_MS, and when that ends.
    let mut settling: Vec<usize> = Vec::new();
    let mut due: Option<Instant> = None;
    loop {
        if let Some(t) = due
            && Instant::now() >= t
        {
            due = None;
            for k in settling.drain(..) {
                let r = &mut rs[k];
                if r.state != State::Open || r.handle == INVALID_HANDLE_VALUE {
                    continue; // released while it settled
                }
                if !issue(r, ex) {
                    r.alive = false;
                    sink(WatchMsg::Lost(k));
                }
            }
        }
        let now = Instant::now();
        for (k, r) in rs.iter_mut().enumerate() {
            if r.reclaim.is_some_and(|t| now >= t) {
                r.reclaim = None;
                if r.state == State::Released {
                    reopen(r, k, port.0, ex, sink);
                }
            }
        }
        let next = due.into_iter().chain(rs.iter().filter_map(|r| r.reclaim)).min();
        let wait = next.map_or(u32::MAX, |t| t.saturating_duration_since(Instant::now()).as_millis().min(u128::from(RECLAIM_POLL_MS)) as u32);
        let mut bytes = 0u32;
        let mut key = 0usize;
        let mut ov: *mut OVERLAPPED = std::ptr::null_mut();
        // SAFETY: valid port and out pointers; waits forever, or until the
        // settling or released roots are due.
        let ok = unsafe { GetQueuedCompletionStatus(port.0, &mut bytes, &mut key, &mut ov, wait) };
        if ok == 0 && ov.is_null() {
            if next.is_some() {
                continue; // timed out: settling roots are due
            }
            break; // the port itself failed: nothing more will arrive
        }
        if key == STOP_KEY {
            break;
        }
        if key == DEVICE_KEY {
            // SAFETY: the packet was posted by `post_device` with a pointer
            // from `Box::into_raw`; each packet is received once.
            let msg = unsafe { Box::from_raw(ov as *mut DeviceMsg) };
            if let Some(r) = rs.get_mut(msg.root) {
                on_device_event(r, msg.root, msg.ev, port.0, ex, reclaim, sink);
            }
            msg.ack.signal();
            continue;
        }
        let Some(r) = rs.get_mut(key) else { continue };
        r.pending = false;
        if r.state != State::Open {
            // The read cancelled by closing the handle: not an error, and
            // the buffer is free again.
            if r.want_reopen {
                reopen(r, key, port.0, ex, sink);
            }
            continue;
        }
        if ok == 0 {
            // The directory went away or the volume was disconnected.
            r.alive = false;
            close_handle(r);
            sink(WatchMsg::Lost(key));
            continue;
        }
        if bytes == 0 {
            sink(WatchMsg::Overflow(key));
        } else {
            // SAFETY: viewing the completed u64 buffer as bytes.
            let b = unsafe { std::slice::from_raw_parts(r.buf.as_ptr() as *const u8, (bytes as usize).min(BUF_BYTES)) };
            batch.clear();
            parse(key, b, r.extended, &mut batch);
            if !batch.is_empty() {
                sink(WatchMsg::Changes(std::mem::take(&mut batch)));
            }
        }
        if bytes != 0 && (bytes as usize) < BUF_BYTES / 4 {
            settling.push(key);
            due.get_or_insert_with(|| Instant::now() + Duration::from_millis(SETTLE_MS));
        } else if !issue(r, ex) {
            r.alive = false;
            sink(WatchMsg::Lost(key));
        }
    }
    // From here on, notification callbacks stop waiting for this thread.
    closing.store(true, Ordering::Release);
    for r in rs.iter_mut() {
        unregister(&mut r.notify);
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
        if key == DEVICE_KEY {
            // SAFETY: as in the main loop; nobody waits for it any more.
            drop(unsafe { Box::from_raw(ov as *mut DeviceMsg) });
        } else if key != STOP_KEY {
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

    /// An extended call that is refused, as on FAT, exFAT or many network
    /// shares.
    unsafe extern "system" fn refused(_: HANDLE, _: *mut c_void, _: u32, _: BOOL, _: u32, _: *mut u32, _: *mut OVERLAPPED, _: *const c_void, _: i32) -> BOOL {
        0
    }

    #[test]
    fn falls_back_when_extended_api_is_refused() {
        let d = std::env::temp_dir().join(format!("seek-watch-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (tx, rx) = mpsc::channel();
        let w = Watcher::start_with(
            vec![d.to_string_lossy().to_string()],
            move |m| {
                let _ = tx.send(m);
            },
            Some(refused),
            Duration::from_millis(RECLAIM_MS),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(d.join("fat.txt"), "x").unwrap();
        let mut got = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while got.is_none() && std::time::Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(WatchMsg::Changes(c)) => got = c.into_iter().find(|c| c.action == Action::Added && c.rel == "fat.txt"),
                Ok(WatchMsg::Lost(_)) => panic!("root reported lost instead of falling back"),
                _ => {}
            }
        }
        w.stop();
        let c = got.expect("change reported through the classic API");
        assert!(c.meta.is_none(), "classic records carry no metadata");
        std::fs::remove_dir_all(&d).unwrap();
    }

    struct Fixture {
        dir: std::path::PathBuf,
        rx: mpsc::Receiver<WatchMsg>,
        w: Option<Watcher>,
    }

    impl Fixture {
        fn new(tag: &str, reclaim_ms: u64) -> Fixture {
            let dir = std::env::temp_dir().join(format!("seek-watch-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (tx, rx) = mpsc::channel();
            let w = Watcher::start_with(
                vec![dir.to_string_lossy().to_string()],
                move |m| {
                    let _ = tx.send(m);
                },
                rdcw_ex(),
                Duration::from_millis(reclaim_ms),
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(100));
            Fixture { dir, rx, w: Some(w) }
        }

        fn path(&self) -> String {
            self.dir.to_string_lossy().to_string()
        }

        fn watcher(&self) -> &Watcher {
            self.w.as_ref().unwrap()
        }

        /// Next message that is not a plain change batch, within `ms`.
        fn next_event(&self, ms: u64) -> Option<WatchMsg> {
            let end = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < end {
                match self.rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(WatchMsg::Changes(_)) => {}
                    Ok(m) => return Some(m),
                    Err(_) => {}
                }
            }
            None
        }

        /// True if a change to `name` is reported within `ms`.
        fn sees(&self, name: &str, ms: u64) -> bool {
            let end = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < end {
                if let Ok(WatchMsg::Changes(c)) = self.rx.recv_timeout(Duration::from_millis(20))
                    && c.iter().any(|c| c.rel == name)
                {
                    return true;
                }
            }
            false
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Some(w) = self.w.take() {
                w.stop();
            }
            clear_removing(&self.path());
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn is_free(dir: &str) -> bool {
        is_free_for_test(dir)
    }

    #[test]
    fn a_watched_folder_is_held_open_and_registered_for_device_notifications() {
        let f = Fixture::new("held", RECLAIM_MS);
        assert!(!is_free(&f.path()), "the watcher holds the folder");
        // The system accepts a directory handle for removal notifications.
        let h = open_root(&f.path());
        assert_ne!(h, INVALID_HANDLE_VALUE);
        let hook = Hook { port: std::ptr::null_mut(), root: 0, path: f.path(), closing: Arc::new(AtomicBool::new(false)) };
        let mut n = register(h, &hook);
        assert!(!n.is_null(), "CM_Register_Notification accepts a directory handle");
        unregister(&mut n);
        // SAFETY: closing the handle opened above.
        unsafe { CloseHandle(h) };
    }

    #[test]
    fn query_remove_releases_the_folder_and_failure_watches_it_again() {
        let f = Fixture::new("query", RECLAIM_MS);
        let p = f.path();
        assert!(!is_free(&p));
        f.watcher().simulate(0, DeviceEvent::QueryRemove);
        // The handle is closed by the time the notification returns.
        assert!(is_free(&p), "released before the notification returned");
        assert!(matches!(f.next_event(2000), Some(WatchMsg::Released(0))));
        assert!(is_removing(&p));
        std::fs::write(f.dir.join("while-away.txt"), "x").unwrap();
        assert!(!f.sees("while-away.txt", 300), "nothing is read while released");

        f.watcher().simulate(0, DeviceEvent::QueryRemoveFailed);
        assert!(matches!(f.next_event(2000), Some(WatchMsg::Restored(0))));
        assert!(!is_removing(&p));
        assert!(!is_free(&p), "held again");
        std::fs::write(f.dir.join("back.txt"), "x").unwrap();
        assert!(f.sees("back.txt", 3000), "watching again");
    }

    #[test]
    fn unconfirmed_removal_is_given_up_after_a_while() {
        let f = Fixture::new("reclaim", 300);
        let p = f.path();
        f.watcher().simulate(0, DeviceEvent::QueryRemove);
        assert!(is_free(&p));
        assert!(matches!(f.next_event(2000), Some(WatchMsg::Released(0))));
        assert!(matches!(f.next_event(3000), Some(WatchMsg::Restored(0))), "reopened without any further notice");
        assert!(!is_removing(&p));
        std::fs::write(f.dir.join("again.txt"), "x").unwrap();
        assert!(f.sees("again.txt", 3000));
    }

    #[test]
    fn completed_removal_reports_the_folder_lost() {
        let f = Fixture::new("complete", RECLAIM_MS);
        let p = f.path();
        f.watcher().simulate(0, DeviceEvent::QueryRemove);
        assert!(matches!(f.next_event(2000), Some(WatchMsg::Released(0))));
        f.watcher().simulate(0, DeviceEvent::RemovePending);
        f.watcher().simulate(0, DeviceEvent::RemoveComplete);
        assert!(matches!(f.next_event(2000), Some(WatchMsg::Lost(0))));
        assert!(!is_removing(&p), "a drive that comes back later is not blocked");
        assert!(is_free(&p));
        // A failure notice after removal does not bring the root back.
        f.watcher().simulate(0, DeviceEvent::QueryRemoveFailed);
        assert!(f.next_event(300).is_none());
        assert!(is_free(&p));
    }

    #[test]
    fn surprise_removal_closes_the_handle_without_a_query() {
        let f = Fixture::new("surprise", RECLAIM_MS);
        let p = f.path();
        f.watcher().simulate(0, DeviceEvent::RemovePending);
        assert!(is_free(&p));
        assert!(matches!(f.next_event(2000), Some(WatchMsg::Released(0))));
        f.watcher().simulate(0, DeviceEvent::RemoveComplete);
        assert!(matches!(f.next_event(2000), Some(WatchMsg::Lost(0))));
    }

    #[test]
    fn a_root_being_removed_is_not_opened() {
        let dir = std::env::temp_dir().join(format!("seek-watch-quarantine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.to_string_lossy().to_string();
        mark_removing(&format!("{}\\", p.to_uppercase()));
        assert!(is_removing(&p), "case and trailing separator do not matter");
        assert!(!is_removing(&format!("{p}-other")));
        let (tx, rx) = mpsc::channel();
        let w = Watcher::start(vec![p.clone()], move |m| {
            let _ = tx.send(m);
        })
        .unwrap();
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(WatchMsg::Lost(0))));
        assert!(is_free(&p), "a new watcher did not open it");
        w.stop();
        clear_removing(&p);
        assert!(!is_removing(&p));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopping_while_released_does_not_hang_or_leak_the_registration() {
        let f = Fixture::new("stop", RECLAIM_MS);
        f.watcher().simulate(0, DeviceEvent::QueryRemove);
        let t = Instant::now();
        drop(f);
        assert!(t.elapsed() < Duration::from_secs(2), "shutdown is prompt");
    }

    #[test]
    fn a_busy_watcher_does_not_stall_the_notification_for_long() {
        // Nothing handles the packet: the notification gives up after its
        // bound instead of holding the eject.
        // SAFETY: a fresh port, closed below.
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        let closing = AtomicBool::new(false);
        let t = Instant::now();
        post_device(port, 0, DeviceEvent::QueryRemove, &closing, true);
        let e = t.elapsed();
        assert!(e >= Duration::from_millis(DEVICE_WAIT_MS - 100) && e < Duration::from_millis(DEVICE_WAIT_MS + 1500), "{e:?}");
        // And shutting down releases it at once.
        closing.store(true, Ordering::Release);
        let t = Instant::now();
        post_device(port, 0, DeviceEvent::QueryRemove, &closing, true);
        assert!(t.elapsed() < Duration::from_millis(500));
        // SAFETY: closing the port created above (its packets leak, which is
        // fine for a test).
        unsafe { CloseHandle(port) };
    }

    fn record(out: &mut Vec<u8>, extended: bool, action: u32, name: &str, last: bool) {
        let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let head = if extended { 84 } else { 12 };
        let len = (head + units.len()).next_multiple_of(8);
        let start = out.len();
        out.resize(start + len, 0);
        let r = &mut out[start..];
        r[0..4].copy_from_slice(&(if last { 0 } else { len as u32 }).to_le_bytes());
        r[4..8].copy_from_slice(&action.to_le_bytes());
        if extended {
            r[16..24].copy_from_slice(&133_000_000_000_000_000i64.to_le_bytes());
            r[48..56].copy_from_slice(&42i64.to_le_bytes());
            r[56..60].copy_from_slice(&0x20u32.to_le_bytes());
            r[80..84].copy_from_slice(&(units.len() as u32).to_le_bytes());
        } else {
            r[8..12].copy_from_slice(&(units.len() as u32).to_le_bytes());
        }
        r[head..head + units.len()].copy_from_slice(&units);
    }

    #[test]
    fn parses_both_record_formats_and_survives_truncation() {
        for extended in [false, true] {
            let mut b = Vec::new();
            record(&mut b, extended, 1, "Şəkil.png", false);
            record(&mut b, extended, 99, "ignored", false);
            record(&mut b, extended, 4, "old name.txt", false);
            record(&mut b, extended, 5, "new name.txt", true);
            let mut out = Vec::new();
            parse(3, &b, extended, &mut out);
            let got: Vec<(Action, &str)> = out.iter().map(|c| (c.action, c.rel.as_str())).collect();
            assert_eq!(got, [(Action::Added, "Şəkil.png"), (Action::RenamedOld, "old name.txt"), (Action::RenamedNew, "new name.txt")]);
            assert!(out.iter().all(|c| c.root == 3));
            assert_eq!(out[0].meta.map(|m| m.size), extended.then_some(42));
            assert!(out[1].meta.is_none(), "no metadata for the old name");
            // Every truncation of the buffer parses without reading past it.
            for n in 0..b.len() {
                let mut o = Vec::new();
                parse(0, &b[..n], extended, &mut o);
                assert!(o.len() <= 3);
            }
        }
    }
}
