//! Parallel, permission-respecting directory scanner (Windows).
//!
//! Directories are listed with `GetFileInformationByHandleEx(
//! FileFullDirectoryInfo)`, which returns up to 64 KiB of entries per system
//! call. Everything runs as the current user: access-denied folders are
//! counted and skipped, never forced.

use crate::fold::fold;
use crate::index::segment::names_equal;
use crate::index::{F_DIR, F_HIDDEN, F_LINK, F_LOSSY, F_OFFLINE, F_ROOT, F_SYSTEM, MemTable, Meta, NONE};
use crate::time::filetime_to_unix;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileFullDirectoryInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY, StorageDeviceSeekPenaltyProperty,
};
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_BELOW_NORMAL};

const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// What to scan and how.
#[derive(Clone, Debug, Default)]
pub struct ScanConfig {
    pub roots: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub exclude_names: Vec<String>,
    pub index_hidden: bool,
    pub index_system: bool,
    pub follow_links: bool,
    /// Worker threads; 0 = choose from storage type.
    pub threads: usize,
    /// Use background (low I/O) priority.
    pub background: bool,
}

impl ScanConfig {
    /// True if a directory called `name` at `path` must not be indexed.
    pub fn is_excluded(&self, path: &str, name: &str) -> bool {
        self.exclude_names.iter().any(|n| names_equal(n, name)) || self.exclude_paths.iter().any(|p| names_equal(p, path))
    }

    /// True if `path` or any of its ancestors is excluded (used for watcher
    /// events). `path` must be inside one of the roots.
    pub fn path_excluded(&self, path: &str) -> bool {
        let mut cur = path;
        loop {
            let name = cur.rsplit('\\').next().unwrap_or(cur);
            if !name.is_empty() && self.is_excluded(cur, name) {
                return true;
            }
            match cur.rfind('\\') {
                Some(i) if i > 2 => cur = &cur[..i],
                _ => return false,
            }
        }
    }
}

/// Live progress counters.
#[derive(Debug, Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub denied: AtomicU64,
    pub errors: AtomicU64,
}

/// Pause/cancel control shared with a running scan.
#[derive(Debug, Default)]
pub struct Control {
    pub cancel: AtomicBool,
    paused: Mutex<bool>,
    cv: Condvar,
}

impl Control {
    /// Pauses or resumes workers.
    pub fn set_paused(&self, p: bool) {
        if let Ok(mut g) = self.paused.lock() {
            *g = p;
        }
        self.cv.notify_all();
    }

    /// Cancels the scan (also releases paused workers).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.cv.notify_all();
    }

    fn wait_if_paused(&self) {
        let Ok(mut g) = self.paused.lock() else { return };
        while *g && !self.cancel.load(Ordering::SeqCst) {
            g = match self.cv.wait(g) {
                Ok(g) => g,
                Err(_) => return,
            };
        }
    }

    /// True if paused.
    pub fn is_paused(&self) -> bool {
        self.paused.lock().map(|g| *g).unwrap_or(false)
    }
}

/// Result summary.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub entries: u64,
    pub dirs: u64,
    pub denied: u64,
    pub errors: u64,
    pub millis: u64,
    pub threads: usize,
    pub cancelled: bool,
    /// Roots that could not be opened.
    pub missing_roots: Vec<String>,
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `\\?\`-prefixed wide path for long-path-safe APIs.
pub(crate) fn long_wide(path: &str) -> Vec<u16> {
    if path.starts_with("\\\\?\\") {
        wide(path)
    } else if let Some(unc) = path.strip_prefix("\\\\") {
        wide(&format!("\\\\?\\UNC\\{unc}"))
    } else {
        wide(&format!("\\\\?\\{path}"))
    }
}

struct DirHandle(HANDLE);

impl Drop for DirHandle {
    fn drop(&mut self) {
        // SAFETY: closing a handle we own.
        unsafe { CloseHandle(self.0) };
    }
}

fn open_dir(path: &str) -> Result<DirHandle, u32> {
    let w = long_wide(path);
    // SAFETY: `w` is NUL-terminated; all other arguments are plain values.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        // SAFETY: reads the calling thread's last-error value.
        return Err(unsafe { GetLastError() });
    }
    Ok(DirHandle(h))
}

/// One raw directory entry.
#[derive(Debug, Clone)]
pub struct RawEntry {
    pub name: String,
    pub meta: Meta,
    pub attrs: u32,
}

fn flags_from_attrs(attrs: u32) -> u8 {
    let mut f = 0;
    if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        f |= F_DIR;
    }
    if attrs & FILE_ATTRIBUTE_HIDDEN != 0 {
        f |= F_HIDDEN;
    }
    if attrs & FILE_ATTRIBUTE_SYSTEM != 0 {
        f |= F_SYSTEM;
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        f |= F_LINK;
    }
    if attrs & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0 {
        f |= F_OFFLINE;
    }
    f
}

/// Converts Win32 attributes + times into [`Meta`].
pub fn meta_from(attrs: u32, size: i64, last_write: i64) -> Meta {
    let flags = flags_from_attrs(attrs);
    Meta { size: if flags & F_DIR != 0 { 0 } else { size.max(0) as u64 }, mtime: filetime_to_unix(last_write), flags }
}

fn rd32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn rd64(b: &[u8], at: usize) -> i64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    i64::from_le_bytes(a)
}

/// Decodes a UTF-16 name; returns (name, lossy).
pub(crate) fn decode_name(b: &[u8]) -> (String, bool) {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    match String::from_utf16(&units) {
        Ok(s) => (s, false),
        Err(_) => (String::from_utf16_lossy(&units), true),
    }
}

/// Lists a directory into `out`. `buf` is a reusable 64 KiB buffer.
pub fn list_dir(path: &str, buf: &mut [u64], out: &mut Vec<RawEntry>) -> Result<(), u32> {
    out.clear();
    let h = open_dir(path)?;
    let bytes_len = buf.len() * 8;
    loop {
        // SAFETY: `buf` is a valid, 8-byte aligned writable buffer of
        // `bytes_len` bytes for the duration of the call.
        let ok = unsafe { GetFileInformationByHandleEx(h.0, FileFullDirectoryInfo, buf.as_mut_ptr() as *mut _, bytes_len as u32) };
        if ok == 0 {
            // SAFETY: reads the calling thread's last-error value.
            let e = unsafe { GetLastError() };
            return if e == ERROR_NO_MORE_FILES { Ok(()) } else { Err(e) };
        }
        // SAFETY: viewing the u64 buffer as bytes for safe, bounds-checked parsing.
        let b = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes_len) };
        let mut off = 0usize;
        loop {
            if off + 68 > b.len() {
                break;
            }
            let next = rd32(b, off) as usize;
            let attrs = rd32(b, off + 56);
            let name_len = rd32(b, off + 60) as usize;
            let ns = off + 68;
            if ns + name_len > b.len() {
                break;
            }
            let nb = &b[ns..ns + name_len];
            let is_dot = nb == [b'.', 0] || nb == [b'.', 0, b'.', 0];
            if !is_dot {
                let (name, lossy) = decode_name(nb);
                let mut meta = meta_from(attrs, rd64(b, off + 40), rd64(b, off + 24));
                if lossy {
                    meta.flags |= F_LOSSY;
                }
                out.push(RawEntry { name, meta, attrs });
            }
            if next == 0 {
                break;
            }
            off += next;
        }
    }
}

/// Metadata of a single path (used for roots and watcher events).
pub fn stat(path: &str) -> Option<Meta> {
    let h = open_dir_or_file(path)?;
    // SAFETY: zero-initialised plain data struct used as an out parameter.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: valid handle and out pointer.
    if unsafe { GetFileInformationByHandle(h.0, &mut info) } == 0 {
        return None;
    }
    let size = ((info.nFileSizeHigh as i64) << 32) | info.nFileSizeLow as i64;
    let lw = ((info.ftLastWriteTime.dwHighDateTime as i64) << 32) | info.ftLastWriteTime.dwLowDateTime as i64;
    Some(meta_from(info.dwFileAttributes, size, lw))
}

/// Volume serial and file id, for cycle detection when following links.
fn file_identity(path: &str) -> Option<(u32, u64)> {
    let h = open_dir_or_file(path)?;
    // SAFETY: zero-initialised plain data struct used as an out parameter.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: valid handle and out pointer.
    if unsafe { GetFileInformationByHandle(h.0, &mut info) } == 0 {
        return None;
    }
    Some((info.dwVolumeSerialNumber, ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64))
}

fn open_dir_or_file(path: &str) -> Option<DirHandle> {
    let w = long_wide(path);
    // SAFETY: `w` is NUL-terminated. Access 0 only reads attributes.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    (h != INVALID_HANDLE_VALUE).then_some(DirHandle(h))
}

/// True if the volume holding `path` reports a seek penalty (spinning disk).
/// `None` if unknown (network shares, permission problems).
pub fn has_seek_penalty(path: &str) -> Option<bool> {
    let b = path.as_bytes();
    if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
        return None;
    }
    let vol = wide(&format!("\\\\.\\{}:", b[0] as char));
    // SAFETY: NUL-terminated path; zero access rights are enough for
    // IOCTL_STORAGE_QUERY_PROPERTY and need no privileges.
    let h = unsafe { CreateFileW(vol.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    let h = DirHandle(h);
    let q = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceSeekPenaltyProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    // SAFETY: zero-initialised plain data struct used as an out buffer.
    let mut d: DEVICE_SEEK_PENALTY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let mut ret = 0u32;
    // SAFETY: input/output buffers are valid for the sizes passed.
    let ok = unsafe {
        DeviceIoControl(
            h.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &q as *const _ as *const _,
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            &mut d as *mut _ as *mut _,
            std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            &mut ret,
            std::ptr::null_mut(),
        )
    };
    (ok != 0 && ret as usize >= std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>()).then_some(d.IncursSeekPenalty)
}

/// Picks a worker count for the roots: 1 per spinning disk is kinder to
/// seek times; SSDs and unknown storage use up to 4.
pub fn auto_threads(roots: &[String]) -> usize {
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let any_hdd = roots.iter().any(|r| has_seek_penalty(r) == Some(true));
    if any_hdd { 2.min(cores) } else { 4.min(cores).max(1) }
}

/// Removes roots nested inside other roots and duplicates.
pub fn dedupe_roots(roots: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut sorted: Vec<&String> = roots.iter().collect();
    sorted.sort_by_key(|r| r.len());
    for r in sorted {
        let inside = out.iter().any(|o| {
            names_equal(o, r)
                || (r.len() > o.len() && r.is_char_boundary(o.len()) && names_equal(&r[..o.len()], o) && (o.ends_with('\\') || r.as_bytes()[o.len()] == b'\\'))
        });
        if !inside {
            out.push(r.clone());
        }
    }
    // Keep the user's order.
    roots.iter().filter(|r| out.iter().any(|o| o == *r)).cloned().collect()
}

struct Job {
    id: u32,
    path: String,
}

struct Queue {
    jobs: VecDeque<Job>,
    active: usize,
}

/// Scans `cfg.roots` into `table` (which must be empty). The table is shared
/// so that searches can run on the partial index while scanning.
pub fn scan(cfg: &ScanConfig, table: &Arc<Mutex<MemTable>>, progress: &Progress, ctl: &Control) -> Stats {
    let start = std::time::Instant::now();
    let roots = dedupe_roots(&cfg.roots);
    let mut stats = Stats::default();
    let mut q = Queue { jobs: VecDeque::new(), active: 0 };
    let mut visited: HashSet<(u32, u64)> = HashSet::new();
    {
        let Ok(mut t) = table.lock() else { return stats };
        for r in &roots {
            match stat(r) {
                Some(m) if m.is_dir() => {
                    if cfg.follow_links
                        && let Some(idt) = file_identity(r)
                    {
                        visited.insert(idt);
                    }
                    let meta = Meta { flags: m.flags | F_ROOT, ..m };
                    if let Some(id) = t.push(NONE, r, &fold(r), meta) {
                        q.jobs.push_back(Job { id, path: r.clone() });
                    }
                }
                _ => stats.missing_roots.push(r.clone()),
            }
        }
    }
    let threads = if cfg.threads > 0 { cfg.threads } else { auto_threads(&roots) };
    stats.threads = threads;
    let shared = (Mutex::new(q), Condvar::new());
    let visited = Mutex::new(visited);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| worker(cfg, table, &shared, &visited, progress, ctl));
        }
    });
    stats.entries = table.lock().map(|t| t.len() as u64).unwrap_or(0);
    stats.dirs = progress.dirs.load(Ordering::Relaxed);
    stats.denied = progress.denied.load(Ordering::Relaxed);
    stats.errors = progress.errors.load(Ordering::Relaxed);
    stats.cancelled = ctl.cancel.load(Ordering::SeqCst);
    stats.millis = start.elapsed().as_millis() as u64;
    stats
}

fn worker(
    cfg: &ScanConfig,
    table: &Arc<Mutex<MemTable>>,
    shared: &(Mutex<Queue>, Condvar),
    visited: &Mutex<HashSet<(u32, u64)>>,
    progress: &Progress,
    ctl: &Control,
) {
    // SAFETY: adjusting the priority of the current thread only.
    unsafe {
        if cfg.background {
            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        } else {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
    let mut buf = vec![0u64; 64 * 1024 / 8];
    let mut entries = Vec::with_capacity(256);
    let mut prepared: Vec<(String, String, Meta, bool)> = Vec::with_capacity(256);
    let (lock, cv) = shared;
    loop {
        let job = {
            let Ok(mut g) = lock.lock() else { return };
            loop {
                if ctl.cancel.load(Ordering::Relaxed) {
                    cv.notify_all();
                    return;
                }
                if let Some(j) = g.jobs.pop_back() {
                    g.active += 1;
                    break j;
                }
                if g.active == 0 {
                    cv.notify_all();
                    return;
                }
                g = match cv.wait(g) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };
        ctl.wait_if_paused();
        match list_dir(&job.path, &mut buf, &mut entries) {
            Ok(()) => {
                progress.dirs.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) if e == ERROR_ACCESS_DENIED => {
                progress.denied.fetch_add(1, Ordering::Relaxed);
                entries.clear();
            }
            Err(_) => {
                progress.errors.fetch_add(1, Ordering::Relaxed);
                entries.clear();
            }
        }
        // Prepare outside the table lock: filter and fold.
        prepared.clear();
        for e in entries.drain(..) {
            let f = e.meta.flags;
            if (!cfg.index_hidden && f & F_HIDDEN != 0) || (!cfg.index_system && f & F_SYSTEM != 0) {
                continue;
            }
            let child_path = crate::index::join_path([job.path.as_str(), e.name.as_str()].into_iter());
            let is_dir = f & F_DIR != 0;
            if (is_dir && cfg.is_excluded(&child_path, &e.name)) || (!is_dir && crate::protect::is_secret_file(&e.name)) {
                continue;
            }
            let mut descend = is_dir && f & F_LOSSY == 0;
            if descend && f & F_LINK != 0 {
                descend = cfg.follow_links && file_identity(&child_path).is_some_and(|idt| visited.lock().is_ok_and(|mut v| v.insert(idt)));
            }
            let folded = fold(&e.name);
            prepared.push((e.name, folded, e.meta, descend));
        }
        let mut new_jobs = Vec::new();
        if let Ok(mut t) = table.lock() {
            for (name, folded, meta, descend) in &prepared {
                let Some(id) = t.push(job.id, name, folded, *meta) else { break };
                if *descend {
                    new_jobs.push(Job { id, path: crate::index::join_path([job.path.as_str(), name.as_str()].into_iter()) });
                }
            }
        }
        progress.files.fetch_add(prepared.len() as u64, Ordering::Relaxed);
        if let Ok(mut g) = lock.lock() {
            g.active -= 1;
            let added = !new_jobs.is_empty();
            g.jobs.extend(new_jobs);
            if added || g.active == 0 {
                cv.notify_all();
            }
        }
    }
}

/// Scans one directory subtree into a fresh table whose root (id 0) is
/// `dir` itself. Used for directories created or moved into the index.
pub fn scan_subtree(cfg: &ScanConfig, dir: &str, ctl: &Control) -> MemTable {
    let sub = ScanConfig { roots: vec![dir.to_string()], threads: 1, ..cfg.clone() };
    let table = Arc::new(Mutex::new(MemTable::new()));
    scan(&sub, &table, &Progress::default(), ctl);
    Arc::try_unwrap(table).ok().and_then(|m| m.into_inner().ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("seek-scan-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn scans_tree_with_exclusions_and_unicode() {
        let d = tmp("tree");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("a/b/Şəkil.txt"), "x").unwrap();
        std::fs::write(d.join("a/readme.md"), "hello").unwrap();
        std::fs::write(d.join("node_modules/x/skip.js"), "").unwrap();
        let root = d.to_string_lossy().to_string();
        let cfg = ScanConfig { roots: vec![root.clone()], exclude_names: vec!["node_modules".into()], ..Default::default() };
        let table = Arc::new(Mutex::new(MemTable::new()));
        let st = scan(&cfg, &table, &Progress::default(), &Control::default());
        let t = table.lock().unwrap();
        let paths: Vec<String> = (0..t.len() as u32).map(|i| t.path(i)).collect();
        assert!(paths.iter().any(|p| p.ends_with("a\\b\\Şəkil.txt")), "{paths:?}");
        assert!(paths.iter().any(|p| p.ends_with("a\\readme.md")));
        assert!(!paths.iter().any(|p| p.contains("node_modules")));
        assert_eq!(st.entries, 5); // root, a, b, Şəkil.txt, readme.md
        let readme = (0..t.len()).find(|&i| t.columns().name(i) == "readme.md").unwrap();
        assert_eq!(t.size[readme], 5);
        drop(t);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn missing_root_is_reported() {
        let cfg = ScanConfig { roots: vec!["Z:\\definitely\\missing\\seek".into()], ..Default::default() };
        let table = Arc::new(Mutex::new(MemTable::new()));
        let st = scan(&cfg, &table, &Progress::default(), &Control::default());
        assert_eq!(st.missing_roots.len(), 1);
        assert_eq!(st.entries, 0);
    }

    #[test]
    fn long_paths() {
        let d = tmp("long");
        let mut p = d.clone();
        for i in 0..30 {
            p = p.join(format!("directory_level_{i:02}"));
        }
        let lw = long_wide(&p.to_string_lossy());
        // SAFETY: test-only call with a NUL-terminated path.
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::CreateDirectoryW(lw.as_ptr(), std::ptr::null()) };
        if ok == 0 {
            // Create intermediate directories via the long-path API.
            let mut cur = d.clone();
            for i in 0..30 {
                cur = cur.join(format!("directory_level_{i:02}"));
                let w = long_wide(&cur.to_string_lossy());
                // SAFETY: as above.
                unsafe { windows_sys::Win32::Storage::FileSystem::CreateDirectoryW(w.as_ptr(), std::ptr::null()) };
            }
        }
        assert!(p.to_string_lossy().len() > 260);
        let cfg = ScanConfig { roots: vec![d.to_string_lossy().to_string()], ..Default::default() };
        let table = Arc::new(Mutex::new(MemTable::new()));
        let st = scan(&cfg, &table, &Progress::default(), &Control::default());
        assert_eq!(st.entries, 31, "{st:?}");
        let _ = std::process::Command::new("cmd").args(["/c", "rd", "/s", "/q"]).arg(format!("\\\\?\\{}", d.display())).status();
    }

    #[test]
    fn root_dedupe() {
        let r = dedupe_roots(&["C:\\Users\\me".into(), "C:\\Users\\me\\Docs".into(), "D:\\".into(), "D:\\x".into(), "c:\\users\\ME".into()]);
        assert_eq!(r, vec!["C:\\Users\\me".to_string(), "D:\\".to_string()]);
    }

    #[test]
    fn excluded_paths() {
        let cfg = ScanConfig { exclude_names: vec![".git".into()], exclude_paths: vec!["C:\\Users\\me\\AppData".into()], ..Default::default() };
        assert!(cfg.path_excluded("C:\\Users\\me\\AppData\\Local\\x.txt"));
        assert!(cfg.path_excluded("C:\\code\\.git\\HEAD"));
        assert!(!cfg.path_excluded("C:\\Users\\me\\Documents\\a.txt"));
    }
}
